//! The Permissions page (macOS): the app's code signature, Full Disk Access,
//! and buttons into System Settings' privacy panes. Programs run in a
//! terminal are attributed to Boo, so their prompts show up as Boo's.

use std::path::Path;
use std::sync::OnceLock;

use boo_plugin::egui::Ui;
use boo_plugin::style::{Button, ButtonSize};
use boo_plugin::{Host, Theme};

use super::status;
use crate::form;

/// The privacy panes, as `x-apple.systempreferences` anchors.
pub const PANES: &[(&str, &str, &str)] = &[
    ("Files and Folders", "Per-folder grants, if you'd rather not give Full Disk Access.", "Privacy_FilesAndFolders"),
    (
        "Developer Tools",
        "Add Boo with + to let programs built or downloaded in the terminal skip the first-launch security scan.",
        "Privacy_DevTools",
    ),
    ("Automation", "Scripts run with osascript ask once per app they control.", "Privacy_Automation"),
];

/// The System Settings URL of privacy pane `anchor`.
pub fn pane_url(anchor: &str) -> String {
    format!("x-apple.systempreferences:com.apple.preference.security?{anchor}")
}

/// Who signed the running app.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub adhoc: bool,
    pub signer: String,
}

impl Signature {
    /// From `codesign -dvv` output (it writes to stderr): the first
    /// `Authority=` line, ad-hoc when it says `Signature=adhoc` or names none.
    pub fn parse(output: &str) -> Self {
        let signer = output.lines().find_map(|l| l.strip_prefix("Authority=")).map(str::trim).map(str::to_string);
        let adhoc = output.lines().any(|l| l.trim() == "Signature=adhoc") || signer.is_none();
        Self { adhoc, signer: signer.unwrap_or_else(|| "Unsigned".into()) }
    }

    /// The running binary's signature, read once (it cannot change).
    pub fn current() -> &'static Signature {
        static CURRENT: OnceLock<Signature> = OnceLock::new();
        CURRENT.get_or_init(|| {
            let Ok(exe) = std::env::current_exe() else { return Self::parse("") };
            let output = boo_plugin::process::command("/usr/bin/codesign").arg("-dvv").arg(exe).output();
            match output {
                Ok(out) => Self::parse(&String::from_utf8_lossy(&out.stderr)),
                Err(_) => Self::parse(""),
            }
        })
    }

    pub fn label(&self) -> String {
        if self.adhoc {
            "Ad-hoc (permissions reset on update)".into()
        } else {
            self.signer.clone()
        }
    }
}

/// Whether Boo has Full Disk Access. There is no API for it; the user's TCC
/// database is readable only with it, and opening it never prompts.
pub fn has_full_disk_access(home: &Path) -> bool {
    std::fs::File::open(home.join("Library/Application Support/com.apple.TCC/TCC.db")).is_ok()
}

#[derive(Default)]
pub struct Page {
    full_disk_access: bool,
}

impl Page {
    /// Checks Full Disk Access again (the window opening counts as coming back).
    pub fn refresh(&mut self, home: &Path) {
        self.full_disk_access = cfg!(target_os = "macos") && has_full_disk_access(home);
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host, home: &Path) {
        if !cfg!(target_os = "macos") {
            form::group(ui, theme, "", |g| g.note("Privacy permissions are managed by macOS only."));
            return;
        }
        let signature = Signature::current();
        form::group(ui, theme, "Code Signature", |g| {
            g.row("Signed by", "", |ui| status(ui, theme, !signature.adhoc, &signature.label()));
        });
        form::footer(
            ui,
            theme,
            "macOS remembers permissions per code signature. An ad-hoc signature changes with every build, \
             so each update asks again.",
        );
        let granted = self.full_disk_access;
        let mut recheck = false;
        form::group(ui, theme, "Privacy", |g| {
            g.row(
                "Full Disk Access",
                "Covers Desktop, Documents, Downloads, iCloud Drive and external volumes for everything run in Boo, \
                 so shells and tools stop triggering folder prompts.",
                |ui| {
                    if ui.add(Button::secondary("Open\u{2026}").size(ButtonSize::Sm)).clicked() {
                        host.open_external(&pane_url("Privacy_AllFiles"));
                        recheck = true;
                    }
                    status(ui, theme, granted, if granted { "Granted" } else { "Not granted" });
                },
            );
            for (label, help, anchor) in PANES {
                g.row(label, help, |ui| {
                    if ui.add(Button::secondary("Open\u{2026}").size(ButtonSize::Sm)).clicked() {
                        host.open_external(&pane_url(anchor));
                    }
                });
            }
        });
        form::footer(ui, theme, "Changes apply to programs started afterwards. Boo rechecks when you open this page.");
        if recheck {
            self.refresh(home);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_reads_codesign_output() {
        let signed = "Executable=/A\nAuthority=Developer ID Application: Me (TEAM)\nAuthority=Apple Root CA\n";
        let parsed = Signature::parse(signed);
        assert!(!parsed.adhoc);
        assert_eq!(parsed.label(), "Developer ID Application: Me (TEAM)");
        let adhoc = Signature::parse("Executable=/A\nSignature=adhoc\n");
        assert!(adhoc.adhoc);
        assert!(adhoc.label().starts_with("Ad-hoc"));
        assert_eq!(Signature::parse("").signer, "Unsigned");
    }

    #[test]
    fn panes_open_system_settings() {
        assert_eq!(
            pane_url("Privacy_AllFiles"),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
        );
    }

    #[test]
    fn full_disk_access_needs_the_tcc_database() {
        let home = std::env::temp_dir().join(format!("boo-fda-{}", std::process::id()));
        assert!(!has_full_disk_access(&home));
        let dir = home.join("Library/Application Support/com.apple.TCC");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TCC.db"), "").unwrap();
        assert!(has_full_disk_access(&home));
        let _ = std::fs::remove_dir_all(&home);
    }
}
