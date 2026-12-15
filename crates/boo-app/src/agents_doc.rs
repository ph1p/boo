//! `~/.boo/AGENTS.md`: a short guide that tells a coding agent how to change
//! Boo's settings, layouts, themes, hooks and plugins by editing files.
//!
//! The first line carries a version marker. [`ensure`] writes the file when
//! it is missing and replaces it when the marker is older than this build's.
//! A file without the marker is the user's own and is never touched.

use boo_core::recipe::{Direction, Node, Recipe, Tab};
use boo_ipc::command::AVAILABLE_EVENTS;
use std::io;
use std::path::Path;

/// Bump when [`render`]'s text changes, so installed copies update.
pub const VERSION: u32 = 3;
const MARKER_PREFIX: &str = "<!-- boo-agents-doc v";

/// Writes `AGENTS.md` in `config_dir` (`~/.boo`) if it is missing or an
/// older generated copy. Returns whether it wrote. Errors are for the
/// caller to ignore or log: this file is a convenience.
pub fn ensure(config_dir: &Path) -> io::Result<bool> {
    let path = config_dir.join("AGENTS.md");
    let existing = std::fs::read_to_string(&path).ok();
    if !needs_write(existing.as_deref()) {
        return Ok(false);
    }
    boo_core::settings::write_atomically(&path, render().as_bytes())?;
    Ok(true)
}

/// The version in a generated file's first line; None without the marker.
fn marker_version(text: &str) -> Option<u32> {
    let line = text.lines().next()?;
    line.strip_prefix(MARKER_PREFIX)?.strip_suffix(" -->")?.trim().parse().ok()
}

/// Missing file: write. Generated and older: write. Anything else (user
/// edited, no marker, same or newer version): keep.
fn needs_write(existing: Option<&str>) -> bool {
    match existing {
        None => true,
        Some(text) => marker_version(text).is_some_and(|version| version < VERSION),
    }
}

fn example_recipe() -> String {
    let tab = |command: &str| Tab { command: Some(command.into()), ..Tab::default() };
    let recipe = Recipe {
        name: Some("web".into()),
        folder: "~/dev/app".into(),
        layout: Node::Split {
            direction: Direction::Right,
            ratio: 0.6,
            a: Box::new(Node::Tabs(vec![tab("pnpm dev")])),
            b: Box::new(Node::Split {
                direction: Direction::Down,
                ratio: 0.5,
                a: Box::new(Node::Tabs(vec![tab("pnpm test --watch")])),
                b: Box::new(Node::Tabs(Vec::new())),
            }),
        },
        sidebar: None,
    };
    serde_json::to_string_pretty(&recipe.to_json()).unwrap_or_default()
}

pub fn render() -> String {
    let events: String = AVAILABLE_EVENTS.iter().map(|e| format!("- `{e}`\n")).collect();
    TEMPLATE
        .replace("@VERSION@", &VERSION.to_string())
        .replace("@RECIPE@", &example_recipe())
        .replace("@EVENTS@", events.trim_end())
}

const TEMPLATE: &str = r##"<!-- boo-agents-doc v@VERSION@ -->
# Changing Boo's configuration

This file is for coding agents. Boo writes it. Delete the first line to keep
your own edits: Boo then never replaces the file.

Everything lives in `~/.boo/`. Edit the files with your normal file tools.
Back up a file before a large change. Keep every file valid JSON.

## Settings

File: `~/.boo/settings.json`. One JSON object, one key per setting
(for example `fontSize`, `themeName`). Read the file first and copy the
shape of keys that exist. Do not add `null` values: Boo ignores them.

Boo applies changes to the theme keys while it runs: `themeName`,
`autoTheme`, `darkThemeName`, `lightThemeName`, `chromeContrast`,
`interfaceSize`, `windowMaterial`, `translucentTerminals`, `customThemesV2`.
Other keys take effect after Boo restarts. Tell the user when a restart is
needed.

## Layouts (recipes)

A recipe is a saved workspace layout: folder, splits and tabs, with commands
typed into each tab. File: `~/.boo/recipes/<name>.json`. The name is the
file name without `.json`.

Fields:

- `folder`: the workspace folder. Absolute or `~/...`.
- `layout`: a node. Either `{"tabs": [tab, ...]}` for one pane, or a split.
  An empty `tabs` list opens one plain tab.
- Split node: `{"split": "right" | "down", "ratio": 0.6, "a": node, "b": node}`.
  `right` puts `a` left of `b`. `down` puts `a` above `b`. `ratio` is the
  share of `a`, between 0 and 1.
