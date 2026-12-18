//! Boo's file locations: everything lives under `~/.boo/`.

use std::path::{Path, PathBuf};

/// The files Boo reads and writes, rooted at a home folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BooPaths {
    home: PathBuf,
}

impl BooPaths {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// `$HOME` (or `%USERPROFILE%`); None when neither is set.
    pub fn from_env() -> Option<Self> {
        let home = std::env::var("HOME")
            .ok()
            .filter(|h| !h.is_empty())
            .or_else(|| std::env::var("USERPROFILE").ok().filter(|h| !h.is_empty()))?;
        Some(Self::new(home))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// `~/.boo/`
    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".boo")
    }

    /// `~/.boo/boo.sock`: the installed app's control socket.
    pub fn socket_path(&self) -> PathBuf {
        self.config_dir().join("boo.sock")
    }

    /// `~/.boo/boo-dev.sock`: a development build's socket.
    pub fn dev_socket_path(&self) -> PathBuf {
        self.config_dir().join("boo-dev.sock")
    }

    /// `~/.boo/session.json`
    pub fn session_file(&self) -> PathBuf {
        self.config_dir().join("session.json")
    }

    /// `~/.boo/settings.json`
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir().join("settings.json")
    }

    /// `~/.boo/profiles.json` (absent = none).
    pub fn profiles_file(&self) -> PathBuf {
        self.config_dir().join("profiles.json")
    }

    /// `~/.boo/rules.json` (absent = no rules).
    pub fn rules_file(&self) -> PathBuf {
        self.config_dir().join("rules.json")
    }

    /// `~/.boo/run/`
    pub fn run_dir(&self) -> PathBuf {
        self.config_dir().join("run")
    }

    /// `~/.boo/logs/crash.log`: panics, with thread and backtrace.
    pub fn crash_log(&self) -> PathBuf {
        self.config_dir().join("logs").join("crash.log")
    }

    /// `~/.boo/logs/boo.log`: the debug log, written while the `debugLogging`
    /// setting is on (`boo_core::log`).
    pub fn debug_log(&self) -> PathBuf {
        self.config_dir().join("logs").join("boo.log")
    }

    /// `~/.boo/hooks/`: user scripts run on events (see `hooks`).
    pub fn hooks_dir(&self) -> PathBuf {
        self.config_dir().join("hooks")
    }

    /// `~/.boo/AGENTS.md`: how an agent edits Boo's configuration.
    pub fn agents_doc_file(&self) -> PathBuf {
        self.config_dir().join("AGENTS.md")
    }

    /// `~/.boo/recipes/`: saved workspace layouts (`*.json`).
    pub fn recipes_dir(&self) -> PathBuf {
        self.config_dir().join("recipes")
    }

    /// `~/.boo/layouts/`: the layouts new workspaces open with, one per
    /// folder plus `default.json` (`recipe::saved_layout`).
    pub fn layouts_dir(&self) -> PathBuf {
        self.config_dir().join("layouts")
    }

    /// `~/.boo/recordings/`: session recordings (`*.cast`) unless the
    /// `recordingsFolder` setting names another folder.
    pub fn recordings_dir(&self) -> PathBuf {
        self.config_dir().join("recordings")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_swift() {
        let paths = BooPaths::new("/home/me");
        assert_eq!(paths.socket_path(), PathBuf::from("/home/me/.boo/boo.sock"));
        assert_eq!(paths.dev_socket_path(), PathBuf::from("/home/me/.boo/boo-dev.sock"));
        assert_eq!(paths.session_file(), PathBuf::from("/home/me/.boo/session.json"));
        assert_eq!(paths.settings_file(), PathBuf::from("/home/me/.boo/settings.json"));
        assert_eq!(paths.profiles_file(), PathBuf::from("/home/me/.boo/profiles.json"));
        assert_eq!(paths.rules_file(), PathBuf::from("/home/me/.boo/rules.json"));
        assert_eq!(paths.hooks_dir(), PathBuf::from("/home/me/.boo/hooks"));
        assert_eq!(paths.agents_doc_file(), PathBuf::from("/home/me/.boo/AGENTS.md"));
        assert_eq!(paths.recipes_dir(), PathBuf::from("/home/me/.boo/recipes"));
        assert_eq!(paths.recordings_dir(), PathBuf::from("/home/me/.boo/recordings"));
    }
}
