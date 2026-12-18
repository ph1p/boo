//! The grammars this Boo can highlight with: the ones built in, and large
//! ones downloaded on first use into `~/.boo/grammars/v1`. A downloaded
//! package is a release asset (`boo-grammar-<id>-<version>-<target>.<ext>`)
//! checked against its `.sha256` before it is loaded.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use boo_grammars::{Grammar, Package};
use boo_plugin::poll::Waker;
use tree_sitter_highlight::HighlightConfiguration;

/// Where a package that is not ready stands on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Downloadable; not on this machine yet.
    Missing,
    Installing,
    Failed(String),
}

/// A grammar Boo can use, with its queries compiled on first use.
pub struct Loaded {
    grammar: Grammar,
    config: OnceLock<Option<HighlightConfiguration>>,
}

impl Loaded {
    /// The compiled queries; `None` when they do not compile.
    pub fn config(&'static self) -> Option<&'static HighlightConfiguration> {
        self.config.get_or_init(|| crate::highlight::build(&self.grammar)).as_ref()
    }
}

#[derive(Default)]
struct Store {
    grammars: HashMap<&'static str, &'static Loaded>,
    /// Packages whose library was looked for on disk.
    looked: HashSet<&'static str>,
    installing: HashSet<&'static str>,
    failed: HashMap<&'static str, String>,
    /// Packages the person said "Not now" to, this session.
    declined: HashSet<&'static str>,
}

impl Store {
    fn add(&mut self, grammars: Vec<Grammar>) {
        for grammar in grammars {
            let loaded: &'static Loaded = Box::leak(Box::new(Loaded { grammar, config: OnceLock::new() }));
            self.grammars.insert(loaded.grammar.name, loaded);
        }
    }
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| {
    let mut store = Store::default();
    store.add(boo_grammars::built_in());
    Mutex::new(store)
});

/// Bumped whenever grammars arrive, so editors highlight again.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Changes when a grammar becomes available.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// The folder downloaded grammars live in. The `v1` matches the library
/// interface (`boo_grammars::abi::SYMBOL`).
pub fn dir() -> Option<PathBuf> {
    Some(boo_core::path::boo_dir(&|key| std::env::var(key).ok())?.join("grammars").join("v1"))
}

fn library(package: &Package) -> Option<PathBuf> {
    Some(dir()?.join(format!("{}.{}", package.id, std::env::consts::DLL_EXTENSION)))
}

/// Loads the downloaded library of `package`, without holding the store.
fn load(package: &'static Package) -> Result<Vec<Grammar>, String> {
    let path = library(package).ok_or("no home folder")?;
    let grammars = boo_grammars::load(&path)?;
    if grammars.is_empty() {
        return Err(format!("{} holds no grammars", path.display()));
    }
    Ok(grammars)
}

/// Records the outcome of loading `package`.
fn loaded(package: &'static Package, result: Result<Vec<Grammar>, String>) {
    let mut store = store();
    match result {
        Ok(grammars) => {
            store.add(grammars);
            store.failed.remove(package.id);
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        Err(error) => {
            store.failed.insert(package.id, error);
        }
    }
}

/// The grammar `name`, loading its downloaded package on first use.
pub fn grammar(name: &str) -> Option<&'static Loaded> {
    let package = {
        let mut store = store();
        if let Some(loaded) = store.grammars.get(name) {
            return Some(*loaded);
        }
        let package = boo_grammars::package_of(name)?;
        if !store.looked.insert(package.id) {
            return None;
        }
        package
    };
    if library(package).is_some_and(|p| p.is_file()) {
        loaded(package, load(package));
    }
    store().grammars.get(name).copied()
}

/// The install offer for the grammar `name`: its package and where that
/// stands. `None` when the grammar is ready, unknown or declined.
pub fn offer(name: &str) -> Option<(&'static Package, State)> {
    if grammar(name).is_some() {
        return None;
    }
    let package = boo_grammars::package_of(name)?;
    let store = store();
    if store.declined.contains(package.id) {
        None
    } else if store.installing.contains(package.id) {
        Some((package, State::Installing))
    } else if let Some(error) = store.failed.get(package.id) {
        Some((package, State::Failed(error.clone())))
    } else {
        Some((package, State::Missing))
    }
}

/// Hides the install offer for `package` until Boo restarts.
pub fn decline(package: &'static Package) {
    store().declined.insert(package.id);
}

/// Downloads and loads `package` in the background; `waker` runs when it is
/// done.
pub fn install(package: &'static Package, waker: Option<Waker>) {
    {
        let mut store = store();
        if !store.installing.insert(package.id) {
            return;
        }
        store.failed.remove(package.id);
    }
    std::thread::spawn(move || {
        loaded(package, download(package).and_then(|()| load(package)));
        let mut store = store();
        store.installing.remove(package.id);
        store.looked.insert(package.id);
        drop(store);
        if let Some(wake) = waker {
            wake();
        }
    });
}

/// The release asset of `package` for this build.
fn asset_name(package: &Package, version: &str) -> String {
    format!("boo-grammar-{}-{version}-{}.{}", package.id, boo_update::TARGET, std::env::consts::DLL_EXTENSION)
}

/// The release to take grammars from: this build's, or for a plain cargo
/// build the newest published one.
fn release_version() -> Result<String, String> {
    if boo_update::is_release_build() {
        return Ok(boo_update::current_version().to_string());
    }
    let releases = boo_update::fetch::fetch_releases(boo_update::DEFAULT_FEED)?;
    releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| r.version.clone())
        .filter(|v| !v.is_prerelease())
        .max()
        .map(|v| v.to_string())
        .ok_or_else(|| "no published Boo release to take grammars from".to_string())
}

