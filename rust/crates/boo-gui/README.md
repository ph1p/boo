# boo-gui

The cross-platform Boo window, drawn with egui. `app.rs` is a thin
coordinator: it owns the state, runs the frame loop and calls into the
chrome. Everything on screen around the terminals is a part in
`src/chrome/`.

## Parts

| Module | Part | Slot | Feature |
| --- | --- | --- | --- |
| `status_bar.rs` | `StatusBar`: the plugins' status items | bottom (or top) | always |
| `workspace_bar.rs` | `WorkspaceBar`: workspace pills, rename, `+` | header, or a side strip | `workspace-bar` |
| `header.rs` | `Header`: a bare drag strip under the traffic lights when the workspaces are not in the header | header | always |
| `sidebar.rs` | `Sidebar`: plugin panel strip plus built-in `SidebarPanel`s | left or right | always |
| `agents_panel.rs` | `AgentsPanel`: the sidebar's agent list | in the sidebar | `sidebar-agents` |
| `find_bar.rs` | `FindBar`: search the focused terminal | overlay | `find-bar` |
| `dialogs.rs` | `ConfirmClose`, `ConfirmDiscard`, `ConfirmTabMove`, `FolderPickerPart`, `approval` | overlay | always |
| `tab_bar.rs` | `StandardTabBar` (horizontal or vertical, from `tabOverflowMode`) and `HorizontalTabBar`, behind the `TabBar` trait | per pane | always |
| `vertical_tab_bar.rs` | `VerticalTabBar`: tabs as a list left of the pane | per pane | `vertical-tabs` |
| `tab_drag.rs` | tab drag and drop for both bars: reorder, move, split, swap, workspace-pill hover | per pane | `tab-drag` |
| `tab_ops.rs`, `tab_menu.rs` | `TabOp` (sent as `ChromeAction::Tab`) and the tab and group menus | per pane | always; group items `tab-groups` |
| `panes.rs` | `SplitLayout`, behind the `PaneLayout` trait: one island per pane, the gap between them the divider | the rest | always |
| `islands.rs` | `IslandLayout`: where every region goes, its gaps and its card | - | always |
| `modes.rs` | copy mode and quick select, behind the `TermMode` trait | over a terminal | `copy-mode`, `quick-select` |
| `input.rs` | `InputRouter`: keys, text, wheel and mouse to the terminals | - | always |

Support modules: `model.rs` (`Model`, the state parts read), `tokens.rs`
(`Tokens`, the color roles) and `mod.rs` (the contract and the part list).

## The contract

A part implements `chrome::Part`:

```rust
pub trait Part {
    fn id(&self) -> &'static str;
    fn slot(&self, cx: &Cx) -> Slot;           // Top, Bottom, Left, Right, Overlay
    fn extent(&self, cx: &Cx) -> f32 { 0.0 }   // bar height or panel width; 0 hides it
    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx,
            plugins: &mut PluginHost) -> Vec<ChromeAction>;
    fn on_action(&mut self, action: Action, cx: &Cx) -> bool { false }
    fn keyboard(&self, cx: &Cx) -> Keyboard { Keyboard::None }
    fn modal(&self, cx: &Cx) -> bool { false }
}
```

- A part draws in the rect it is given. The island layout (below) decides
  where bars and side panels go; the panes get what is left. Overlays get
  the whole window and draw after the panes.
- It reads state through `Cx`: the `Model` (workspace, views, workspaces,
  agents, where panes were drawn), the `Tokens` and the core. It cannot
  change the app.
- It answers with `ChromeAction`s (switch workspace, close a tab, run an
  `Action`, run a plugin command...). The app applies them after the part
  drew. A part may keep its own UI state (the rename field, the find text).
- `on_action` lets a part claim an app action: the find bar takes
  `Action::Find`, the folder picker `Action::OpenFolder`.
- `keyboard` and `modal` tell input routing when a part holds the keyboard
  or the mouse.

The tab strip and the pane layout have their own traits, since they draw per
pane:

- `TabBar::split(pane) -> (bar, body)` and
  `TabBar::show(ui, bar, pane, focused, cx) -> Vec<ChromeAction>`.
- `PaneLayout::layout(tree, outer) -> (pane rects, dividers)`, plus
  `divider_at`, `resize`, `padding` and `paint_focus`.

Terminal modes implement `TermMode` (`key`, `text`, `paint`, `end`...) and are
listed as `ModeEntry { action, restarts, start }` in `modes::standard()`.

## Islands

The window follows Swift Boo's island design: the sidebar and each pane are
rounded cards on the window backdrop, a uniform gap apart; the header, a
side workspace strip and the status bar are bare strips. `islands.rs` holds
it as plain data, so rearranging the window is a data change:

```json
{"regions": [
  {"id": "status", "parts": ["status-bar"], "edge": "bottom", "size": {"fixed": 28},
   "outer": "footerBottomGap", "inner": "footerTopGap", "cross": "gap"},
  {"id": "header", "parts": ["workspace-bar", "header"], "edge": "top", "size": "part",
   "outer": "barGap", "inner": "headerBottomGap", "cross": "gap"},
  {"id": "sidebar", "parts": ["sidebar"], "edge": "right", "size": "part",
   "outer": "gap", "inner": "gap",
   "card": {"fill": "surface", "border": "chrome", "radius": "outer"}},
  {"id": "panes", "edge": "fill", "outer": "gap",
   "card": {"fill": "pane", "border": "pane", "radius": "inner", "focus": true}}
]}
```

