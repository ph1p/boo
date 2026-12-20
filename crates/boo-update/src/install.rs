//! Unpacks a release archive and swaps the installed binaries.
//!
//! Only the Boo binaries are read out of the archive, by file name, so a
//! crafted path (`../../x`) never reaches the disk. The swap stages every new
//! file next to its target first (same folder, so renames stay on one file
//! system), then renames each into place, keeping the old one as a backup
//! until all succeeded; on any failure it puts the backups back.
//!
//! Windows cannot overwrite or delete a running exe but can rename it, so the
//! old exe moves aside to `.<name>.old` and stays until [`cleanup`] removes
//! it on the next start.
//!
//! A macOS `Boo.app` is signed as a whole, so swapping single binaries inside
//! it would break its seal. When the running exe lies in an app bundle, the
//! update unpacks the bundle from the archive next to the installed one and
//! swaps the two folders ([`replace_bundle`]).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::target::ArchiveKind;

/// The binaries a release may replace, without the exe suffix.
pub const BINARIES: &[&str] = &["boo-gui", "boo", "boo-mcp", "boo-headless", "boo-server"];

/// Largest binary read out of an archive; guards against zip bombs.
const MAX_BINARY: u64 = 512 * 1024 * 1024;

/// Largest app bundle unpacked from an archive, all files together.
const MAX_BUNDLE: u64 = 2 * 1024 * 1024 * 1024;

fn err(context: impl std::fmt::Display, e: impl std::fmt::Display) -> String {
    format!("{context}: {e}")
}

/// Writes every file of `archive` named one of `wanted` (by its last path
/// part, any depth) into `out`. Returns `(name, path)` per file found.
pub fn extract_binaries(
    archive: &Path,
    kind: ArchiveKind,
    wanted: &[String],
    out: &Path,
) -> Result<Vec<(String, PathBuf)>, String> {
    fs::create_dir_all(out).map_err(|e| err(out.display(), e))?;
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut take = |path: &str, reader: &mut dyn Read| -> Result<(), String> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        if !wanted.iter().any(|w| w == name) || found.iter().any(|(n, _)| n == name) {
            return Ok(());
        }
        let dest = out.join(name);
        let mut file = File::create(&dest).map_err(|e| err(dest.display(), e))?;
        let copied = io::copy(&mut reader.take(MAX_BINARY + 1), &mut file).map_err(|e| err(name, e))?;
        if copied > MAX_BINARY {
            return Err(format!("{name} is larger than {MAX_BINARY} bytes"));
        }
        file.flush().map_err(|e| err(name, e))?;
        found.push((name.to_string(), dest));
        Ok(())
    };
    let file = File::open(archive).map_err(|e| err(archive.display(), e))?;
    match kind {
        ArchiveKind::TarGz => {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
            for entry in tar.entries().map_err(|e| err("archive", e))? {
                let mut entry = entry.map_err(|e| err("archive", e))?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let path = entry.path().map_err(|e| err("archive", e))?.to_string_lossy().into_owned();
                take(&path, &mut entry)?;
            }
        }
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(file).map_err(|e| err("archive", e))?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|e| err("archive", e))?;
                if !entry.is_file() {
                    continue;
                }
                let path = entry.name().map_err(|e| err("archive", e))?.to_string();
                take(&path, &mut entry)?;
            }
        }
    }
    Ok(found)
}

/// Which binaries to replace in `dir`: those the archive holds that are
/// installed there now. `running` (the exe's file name) must be among them.
pub fn plan(dir: &Path, running: &str, extracted: &[(String, PathBuf)]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if !extracted.iter().any(|(name, _)| name == running) {
        return Err(format!("the archive has no {running}"));
    }
    Ok(extracted
        .iter()
        .filter(|(name, _)| name == running || dir.join(name).is_file())
        .map(|(name, staged)| (staged.clone(), dir.join(name)))
        .collect())
}

