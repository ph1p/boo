//! Workspace and tab group colors.

use crate::path;

/// Colors for workspaces and tab groups; raw names are Swift's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceColor {
    None,
    Blue,
    Purple,
    Green,
    Orange,
    Red,
    Yellow,
    Pink,
}

impl WorkspaceColor {
    pub const ALL: [WorkspaceColor; 8] =
        [Self::None, Self::Blue, Self::Purple, Self::Green, Self::Orange, Self::Red, Self::Yellow, Self::Pink];

    /// Every color but `None`, in order.
    pub const PALETTE: [WorkspaceColor; 7] =
        [Self::Blue, Self::Purple, Self::Green, Self::Orange, Self::Red, Self::Yellow, Self::Pink];

    pub fn raw(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Green => "green",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Pink => "pink",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|color| color.raw() == raw)
    }

    /// The preset as RGB, 0–255.
    pub fn rgb(self) -> Option<(u8, u8, u8)> {
        match self {
            Self::None => None,
            Self::Blue => Some((77, 143, 232)),
            Self::Purple => Some((139, 92, 246)),
            Self::Green => Some((52, 199, 89)),
            Self::Orange => Some((255, 159, 10)),
            Self::Red => Some((255, 69, 58)),
            Self::Yellow => Some((255, 214, 10)),
            Self::Pink => Some((255, 55, 95)),
        }
    }

    pub fn label(self) -> String {
        let raw = self.raw();
        raw[..1].to_uppercase() + &raw[1..]
    }

    /// A color that stays the same for a project across launches and
    /// machines: FNV-1a of its git root, or of the folder itself.
    pub fn auto_for_folder(folder: &str, home: &str) -> Self {
        let key = git_root(folder, home).unwrap_or_else(|| path::standardizing(&path::expanding_tilde(folder, home)));
        Self::auto_for_key(&key)
    }

    fn auto_for_key(key: &str) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in key.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        Self::PALETTE[(hash % Self::PALETTE.len() as u64) as usize]
    }
}

/// Nearest folder at or above `folder` holding `.git` (a directory, or a
/// file in worktrees and submodules).
pub fn git_root(folder: &str, home: &str) -> Option<String> {
    let mut dir = path::standardizing(&path::expanding_tilde(folder, home));
    while !dir.is_empty() {
        if std::path::Path::new(&path::appending_path_component(&dir, ".git")).exists() {
            return Some(dir);
        }
        let parent = path::deleting_last_path_component(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    None
}