/// Downloads the library of `package` into [`dir`], checked against the
/// release's SHA-256 file. `BOO_GRAMMARS_URL` replaces the release folder
/// (`{DOWNLOADS}/v{version}`), for testing.
fn download(package: &Package) -> Result<(), String> {
    use boo_update::fetch::{download_checked, published_sha256};

    let (base, version) = match std::env::var("BOO_GRAMMARS_URL") {
        Ok(url) if !url.is_empty() => (url, boo_update::current_version().to_string()),
        _ => {
            let version = release_version()?;
            (format!("{}/v{version}", boo_update::DOWNLOADS), version)
        }
    };
    let asset = asset_name(package, &version);
    let url = format!("{}/{asset}", base.trim_end_matches('/'));
    let expected = published_sha256(&url, &asset)
        .map_err(|e| format!("no {} grammar for this system in Boo {version} ({e})", package.label))?;
    let target = library(package).ok_or("no home folder")?;
    let folder = target.parent().ok_or("no grammar folder")?;
    std::fs::create_dir_all(folder).map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let part = folder.join(format!(".{asset}.part"));
    download_checked(&url, &part, &expected)?;
    std::fs::rename(&part, &target).map_err(|e| format!("cannot write {}: {e}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_grammars_are_ready() {
        assert!(grammar("rust").is_some_and(|g| g.config().is_some()));
        assert_eq!(offer("rust"), None);
        assert_eq!(offer("no such grammar"), None);
    }

    /// The release script builds exactly the downloadable packages.
    #[test]
    fn release_script_packages_the_downloads() {
        let mut downloads: Vec<&str> = boo_grammars::PACKAGES.iter().filter(|p| p.downloadable).map(|p| p.id).collect();
        let script = include_str!("../../../../scripts/package-grammars.sh");
        let line = script.lines().find_map(|l| l.strip_prefix("DOWNLOADABLE=")).expect("DOWNLOADABLE");
        let mut packaged: Vec<&str> = line.trim_matches('"').split_whitespace().collect();
        downloads.sort_unstable();
        packaged.sort_unstable();
        assert_eq!(downloads, packaged);
    }

    #[test]
    fn assets_name_package_version_and_target() {
        let sql = boo_grammars::package_of("sql").expect("sql");
        let name = asset_name(sql, "1.2.3");
        assert!(name.starts_with("boo-grammar-sql-1.2.3-"), "{name}");
        assert!(name.ends_with(std::env::consts::DLL_EXTENSION), "{name}");
        // The updater must never take a grammar for an app archive.
        let target = boo_update::current_target().expect("target");
        assert_eq!(boo_update::target::pick_asset([name.as_str()], &target), None);
    }
}