/// Moves aside the Boo binaries in `dir` that the archive no longer holds
/// (`names`: every binary's file name, exe suffix included), so no stale
/// one stays next to the new ones. Windows releases dropped boo-mcp.exe,
/// boo-headless.exe and boo-server.exe. A renamed file that still runs is
/// deleted by [`cleanup`] on a later start. Returns the retired paths.
pub fn retire(dir: &Path, names: &[String], extracted: &[(String, PathBuf)]) -> Vec<PathBuf> {
    let mut retired = Vec::new();
    for name in names {
        let path = dir.join(name);
        if extracted.iter().any(|(kept, _)| kept == name) || !path.is_file() {
            continue;
        }
        let backup = sibling(&path, "old");
        let _ = fs::remove_file(&backup);
        if fs::rename(&path, &backup).is_ok() {
            let _ = fs::remove_file(&backup);
            retired.push(path);
        }
    }
    retired
}

fn sibling(dest: &Path, suffix: &str) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dest.with_file_name(format!(".{name}.{suffix}"))
}

/// Replaces each `(new, dest)` pair. All or nothing: on failure the old
/// files are back in place.
pub fn replace(pairs: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    // Stage: copy next to the target, executable.
    let mut staged = Vec::new();
    for (new, dest) in pairs {
        let tmp = sibling(dest, "new");
        let result = fs::copy(new, &tmp).map_err(|e| err(dest.display(), e)).and_then(|_| make_executable(&tmp));
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            for path in &staged {
                let _ = fs::remove_file(path);
            }
            return Err(e);
        }
        staged.push(tmp);
    }
    // Commit: move the old file aside, the new one in.
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for ((_, dest), tmp) in pairs.iter().zip(&staged) {
        let backup = sibling(dest, "old");
        let moved = if dest.exists() {
            let _ = fs::remove_file(&backup);
            match fs::rename(dest, &backup) {
                Ok(()) => Some(backup),
                Err(e) => {
                    rollback(&done, &staged);
                    return Err(err(dest.display(), e));
                }
            }
        } else {
            None
        };
        if let Err(e) = fs::rename(tmp, dest) {
            if let Some(backup) = &moved {
                let _ = fs::rename(backup, dest);
            }
            rollback(&done, &staged);
            return Err(err(dest.display(), e));
        }
        done.push((dest.clone(), moved));
    }
    // A running exe cannot be deleted on Windows; cleanup() gets it later.
    for (_, backup) in &done {
        if let Some(backup) = backup {
            let _ = fs::remove_file(backup);
        }
    }
    Ok(())
}

fn rollback(done: &[(PathBuf, Option<PathBuf>)], staged: &[PathBuf]) {
    for (dest, backup) in done.iter().rev() {
        match backup {
            Some(backup) => {
                let _ = fs::remove_file(dest);
                let _ = fs::rename(backup, dest);
            }
            None => {
                let _ = fs::remove_file(dest);
            }
        }
    }
    for path in staged {
        let _ = fs::remove_file(path);
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| err(path.display(), e))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// The `.app` folder `exe` runs from (`X.app/Contents/MacOS/<exe>`), if any.
pub fn app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|ext| ext == "app");
    (is_app && macos.file_name()? == "MacOS" && contents.file_name()? == "Contents").then(|| bundle.to_path_buf())
}

/// Where an update unpacks the archive for `bundle`: a hidden folder next to
/// it, so the swap is a rename on one file system.
pub fn bundle_staging(bundle: &Path) -> PathBuf {
    sibling(bundle, "new")
}

/// Unpacks the tar.gz `archive` into `out` and returns the app bundle in it
/// that holds `Contents/MacOS/<running>`. An entry that would land outside
/// `out` (`../x`, an absolute path) fails the whole unpack.
pub fn extract_bundle(archive: &Path, kind: ArchiveKind, running: &str, out: &Path) -> Result<PathBuf, String> {
    if kind != ArchiveKind::TarGz {
        return Err(format!("an app bundle ships as .tar.gz, not {}", kind.extension()));
    }
    fs::create_dir_all(out).map_err(|e| err(out.display(), e))?;
    let file = File::open(archive).map_err(|e| err(archive.display(), e))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    let mut total: u64 = 0;
    for entry in tar.entries().map_err(|e| err("archive", e))? {
        let mut entry = entry.map_err(|e| err("archive", e))?;
        total = total.saturating_add(entry.header().size().unwrap_or(0));
        if total > MAX_BUNDLE {
            return Err(format!("the app bundle is larger than {MAX_BUNDLE} bytes"));
        }
        let path = entry.path().map_err(|e| err("archive", e))?.display().to_string();
        if !entry.unpack_in(out).map_err(|e| err(&path, e))? {
            return Err(format!("{path}: points outside the archive"));
        }
    }
    find_bundle(out, running, 2).ok_or_else(|| format!("the archive has no app bundle with {running}"))
}

