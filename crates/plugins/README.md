# Boo plugins (Rust)

Every feature beyond the terminal itself is a crate in this folder. A crate
depends on `boo-plugin` (the API) and never on `boo-gui` (the host). The host
picks plugins at build time through cargo features. Removing a plugin from the
build, or swapping one for another, does not change any other crate.

## Anatomy

```
crates/plugins/<name>/
  Cargo.toml          # package boo-plugin-<name>, depends on ../../boo-plugin
  src/lib.rs          # pub fn register(registry: &mut Registry)
  src/*.rs            # model (pure, unit-tested), fetch (process/fs), view (egui)
```

`register` adds any mix of the following contributions:

- `registry.add_plugin(impl Plugin)`: a sidebar panel, status items, commands,
  declared settings and reactions to `PluginEvent`s.
- `registry.add_viewer(impl ContentViewer)`: draws tabs of a `ContentType`.
- `registry.add_window(impl Window)`: a floating window, opened by id or by its
  `window.<id>` command.

The smallest complete example is `debug/`. Start a new plugin by copying it.

## Rules

1. **Keep the layers apart.**
   - Model: parsing and state, with no egui and no I/O. Unit-test it.
   - Fetch: runs commands through `boo_plugin::process::run` with a timeout.
     Fetches run off the UI thread through `Poller` or `Task`.
   - View: thin egui code over the model.
2. **Never block the UI thread.** That covers git, docker, kubectl, ssh, op,
   and file walks over big trees. `update()` and `sidebar()` run every frame.
3. **Reach the app only through `cx.host`.**
   - Open tabs with `open_file`, `open_tab` or `new_tab`.
   - Type into the shell with `exec`, `send_text` or `cd`.
   - Use the settings methods, `control(...)` for anything in the Boo
     control protocol, `open_window` and `run_command`.
   - Show a panel as a tab of its own (an "island") with
     `open_island(id, direction)`. A window whose `Window::island` returns
     `true` opens that way too, in place of an OS window: its `show_native`
     draws into the tab with no title band and a clear backdrop.
   - Offer parts of the panel as islands of their own with `islands()`
     (`IslandSpec::new("branches", "Branches").icon("git-branch")`) and
     draw each in `island(id, ui, cx)`. The host draws the header and
     scrolls; draw only the rows. Each island can sit in the sidebar
     column or open as a card of a panel pane, under the id `plugin/id`.
     The main panel is always an island too, under the plugin id. In an
     island the host names the panel: a `Header` draws its actions,
     status and context into the island's header row, not a row of its
     own.
4. **Keep plugin ids and setting keys stable.** Saved settings are keyed by
   them, so a rename drops what users set.
   Declare each setting as a `SettingField` in the manifest; the Settings
   window renders them.
5. **Prefix command ids with the plugin id** (`git.commit`). Write shortcuts in
   `Shortcut` syntax (`Primary+Shift+G`). Shortcuts must work on QWERTZ.
6. **Use the theme from `cx.theme`.** Use the helpers in `boo_plugin::ui`
   (`section`, `row`, `empty`, `error`, `search`, `tool_button`) so panels look
   alike. Take every font size, padding, radius and icon from
   `boo_plugin::style`: `Type::Body.font()`, `Space::MD`, `Size::ROW`,
   `Radius::CONTROL`, `Icon::Folder` with `paint_icon` or
   `ui.icon_button(Icon::Plus, "Add")`. Manifest icons are SF Symbol names
   (`folder`); `Icon::from_symbol` maps them to the bundled Lucide icons. No
   literal font sizes (a test checks), no emoji or text glyphs as icons, no
   faux bold.
7. **Platforms.** Code must build on macOS, Linux and Windows. Gate OS-specific
   calls with `cfg`, and degrade to a message rather than fail. A plugin that
   cannot work on a system or architecture says so in its manifest:
   `.only_on(SYSTEMS)` or `.not_on(SYSTEMS)`, with
   `const SYSTEMS: &[Platform] = &[Platform::new("windows", "aarch64")];`.
   Boo keeps it off there.
8. **Build only your crate.** Use `cargo test -p boo-plugin-<name>`,
   `cargo clippy -p boo-plugin-<name> --all-targets -- -D warnings` and
   `cargo fmt -p boo-plugin-<name>`. Do not run `cargo clean` or release
   builds.
9. **New dependencies** must be small and pure Rust, with default features
   off where possible. Disk space is tight.
