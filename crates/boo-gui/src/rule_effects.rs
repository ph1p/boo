//! What the rules engine asks of the window: desktop notifications, links to
//! open, approvals for `sendText` and paused rules.
//! The engine itself runs in `boo_app::rules_runtime`.

use std::path::Path;

use boo_app::rules_runtime::RuleEffect;
use boo_plugin::Confirm;

use crate::core::GuiCore;
use crate::plugin_host::PluginHost;

/// The command the approval dialog runs on Allow, followed by the fingerprint.
const ALLOW: &str = "rules.allow:";
/// The command the paused-rule dialog runs on Resume, followed by the rule id.
const RESUME: &str = "rules.resume:";

/// Shows what the rules fired since the last call. Returns the links to open
/// (in the order they fired).
pub fn apply(core: &GuiCore, plugins: &mut PluginHost) -> Vec<String> {
    let mut links = Vec::new();
    for effect in core.handler().take_rule_effects() {
        match effect {
            RuleEffect::Notify { title, body, .. } => {
                let _ = crate::native::notify::send(&title, &body);
            }
            RuleEffect::OpenLink { link, cwd, .. } => links.push(resolve_link(&link, cwd.as_deref())),
            RuleEffect::Approve { rule_id, fingerprint } => plugins.ask(
                Confirm::new(
                    format!("Rule \u{201c}{rule_id}\u{201d} wants to type into this terminal"),
                    "Allow",
                    format!("{ALLOW}{fingerprint}"),
                )
                .message("Allowed rules type their text from now on. Settings \u{2192} Rules resets approvals."),
            ),
            RuleEffect::Suspended(rule_id) => plugins.ask(
                Confirm::new(
                    format!("Rule \u{201c}{rule_id}\u{201d} fired too often and was paused"),
                    "Resume",
                    format!("{RESUME}{rule_id}"),
                )
                .message("It fired more than 10 times in 10 seconds."),
            ),
        }
    }
    links
}

/// Runs a rules dialog's answer. False for any other command.
pub fn run_command(id: &str, core: &GuiCore) -> bool {
    if let Some(fingerprint) = id.strip_prefix(ALLOW) {
        core.handler().allow_rule(fingerprint);
    } else if let Some(rule_id) = id.strip_prefix(RESUME) {
        core.handler().resume_rule(rule_id);
    } else {
        return false;
    }
    true
}

/// `link` ready to open: URLs as they are, `~` paths from home and relative
/// paths from the tab's folder `cwd`.
pub fn resolve_link(link: &str, cwd: Option<&str>) -> String {
    if link.contains("://") || link.starts_with("mailto:") {
        return link.to_string();
    }
    if let Some(rest) = link.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest).to_string_lossy().into_owned();
        }
    }
    match cwd {
        Some(cwd) if Path::new(link).is_relative() => {
            // Join each `/` part, so the path gets native separators.
            link.split('/').fold(Path::new(cwd).to_path_buf(), |p, part| p.join(part)).to_string_lossy().into_owned()
        }
        _ => link.to_string(),
    }
}

/// The viewer tab a local file `url` (a path or `file://` URL) opens in when
/// `autoDetectContentType` is on: images, PDFs, Markdown, recordings and
/// videos that exist. `None` for anything else.
pub fn viewer_for(url: &str) -> Option<(boo_core::content::ContentType, String)> {
    let path = match url.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None if Path::new(url).is_absolute() => url.to_string(),
        None => return None,
    };
    let kind = boo_plugin::files::content_type_for(&path)?;
    Path::new(&path).is_file().then_some((kind, path))
}

/// `%20`-style escapes of a `file://` path decoded; invalid escapes stay.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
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
    fn links_resolve_against_the_tab_folder() {
        assert_eq!(resolve_link("https://x.dev/a", Some("/w")), "https://x.dev/a");
        let report = Path::new("/w").join("out").join("report.pdf");
        assert_eq!(resolve_link("out/report.pdf", Some("/w")), report.to_string_lossy());
        let abs = if cfg!(windows) { r"C:\abs\a.png" } else { "/abs/a.png" };
        assert_eq!(resolve_link(abs, Some("/w")), abs);
        assert_eq!(resolve_link("a.png", None), "a.png");
    }

    #[test]
    fn file_urls_decode_escapes() {
        assert_eq!(percent_decode("/a%20b/c%2"), "/a b/c%2");
        assert_eq!(percent_decode("/plain"), "/plain");
    }

    #[test]
    fn only_existing_viewer_files_open_in_a_viewer() {
        let dir = std::env::temp_dir().join(format!("boo-rule-effects-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("a b.png");
        std::fs::write(&image, b"png").unwrap();
        let text = dir.join("notes.txt");
        std::fs::write(&text, b"hi").unwrap();
        let path = image.to_string_lossy().into_owned();

        let (kind, found) = viewer_for(&path).expect("image");
        assert_eq!(kind, boo_core::content::ContentType::ImageViewer);
        assert_eq!(found, path);
        let url = format!("file://{}", path.replace(' ', "%20"));
        assert_eq!(viewer_for(&url).map(|(_, p)| p), Some(path));
        assert_eq!(viewer_for(&text.to_string_lossy()), None, "text stays");
        assert_eq!(viewer_for(&dir.join("gone.png").to_string_lossy()), None, "missing");
        assert_eq!(viewer_for("https://x.dev/a.png"), None, "remote");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