/// The first `*.app` folder under `dir` (at most `depth` levels down) that
/// holds `Contents/MacOS/<running>`.
fn find_bundle(dir: &Path, running: &str, depth: u8) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.extension().is_some_and(|ext| ext == "app") {
            if path.join("Contents/MacOS").join(running).is_file() {
                return Some(path);
            }
        } else if depth > 0 {
            if let Some(found) = find_bundle(&path, running, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Swaps the installed bundle `dest` for `new`, which must lie on the same
/// file system ([`bundle_staging`]). The old bundle goes once the new one is
/// in place; on failure it is put back.
pub fn replace_bundle(new: &Path, dest: &Path) -> Result<(), String> {
    let backup = sibling(dest, "old");
    let _ = fs::remove_dir_all(&backup);
    fs::rename(dest, &backup).map_err(|e| err(dest.display(), e))?;
    if let Err(e) = fs::rename(new, dest) {
        let _ = fs::rename(&backup, dest);
        return Err(err(dest.display(), e));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

/// Removes backups and staged files a past update left in `dir` (the old
/// exes Windows kept while they ran, an unpacked or replaced app bundle).
/// Call once at start.
pub fn cleanup(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let leftover = BINARIES.iter().any(|bin| {
            [".old", ".new"]
                .iter()
                .any(|suffix| name == format!(".{bin}{suffix}") || name == format!(".{bin}.exe{suffix}"))
        });
        if leftover {
            let _ = fs::remove_file(entry.path());
        }
    }
    if let Some(bundle) = app_bundle(&dir.join(BINARIES[0])) {
        for suffix in ["old", "new"] {
            let _ = fs::remove_dir_all(sibling(&bundle, suffix));
        }
    }
}

/// The running exe with links resolved, and its folder.
pub fn current_exe() -> Result<(PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| err("current exe", e))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let dir = exe.parent().ok_or("the exe has no folder")?.to_path_buf();
    Ok((exe, dir))
}

/// Starts `exe` again with this process's arguments, detached. The caller
/// then quits. An app bundle opens through Launch Services, as from Finder.
// The relaunched exe is the GUI, which opens no console window of its own.
#[allow(clippy::disallowed_methods)]
pub fn relaunch(exe: &Path) -> Result<(), String> {
    let mut command = match app_bundle(exe) {
        Some(bundle) if cfg!(target_os = "macos") => {
            let mut open = std::process::Command::new("/usr/bin/open");
            open.arg("-n").arg(&bundle).arg("--args");
            open
        }
        _ => std::process::Command::new(exe),
    };
    command.args(std::env::args_os().skip(1));
    command.stdin(std::process::Stdio::null());
    command.spawn().map(|_| ()).map_err(|e| err(exe.display(), e))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("boo-update-test-{tag}-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn wanted() -> Vec<String> {
        BINARIES.iter().map(|s| s.to_string()).collect()
    }

    fn tar_gz(path: &Path, files: &[(&str, &[u8])]) {
        let gz = flate2::write::GzEncoder::new(File::create(path).unwrap(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            // Raw name bytes: `set_path` refuses `..`, a hostile archive not.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            tar.append(&header, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn zip_file(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extracts_only_boo_binaries_from_tar_gz() {
        let s = Scratch::new("tar");
        let archive = s.0.join("a.tar.gz");
        tar_gz(
            &archive,
            &[
                ("boo-1.0.0-x/boo-gui", b"gui"),
                ("boo-1.0.0-x/boo", b"cli"),
                ("boo-1.0.0-x/README.txt", b"readme"),
                ("../../evil/boo-mcp", b"mcp"),
            ],
        );
        let out = s.0.join("out");
        let found = extract_binaries(&archive, ArchiveKind::TarGz, &wanted(), &out).unwrap();
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["boo-gui", "boo", "boo-mcp"]);
        assert_eq!(fs::read(out.join("boo-gui")).unwrap(), b"gui");
        assert_eq!(fs::read(out.join("boo-mcp")).unwrap(), b"mcp", "written under out, by name only");
        assert!(!out.join("README.txt").exists());
    }

    #[test]
    fn extracts_from_zip() {
        let s = Scratch::new("zip");
        let archive = s.0.join("a.zip");
        zip_file(&archive, &[("boo-1.0.0-x/boo-gui.exe", b"gui"), ("boo-1.0.0-x/LICENSE", b"l")]);
        let wanted = vec!["boo-gui.exe".to_string()];
        let found = extract_binaries(&archive, ArchiveKind::Zip, &wanted, &s.0.join("out")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(fs::read(&found[0].1).unwrap(), b"gui");
    }

    #[test]
    fn replaces_installed_binaries_and_cleans_up() {
        let s = Scratch::new("swap");
        let bin = s.0.join("bin");
        let staged = s.0.join("staged");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&staged).unwrap();
        fs::write(bin.join("boo-gui"), b"old gui").unwrap();
        fs::write(bin.join("boo"), b"old cli").unwrap();
        let extracted: Vec<(String, PathBuf)> = ["boo-gui", "boo", "boo-mcp"]
            .iter()
            .map(|name| {
                let path = staged.join(name);
                fs::write(&path, format!("new {name}")).unwrap();
                (name.to_string(), path)
            })
            .collect();

        let pairs = plan(&bin, "boo-gui", &extracted).unwrap();
        assert_eq!(pairs.len(), 2, "boo-mcp is not installed here, so it is not added");
        replace(&pairs).unwrap();
        assert_eq!(fs::read(bin.join("boo-gui")).unwrap(), b"new boo-gui");
        assert_eq!(fs::read(bin.join("boo")).unwrap(), b"new boo");
        assert!(!bin.join("boo-mcp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(bin.join("boo-gui")).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }

        fs::write(bin.join(".boo-gui.old"), b"x").unwrap();
        fs::write(bin.join(".boo.exe.new"), b"x").unwrap();
        fs::write(bin.join(".other.old"), b"x").unwrap();
        cleanup(&bin);
        assert!(!bin.join(".boo-gui.old").exists());
        assert!(!bin.join(".boo.exe.new").exists());
        assert!(bin.join(".other.old").exists());

        assert_eq!(plan(&bin, "boo-headless", &extracted).unwrap_err(), "the archive has no boo-headless");
    }

    #[test]
    fn retires_binaries_the_archive_no_longer_holds() {
        let s = Scratch::new("retire");
        fs::create_dir_all(&s.0).unwrap();
        for name in ["boo-gui.exe", "boo.exe", "boo-mcp.exe", "boo-headless.exe", "notes.txt"] {
            fs::write(s.0.join(name), b"old").unwrap();
        }
        let extracted: Vec<(String, PathBuf)> =
            ["boo-gui.exe", "boo.exe"].iter().map(|name| (name.to_string(), s.0.join("staged").join(name))).collect();
        let names: Vec<String> = BINARIES.iter().map(|b| format!("{b}.exe")).collect();
        let retired = retire(&s.0, &names, &extracted);
        assert_eq!(retired, [s.0.join("boo-mcp.exe"), s.0.join("boo-headless.exe")]);
        assert!(!s.0.join("boo-mcp.exe").exists() && !s.0.join("boo-headless.exe").exists());
        assert!(!s.0.join(".boo-mcp.exe.old").exists(), "a file that does not run is deleted at once");
        assert!(s.0.join("boo-gui.exe").exists() && s.0.join("boo.exe").exists(), "the archive keeps these");
        assert!(s.0.join("notes.txt").exists(), "only Boo binaries go");
    }

    #[test]
    fn rolls_back_when_a_file_fails() {
        let s = Scratch::new("rollback");
        fs::write(s.0.join("boo-gui"), b"old gui").unwrap();
        fs::write(s.0.join("new-gui"), b"new gui").unwrap();
        // The second source is missing, so staging fails before any swap.
        let pairs = vec![(s.0.join("new-gui"), s.0.join("boo-gui")), (s.0.join("missing"), s.0.join("boo"))];
        assert!(replace(&pairs).is_err());
        assert_eq!(fs::read(s.0.join("boo-gui")).unwrap(), b"old gui");
        assert!(!s.0.join(".boo-gui.new").exists());
        assert!(!s.0.join("boo").exists());
        // A failure at commit undoes the swaps already made.
        fs::write(s.0.join("boo"), b"new cli").unwrap();
        fs::write(s.0.join(".boo.old"), b"old cli").unwrap();
        fs::write(s.0.join(".boo-gui.new"), b"staged").unwrap();
        rollback(&[(s.0.join("boo"), Some(s.0.join(".boo.old")))], &[s.0.join(".boo-gui.new")]);
        assert_eq!(fs::read(s.0.join("boo")).unwrap(), b"old cli");
        assert!(!s.0.join(".boo.old").exists());
        assert!(!s.0.join(".boo-gui.new").exists());
    }

    #[test]
    fn finds_the_app_bundle_of_an_exe() {
        let bundle = app_bundle(Path::new("/Applications/Boo.app/Contents/MacOS/boo-gui"));
        assert_eq!(bundle.as_deref(), Some(Path::new("/Applications/Boo.app")));
        assert_eq!(app_bundle(Path::new("/usr/local/bin/boo-gui")), None);
        assert_eq!(app_bundle(Path::new("/opt/Boo.app/Contents/Resources/boo-gui")), None);
        assert_eq!(app_bundle(Path::new("/opt/Boo/Contents/MacOS/boo-gui")), None);
    }

    #[test]
    fn unpacks_and_swaps_an_app_bundle() {
        let s = Scratch::new("bundle");
        let archive = s.0.join("a.tar.gz");
        tar_gz(
            &archive,
            &[
                ("boo-2.0.0-x/README.txt", b"readme"),
                ("boo-2.0.0-x/Boo.app/Contents/Info.plist", b"plist"),
                ("boo-2.0.0-x/Boo.app/Contents/MacOS/boo-gui", b"new gui"),
                ("boo-2.0.0-x/Boo.app/Contents/MacOS/boo-server", b"new server"),
            ],
        );
        let installed = s.0.join("Applications/Boo.app");
        fs::create_dir_all(installed.join("Contents/MacOS")).unwrap();
        fs::write(installed.join("Contents/MacOS/boo-gui"), b"old gui").unwrap();
        fs::write(installed.join("Contents/MacOS/stale"), b"x").unwrap();

        let staging = bundle_staging(&installed);
        let new = extract_bundle(&archive, ArchiveKind::TarGz, "boo-gui", &staging).unwrap();
        assert!(new.ends_with("boo-2.0.0-x/Boo.app"));
        replace_bundle(&new, &installed).unwrap();
        assert_eq!(fs::read(installed.join("Contents/MacOS/boo-gui")).unwrap(), b"new gui");
        assert_eq!(fs::read(installed.join("Contents/MacOS/boo-server")).unwrap(), b"new server");
        assert!(!installed.join("Contents/MacOS/stale").exists(), "the whole bundle is replaced");
        assert!(!sibling(&installed, "old").exists());

        // The next start removes the staging folder.
        assert!(staging.exists());
        cleanup(&installed.join("Contents/MacOS"));
        assert!(!staging.exists());

        let err = extract_bundle(&archive, ArchiveKind::TarGz, "boo-headless", &s.0.join("x")).unwrap_err();
        assert_eq!(err, "the archive has no app bundle with boo-headless");
        assert!(extract_bundle(&archive, ArchiveKind::Zip, "boo-gui", &s.0.join("y")).is_err());
    }

    #[test]
    fn refuses_a_bundle_entry_outside_the_archive() {
        let s = Scratch::new("bundle-evil");
        let archive = s.0.join("a.tar.gz");
        tar_gz(&archive, &[("Boo.app/Contents/MacOS/boo-gui", b"gui"), ("../evil", b"x")]);
        let out = s.0.join("out");
        assert!(extract_bundle(&archive, ArchiveKind::TarGz, "boo-gui", &out).is_err());
        assert!(!s.0.join("evil").exists());
    }

    #[test]
    fn puts_the_old_bundle_back_when_the_swap_fails() {
        let s = Scratch::new("bundle-fail");
        let installed = s.0.join("Boo.app");
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("marker"), b"old").unwrap();
        assert!(replace_bundle(&s.0.join("missing.app"), &installed).is_err());
        assert_eq!(fs::read(installed.join("marker")).unwrap(), b"old");
    }
}