- Tab: `command` (typed into the shell at start), `cwd` (absolute, `~/...`
  or relative to `folder`), `env` (object of strings). All optional.

Example:

```json
@RECIPE@
```

Share and import recipes with the `boo` command. It works in any shell:

- `boo recipe list`
- `boo recipe export <name> [file]`
- `boo recipe import <file|url> [--name N] [--force]`
- `boo recipe path`

A recipe runs commands. Never import or write one with commands the user
did not ask for.

## Themes

Custom themes are the array `customThemesV2` in `settings.json`. Each entry
has `name`, `foreground`, `background`, `cursor` (objects `{"r":0-255,
"g":0-255,"b":0-255}`), `selectionHex` (like `"#44475a"`), `ansiColors`
(16 such objects) and an optional `accentHex`. Names must be unique.
Select a theme with `themeName`.

To import a theme file, use the theme import in Boo's Settings. It reads
iTerm2 `.itermcolors` and Ghostty theme files.

## Hooks

A hook is a script that runs when Boo emits an event. Make it executable
(`chmod +x`).

- `~/.boo/hooks/<event>` runs for that event.
- Every file in `~/.boo/hooks/<event>.d/` runs too, in name order.
- `~/.boo/hooks/any` and `~/.boo/hooks/any.d/*` run for every event.

The script gets one JSON line on stdin: `{"event": "<name>", "data": {...}}`.
It also gets the environment variable `BOO_EVENT`. Hooks run in the
background. A hook that is still running when its event fires again is
skipped. A hook is stopped after 30 seconds. Boo checks the folder for new
files every 2 seconds.

Events and common `data` keys: `pane_id` on most; `cwd_changed` has `path`;
`title_changed` has `title`; `cmd_ended` has `command`, `exit_code`,
`duration` (seconds); `theme_changed` has `name`, `is_dark`.

@EVENTS@

Example `~/.boo/hooks/cmd_ended`:

```sh
#!/bin/sh
# Notify when a command fails.
read -r line
case "$line" in *'"exit_code":0'*) ;; *) printf '\a' ;; esac
```

## Plugins

Plugins are built into Boo. There is no folder for user plugins. Turn a
plugin off by adding its id to the `disabledPluginIDs` array in
`settings.json`. Ids: `agents`, `bookmarks`, `browser`, `command-history`,
`debug`, `docker`, `file-tree-local`, `file-tree-remote`, `git-panel`,
`hosts`, `kube`, `notes`, `1password`, `recording`, `remote-control`,
`snippets`, `system-info`, `tasks`, `updater`, `welcome`.
`kube`, `1password` and `debug` start off.

## The `boo` command

Inside a Boo terminal, `boo help` lists the commands: agents, messages,
layouts and recipes. `boo help <command>` shows one of them.
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-agents-doc-{}", boo_core::Id::new()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decides_what_to_write() {
        assert!(needs_write(None));
        assert!(needs_write(Some("<!-- boo-agents-doc v0 -->\nold")));
        assert!(!needs_write(Some(&format!("<!-- boo-agents-doc v{VERSION} -->\nsame"))));
        assert!(!needs_write(Some(&format!("<!-- boo-agents-doc v{} -->\nnewer", VERSION + 1))));
        assert!(!needs_write(Some("my own notes")));
        assert!(!needs_write(Some("")));
    }

    #[test]
    fn render_carries_marker_events_and_a_valid_recipe() {
        let text = render();
        assert_eq!(marker_version(&text), Some(VERSION));
        for event in AVAILABLE_EVENTS {
            assert!(text.contains(&format!("`{event}`")), "{event}");
        }
        assert!(!text.contains("@RECIPE@") && !text.contains("@EVENTS@"));
        let example = example_recipe();
        assert!(Recipe::parse(&example).is_ok(), "{example}");
        assert!(text.contains(&example));
    }

    #[test]
    fn ensure_writes_once_and_respects_user_edits() {
        let dir = temp();
        assert!(ensure(&dir).unwrap());
        assert!(!ensure(&dir).unwrap());
        let file = dir.join("AGENTS.md");
        std::fs::write(&file, "<!-- boo-agents-doc v0 -->\nold").unwrap();
        assert!(ensure(&dir).unwrap());
        assert_eq!(marker_version(&std::fs::read_to_string(&file).unwrap()), Some(VERSION));
        std::fs::write(&file, "mine").unwrap();
        assert!(!ensure(&dir).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
