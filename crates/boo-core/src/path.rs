//! Path string helpers with Foundation's `NSString` semantics, so names and
//! folders come out as the Swift app makes them.

use std::path::{Path, PathBuf};

/// `~/.boo`, from `HOME` (or `USERPROFILE`) in `env`; None when neither is set.
pub fn boo_dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |key: &str| env(key).filter(|value| !value.is_empty());
    let home = set("HOME").or_else(|| set("USERPROFILE"))?;
    Some(Path::new(&home).join(".boo"))
}

/// `path` with `suffix` after its file name: `boo.log` and `.1` give `boo.log.1`.
pub fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// A path separator: `/`, and on Windows also `\`.
fn is_separator(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// Last component: `/a/b/` gives `b`, `/` gives `/`, `` gives ``.
pub fn last_path_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches(is_separator);
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    match trimmed.rfind(is_separator) {
        Some(slash) => &trimmed[slash + 1..],
        None => trimmed,
    }
}

/// The path without its last component: `/a/b` gives `/a`, `/a` gives `/`,
/// `a` gives ``. On Windows `C:\a` gives `C:\`.
pub fn deleting_last_path_component(path: &str) -> String {
    let trimmed = path.trim_end_matches(is_separator);
    if trimmed.is_empty() {
        return if path.is_empty() { String::new() } else { "/".into() };
    }
    match trimmed.rfind(is_separator) {
        Some(0) => "/".into(),
        Some(slash) => {
            let parent = trimmed[..slash].trim_end_matches(is_separator);
            if cfg!(windows) && parent.len() == 2 && parent.ends_with(':') {
                // A drive needs its separator to name the root: `C:\`.
                trimmed[..=parent.len()].to_string()
            } else {
                parent.to_string()
            }
        }
        None => String::new(),
    }
}

/// Joins `component` to `path` with one slash.
pub fn appending_path_component(path: &str, component: &str) -> String {
    if path.is_empty() {
        return component.to_string();
    }
    format!("{}/{}", path.trim_end_matches('/'), component.trim_start_matches('/'))
}

/// `~` and `~/…` expanded with `home`; other paths unchanged.
pub fn expanding_tilde(path: &str, home: &str) -> String {
    if path == "~" {
        home.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        appending_path_component(home, rest)
    } else {
        path.to_string()
    }
}

/// Removes `.` and `..` components, repeated and trailing slashes. Leaves a
/// relative path relative.
pub fn standardizing(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if absolute || parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// The local path of a `file://` URL, percent-decoded, without a trailing
/// slash; nil for any other URL.
pub fn file_url_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let decoded = percent_decode(rest);
    let trimmed = decoded.trim_end_matches('/');
    Some(if trimmed.is_empty() && decoded.starts_with('/') { "/".into() } else { trimmed.to_string() })
}

/// Decodes `%XX` escapes (UTF-8, lossy); a malformed escape stays as written.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(byte) =
                std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components() {
        assert_eq!(last_path_component("/a/b/"), "b");
        assert_eq!(last_path_component("/"), "/");
        assert_eq!(last_path_component(""), "");
        assert_eq!(last_path_component("~"), "~");
        assert_eq!(deleting_last_path_component("/a/b"), "/a");
        assert_eq!(deleting_last_path_component("/a"), "/");
        assert_eq!(deleting_last_path_component("a"), "");
        assert_eq!(deleting_last_path_component("/"), "/");
        assert_eq!(appending_path_component("/a/", "b"), "/a/b");
    }

    #[test]
    fn standardize_and_tilde() {
        assert_eq!(standardizing("/a/./b/../c/"), "/a/c");
        assert_eq!(standardizing("/.."), "/");
        assert_eq!(standardizing("a/../../b"), "../b");
        assert_eq!(expanding_tilde("~/x", "/home/u"), "/home/u/x");
        assert_eq!(expanding_tilde("~", "/home/u"), "/home/u");
        assert_eq!(expanding_tilde("/x", "/home/u"), "/x");
    }

    #[test]
    fn file_urls() {
        assert_eq!(file_url_path("file:///a/b%20c.html").as_deref(), Some("/a/b c.html"));
        assert_eq!(file_url_path("file://localhost/a/").as_deref(), Some("/a"));
        assert_eq!(file_url_path("https://x.org"), None);
        assert_eq!(file_url_path("file:///a%2"), Some("/a%2".into()));
    }
}
