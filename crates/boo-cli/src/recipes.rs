//! `boo recipe`: share saved workspace layouts as files or links. Pure local
//! file work: no socket, so it also runs outside a Boo terminal.

use crate::{take_value, Output};
use boo_core::path::percent_decode;
use boo_core::recipe::{self, Recipe};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub const USAGE: &str = "usage: boo recipe list
       boo recipe export <name> [file|-]   Print a recipe, or write it to a file
       boo recipe import <file|url|-> [--name N] [--force]
       boo recipe path                     The folder recipes are saved in";

/// Largest recipe `import` accepts, in bytes.
const MAX_BYTES: usize = 1_000_000;

/// Where `import` reads from besides files: tests replace both.
pub struct Sources<'a> {
    pub fetch: &'a mut dyn FnMut(&str) -> Result<String, String>,
    pub stdin: &'a mut dyn FnMut() -> String,
}

/// `~/.boo/recipes` for the `HOME` (or `USERPROFILE`) in `env`.
pub fn recipes_dir(env: &HashMap<String, String>) -> Option<PathBuf> {
    Some(boo_core::path::boo_dir(&|key| env.get(key).cloned())?.join("recipes"))
}

/// Runs `boo recipe <args>` against `env`'s home folder with the real
/// network and stdin.
pub fn run(args: &[String], env: &HashMap<String, String>) -> Output {
    let mut fetch = curl;
    let mut stdin = || {
        let mut text = String::new();
        let _ = std::io::stdin().take(MAX_BYTES as u64 + 1).read_to_string(&mut text);
        text
    };
    command(args, env, &mut Sources { fetch: &mut fetch, stdin: &mut stdin })
}

pub fn command(args: &[String], env: &HashMap<String, String>, sources: &mut Sources<'_>) -> Output {
    let Some(dir) = recipes_dir(env) else { return Output::new("boo: HOME is not set", 1) };
    let home = env.get("HOME").map(String::as_str);
    let mut rest: Vec<String> = args.to_vec();
    if rest.is_empty() {
        return Output::new(USAGE, 2);
    }
    match rest.remove(0).as_str() {
        "list" | "ls" => {
            let names: Vec<String> = recipe::list(&dir).into_iter().map(|e| e.name).collect();
            if names.is_empty() {
                Output::new(format!("no recipes in {}", dir.display()), 0)
            } else {
                Output::new(names.join("\n"), 0)
            }
        }
        "path" => Output::new(dir.to_string_lossy(), 0),
        "export" => {
            let force = take_flag("--force", &mut rest);
            let Some(name) = rest.first().cloned() else { return Output::new(USAGE, 2) };
            let target = rest.get(1).cloned();
            let entry = match recipe::entry(&name, &dir) {
                Ok(entry) => entry,
                Err(error) => return Output::new(format!("boo: {}", error.message(home)), 1),
            };
            let text = match std::fs::read_to_string(&entry.path) {
                Ok(text) => text,
                Err(error) => return Output::new(format!("boo: cannot read {}: {error}", entry.path), 1),
            };
            // Never hand out a file the importer would refuse.
            if let Err(reason) = Recipe::parse(&text) {
                return Output::new(format!("boo: {} is not a valid recipe: {reason}", entry.path), 1);
            }
            match target.as_deref() {
                None | Some("-") => Output::new(text.trim_end(), 0),
                Some(file) => {
                    if Path::new(file).exists() && !force {
                        return Output::new(format!("boo: {file} exists; use --force to overwrite"), 1);
                    }
                    match std::fs::write(file, &text) {
                        Ok(()) => Output::new(format!("wrote {file}"), 0),
                        Err(error) => Output::new(format!("boo: cannot write {file}: {error}"), 1),
                    }
                }
            }
        }
        "import" => {
            let force = take_flag("--force", &mut rest);
            let Some(chosen) = take_value("--name", &mut rest) else {
                return Output::new("--name needs a value", 2);
            };
            let Some(source) = rest.first().cloned() else { return Output::new(USAGE, 2) };
            let text = if source == "-" {
                (sources.stdin)()
            } else if is_url(&source) {
                match (sources.fetch)(&normalize_url(&source)) {
                    Ok(text) => text,
                    Err(error) => return Output::new(format!("boo: {error}"), 1),
                }
            } else {
                match std::fs::read_to_string(&source) {
                    Ok(text) => text,
                    Err(error) => return Output::new(format!("boo: cannot read {source}: {error}"), 1),
                }
            };
            if text.len() > MAX_BYTES {
                return Output::new("boo: that file is too large to be a recipe", 1);
            }
            let mut parsed = match Recipe::parse(&text) {
                Ok(parsed) => parsed,
                Err(reason) => return Output::new(format!("boo: {source} is not a valid recipe: {reason}"), 1),
            };
            let name = chosen
                .or_else(|| parsed.name.clone().filter(|n| !n.trim().is_empty()))
                .unwrap_or_else(|| default_name(&source));
            let file = dir.join(recipe::file_name(&name));
            if file.exists() && !force {
                return Output::new(
                    format!("boo: recipe \"{name}\" exists ({}); use --name or --force", file.display()),
                    1,
                );
            }
            parsed.name = Some(name.clone());
            if let Err(error) = parsed.save(&name, &dir) {
                return Output::new(format!("boo: cannot save the recipe: {error}"), 1);
            }
            Output::new(
                format!(
                    "imported \"{name}\" to {}\nA recipe can run commands in its tabs. Read it before you run it.",
                    file.display()
                ),
                0,
            )
        }
        _ => Output::new(USAGE, 2),
    }
}