- Regions are carved off the window in list order; the `fill` region (the
  panes) takes the rest, with its `outer` gap on each edge nothing was
  carved from.
- `parts` names the parts that may draw a region; the first one present
  with a non-zero `extent` wins, and none hides the region and its gaps.
  `size` is `"part"` (the part's `extent`) or `{"fixed": n}`.
- `outer`, `inner` and `cross` are `islands::Metrics` names (`gap`, `barGap`,
  `headerBottomGap`, `footerTopGap`, `footerBottomGap`) or `{"points": n}`.
- `card` paints an island with `paint_island`: `fill` (`surface`, `pane`,
  `bar`), `border` (`chrome`, `pane`) and `radius` (`outer` 10, `inner` 8,
  `control` 7). On the `fill` region it is each pane's card; `focus` gives
  the focused pane the `focus_border`.
- `resolve(layout, window, metrics, extent)` is pure: it computes every
  rect with no egui context, so the geometry is tested on its own.

`Chrome::islands` is `None` by default: the layout then is
`IslandLayout::standard` for the `sidebarPosition` and
`workspaceBarPosition` settings (the workspaces in the header, or in a
46 pt strip on the left or right with a compact 36 pt header). Set it to
another `IslandLayout` to rearrange the window in code. A bar or side part
no region names gets a region of its own from its `Slot`.

## Colors

Parts never name a color. `Tokens::from_theme(&boo_plugin::Theme)` derives
the roles once a frame (`window`, `surface`, `bar`, `tab_strip`,
`tab_active`, `text`, `text_dim`, `accent`, `warning`, `error`...). A new
theme recolors every part.

## Add, remove or replace a part

All parts are listed in one place, `Chrome::standard()` in `src/chrome/mod.rs`.

- Remove one: delete its line there, or call `chrome.remove("find-bar")`.
- Add one: implement `Part` and push it in `Chrome::standard()`, or
  `chrome.replace(Box::new(MyPart))` on a `Chrome` you build.
- Replace one: give the new part the same `id()` and use `chrome.replace`.
- Replace the tab strip or the layout: set `chrome.tab_bar` or
  `chrome.layout` to your own `TabBar` or `PaneLayout`.
- Start the window with your chrome: `BooApp::with_chrome(cc, core, chrome)`.

Vertical tabs, tab groups and tab drag and drop are a new `TabBar`. Extra OS
windows (detached panes, the quick terminal) live in `src/windows/`. When a
part needs the app to do something new, add a `ChromeAction` variant and
handle it in `BooApp::apply`.

## Features

The default build has everything (`default = ["all-plugins", "all-chrome"]`).

| Feature | Turns on |
| --- | --- |
| `copy-mode` | copy mode (Cmd+Shift+C on macOS, Ctrl+Shift+X elsewhere) |
| `quick-select` | quick select |
| `find-bar` | the find bar |
| `workspace-bar` | the workspace bar |
| `sidebar-agents` | the sidebar's agent list |
| `detached-panes` | move the focused pane into its own window (Primary+Shift+J) and back (Primary+Shift+M) |
| `quick-terminal` | a borderless always-on-top terminal at the top of the screen (Primary+Shift+K, command `app.quick_terminal`) |
| `tab-drag` | drag tabs: reorder, move to another pane, drop on an edge to split, Option/Alt over a pane to swap, hover a workspace pill to switch |
| `vertical-tabs` | the vertical tab list when `tabOverflowMode` is Vertical, and its toggle in the tab menu |
| `tab-groups` | tab group chips, tints, collapsing and the group menus (rename, color, ungroup, close) |
| `vibrancy` | the window material (`windowMaterial` Vibrancy, `translucentTerminals`): a blur behind a translucent window background, sidebar and bars; `objc2`/`objc2-app-kit` on macOS, `window-vibrancy` on Windows |
| `all-chrome` | all of the above |
| `quick-terminal-global-hotkey` | the quick terminal's system-wide hotkey (`quickTerminalHotkey`, default `opt+space`), with the `global-hotkey` crate; not in `all-chrome` |

The global hotkey works on macOS, Windows and X11. Wayland has no global
hotkeys: there the in-app shortcut and the `app.quick_terminal` command still
toggle the quick terminal. When another app holds the keys, registration fails
and the reason is kept in `QuickTerminalWindow::hotkey_problem` (Swift's
`hotKeyProblem`).

The window material (`src/native/vibrancy.rs`) follows the settings live. On
macOS an `NSVisualEffectView` sits behind the content view, in the theme's
light or dark appearance. Windows 11 gets Mica, Windows 10 Acrylic. Linux has
no blur: the window is plain translucent where the compositor allows it,
with a stronger backdrop tint. Terminal panes keep the theme background, at
0.75 with `translucentTerminals`. Without the feature the window is opaque.

The windows live in `src/windows/`: `detached.rs` and `quick_terminal.rs` hold
the tested state, `view.rs` and the `view` submodules draw the egui viewports.

Both survive a relaunch saved with `--save`. A detached pane stays in its
workspace in the session file; `detachedPanes` (Rust only, Swift ignores it)
lists `{paneID, workspaceID, frame}` to detach it again. The quick terminal
uses Swift's `quickTerminal` key, `{tabs: [folder], activeIndex}`, and its
first show starts a new shell in that folder.

A minimal build, with no plugins and no optional chrome:

```sh
cargo build -p boo-gui --no-default-features
```

Pick parts back in: `--no-default-features --features find-bar,copy-mode`.