pub(crate) fn take_flag(name: &str, args: &mut Vec<String>) -> bool {
    match args.iter().position(|a| a == name) {
        Some(index) => {
            args.remove(index);
            true
        }
        None => false,
    }
}

pub fn is_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("boo://")
}

/// The URL to download: unwraps `boo://recipe?url=…` and turns GitHub and
/// gist page links into their raw files.
pub fn normalize_url(url: &str) -> String {
    let mut url = url.trim().to_string();
    if url.to_ascii_lowercase().starts_with("boo://") {
        let inner = url
            .split_once('?')
            .and_then(|(_, query)| query.split('&').find_map(|pair| pair.strip_prefix("url=")))
            // Query strings write a space as `+`.
            .map(|raw| percent_decode(&raw.replace('+', " ")));
        match inner {
            Some(inner) => url = inner,
            None => return url,
        }
    }
    let stripped = url.split(['?', '#']).next().unwrap_or(&url).trim_end_matches('/').to_string();
    if let Some(path) = stripped.strip_prefix("https://gist.github.com/") {
        // user/id, or just id; `/raw` serves the newest file.
        if path.split('/').count() <= 2 && !path.is_empty() {
            return format!("https://gist.githubusercontent.com/{path}/raw");
        }
    }
    if let Some(path) = stripped.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() >= 5 && parts[2] == "blob" {
            return format!("https://raw.githubusercontent.com/{}/{}/{}", parts[0], parts[1], parts[3..].join("/"));
        }
    }
    url
}

/// The recipe name when neither `--name` nor the file gives one: the last
/// path segment without `.json`.
fn default_name(source: &str) -> String {
    let base = source.split(['?', '#']).next().unwrap_or(source).trim_end_matches('/');
    let last = base.rsplit(['/', '\\']).next().unwrap_or(base);
    let stem = last.strip_suffix(".json").unwrap_or(last);
    if stem.is_empty() || stem == "raw" {
        "recipe".into()
    } else {
        stem.into()
    }
}

/// Downloads with the system `curl`: http(s) only, small, and bounded in
/// time. Using curl keeps a TLS stack out of this tiny binary.
fn curl(url: &str) -> Result<String, String> {
    let output = boo_core::process::command("curl")
        .args(["-fsSL", "--proto", "=http,https", "--max-time", "20", "--max-filesize", "1000000", "--", url])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run curl: {error}"))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("download failed: {}", if why.is_empty() { "curl error" } else { &why }));
    }
    String::from_utf8(output.stdout).map_err(|_| "the download is not text".to_string())
}
