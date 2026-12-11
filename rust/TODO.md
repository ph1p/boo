# Boo Rust — open work

## Not yet tested in the running app

- [ ] Click through round 4 in a running dev build: titlebar workspaces, several windows, profiles and rules, agent jump, quick terminal hotkey.
- [ ] Click through round 5: Undo Close revives processes, profile font/size/padding/colour/badge, rule action editor, quit prompt across windows, Ask agent menu in the quick terminal, status bar ports/connection/order, workspace drag between row and stack.

## Gaps left after round 4

- [x] Undo Close: bring back the processes of a closed tab.
- [x] Profiles set font family and size, tab colour, badge and padding per tab.
- [x] Settings page to edit rule actions.
- [x] Agent tasks use profiles.
- [x] Ask about unsaved editors when quitting from the last window.
- [x] Unsaved-editor dialog switches to the editor's workspace.
- [x] "Ask agent" pill in the quick terminal.
- [x] Menu on the "Ask agent" pill to pick an agent.
- [x] Status bar: ports and connection items.
- [x] Status bar: reorder items.
- [x] Drag a workspace between the titlebar row and the stack.

## Gaps left after round 5

- [x] Mouse hit-testing (`chrome/input.rs`) uses each pane's own cell size.
- [x] Profile fonts resolve any installed family by name (looked up off the UI thread; the font shows a frame after the lookup ends).
- [x] A revived terminal's `BOO_PANE_ID` follows its tab to the new pane.
- [x] Settings UI for the agents plugin's `taskProfile`.
- [x] Status bar order settings list live plugin items (taken from the previous frame).
- [x] Reorder workspaces inside the titlebar stack (Move Up / Move Down menu, not drag).
- [x] Lists and panels no longer bounce: egui's kinetic coasting and rubber band are off.

## Left open

- [x] No global font-family setting; only profiles pick a family.
- [x] Drag to reorder inside the titlebar stack (the stack menu is native).
- [ ] Click through round 6: per-pane mouse hits, named profile fonts, pane ID after revive, task profile select, live status items, stack reorder, scroll feel.

## Terminal core: libghostty-vt

- [x] `boo-term` owns its cell, color, flag and mode types; `boo-gui`,
      `boo-app` and plugins no longer depend on `alacritty_terminal`.
- [x] Spike: libghostty-vt core behind the `ghostty` cargo feature
      (`alacritty` stays default). Own FFI in `boo-term/src/terminal/ghostty`,
      zig build from `Vendor/ghostty` in `build.rs` (~60 s cold). Same
      `Terminal` API; all boo-term tests pass on both cores except
      `title_reset`. `boo-gui --features boo-term/ghostty` runs: colors,
      wide and clustered graphemes (mode 2027 on, as in Ghostty), alt
      screen, wrap and input checked live.
- [x] Frames from the render state: damage from its dirty rows, one
      `CELLS_RAW` read per row, raw cells decoded in Rust (layout checked
      by a test against `ghostty_cell_get`), style read once per style run.
      Release bench (200x50, 16 MB SGR + CJK), ghostty vs alacritty: feed
      154-177 MB/s vs 100-114 MB/s; a frame of cells 31 µs vs 57 µs; one
      line fed and the full frame redrawn 96 µs vs 60 µs (was 262 µs).
- [x] Zig 0.17.1 in CI: the `rust-ghostty` job builds and tests the core
      on Linux, macOS and Windows (MSVC links `ghostty-vt-static.lib`).
- [x] Title stack (CSI 22/23 t) stays unsupported, as in Ghostty itself.
- [ ] Ghostty core gaps before it can be default:
      - Scrollback is capped in whole pages; boo clamps history in Rust.
      - Selection and search live in Rust (the C API has neither).
      - OSC 52 read: vt has `OPT_CLIPBOARD_READ` (sync reply); boo serves
        reads on neither core yet (`pty.rs` drops `ClipboardLoad`).

## Performance

- [x] Fast window resize lags. During a live window resize every frame re-fits
      every tab of every shown pane (`app.rs` draw, `TabView::fit`): each size
      change reflows the grid and scrollback (`Terminal::resize`) and sends
      SIGWINCH, so the shell redraws its prompt each frame. Only sidebar drags
      defer this (`Chrome::resizing`). Fix: treat a changing window size like a
      sidebar drag (keep grids, clip, one resize ~100 ms after the size settles),
      then profile what is left (chrome text layout, surface reconfigure).
- [x] Add a frame-time bench for a resize storm next to `frame_bench`.

## Competitors (Rex, herdr) and Boo's USP

Rex (superlogical.com/rex): libghostty terminal + multiplexer; sessions live on
a server and survive client restarts; Mac/iOS/Windows clients; Lua config and
scripting; status protocol for programs; resume rules; SSH/Tailscale remote.
No worktrees.

herdr (herdr.dev): terminals live in a core server (`hc`) and outlive the app;
agents report state over the open OSC 7501 protocol; helpers start/steer/wait
like `boo run`; worktree spaces; SSH machines in one sidebar; phone apps
(iOS/Android) with an inbox; layout and mod gallery; Apache-2.0.

**Boo's USP:** the agent workbench. Terminal, file tree, git, docker, kube,
editor and viewers in one window, plus agent orchestration with a review step:
`boo run` on its own worktree, `boo diff` / `merge` / `discard` with user
approval, agent timeline and inbox, MCP server, web remote control, and one
codebase for macOS, Linux and Windows. Neither competitor reviews and merges an
agent's branch for you; Rex has no worktrees at all. Lead with that.

### Where Boo falls behind

- [x] Terminals outlive the app: run PTYs in a background server so quitting,
      updating or a crash keeps shells and agents running (both have this).
      Undo Close retention is only a start.
- [x] Resume agents after a reboot: record each agent's session ID and restart
      it with `--resume` / `--continue` (Rex resume rules).
- [x] Open agent status protocol: accept OSC 7501 (herdr) next to the Claude
      hook and process detection, so any agent can report working/done/needs-you.
- [x] Remote machines in the sidebar: attach to a Boo server on another host
      over SSH, with its agents in the same inbox.
- [x] Phone client: the web remote control works on a phone; add an inbox view
      (needs-you/done/working), a key bar and dictation-friendly compose, and
      never resize the desktop terminal while a phone watches.
- [x] Push notifications when away (ntfy or similar), per-status settings,
      sounds, dock badge (Rex).
- [x] Activity view grouped by priority: blocked, failed, done, working (Rex).
- [x] Go to Anything: one palette for tabs, panes, workspaces, agents, files
      and actions (Rex cmd+P); the quick switcher covers part of it.
- [x] Shareable layouts and recipes: export/import by URL, a small gallery
      (herdr has 300+ layouts).
- [x] Agent-editable config: plain files plus an `AGENTS.md` that tells an agent
      how to change Boo's settings, layouts and plugins (herdr).
- [x] Scriptable events: let scripts react to tab, agent and command events
      (Rex Lua events), building on recipes and the socket API.
- [x] Theme import from Ghostty and iTerm2 (check what exists first).
- [x] Floating and minimised panes, best-fit split, balance (Rex).
- [x] Agents close only what they opened: scope agent socket commands to the
      tabs and panes the agent created (Rex).
- [x] Linux client parity: Rex has none, herdr has one; make the Rust build the
      reference on Linux and ship packages (deb/rpm/AppImage, aarch64 too).

## Gaps left after round 6

- [ ] Click through round 7: background PTY server (quit and relaunch keeps
      shells), agent resume, OSC 7501 states, phone inbox, notifications and
      dock badge, Go to Anything, recipe export/import, hooks, theme import,
      floating/minimised panes, global font, dropdown placement, live resize.
- [x] PTY server: replay after a ring wrap starts at a safe boundary behind an
      SGR reset; reattach builds the emulator at the pty's size and then
      resizes; `agent_event` resolves the tab from `BOO_TOKEN`; bounded
      per-client queues; orphaned terminals are reaped after two list passes.
- [x] Settings toggle for `persistentTerminals` (unix only). The Makefile has
      no Rust `.app` target; `scripts/package.sh` ships `boo-ptyd`.
- [x] Floating and minimised panes are saved in sessions (`floatingPanes`,
      `minimisedPanes`) and listed by `get_layout` with a `state` field.
- [x] Editor and sidebar font settings are read (`UserFont`).
- [x] Theme import accepts a Ghostty catalog name; settings has a search.
- [x] Phone client colour renderer (`ghostty-vt.wasm`) is back.
- [x] Remote machines: a lost tab keeps its screen with a dim notice;
      `accept-new` host keys; `remote_list` times out after 1.5 s; closing a
      tab while disconnected queues the kill until the host is back.
- [x] Remote machines: `boo-ptyd` lists each terminal's foreground pid, name
      and command line (protocol 1.2, sent only to peers that speak it); a
      per-host poll feeds agent detection and `at_shell` for remote tabs.
- [x] Foreground processes are reported at all: `report_processes` runs once a
      second from the tick and sets each tab's process, icon and
      `process_changed` event (nothing called `report_process` before).
- [x] A restored hidden pane goes back to its old slot (saved in sessions);
      `cycle_focus`, boo-gui pane cycling and the quick switcher reach floating
      and minimised panes.
- [x] Git, tasks, snippets and bookmarks follow the sidebar font.
- [x] `boo` CLI asks the socket (`whoami`) for its current tab and pane
      instead of trusting a stale `BOO_TAB_ID`.

## Gaps left after round 7

- [ ] Remote foreground detection is not tried against a real host
      (Remote Login is off on the dev machine).
- [x] Inbox `presence()` for remote tabs: the agent is gone once the remote
      shell is back at its prompt (no Background state without a pid).
- [x] Cycling and agent focus raise a floating pane; directional focus picks
      the nearest tiled or floating pane by geometry.
- [x] Confirm dialogs (close workspace, move last tab, unsaved editor, agent
      approval, plugin confirms) are the shared `ui::Dialog` sheet on every
      platform: symbol, bold title, right-aligned footer, Return and Escape.
- [ ] Click through: dialog sheets, floating-pane focus, remote presence.

## Design polish

- [x] macOS traffic lights centred in the 40 pt title bar.
- [x] Sidebar resize grip hidden at rest; it fades in on hover and drag.
- [x] Panel header in the design system (`boo_plugin::ui::Header`, rules on
      the type): title, context, status, at most four actions. Every built-in
      panel and the Agents panel use it; second rows use `ui::toolbar`.
- [x] The header is pinned: `Plugin::sidebar_header` draws it (and toolbar
      rows) in a fixed strip; the body scrolls under it with a hairline once
      scrolled. Panels show a bare header in empty states too.
- [ ] Check the hairline under a pinned header while scrolling (needs a
      wheel scroll in the running app).
- [ ] Click through every panel header (git, docker, kube, notes, hosts,
      remote files, 1Password) in the running app.
- [x] Header padding even: the grip overlays the card top (grows in on
      hover, accent while dragged); no top inset; action glyphs align with
      the panel's right inset.
- [x] Workspace groups show in the title-bar row: tinted tray, chip with
      collapse toggle and group menu, count badge when collapsed; a group
      cut by the stack keeps its chip.
- [x] Native menus: tab bar "More" and "All Tabs", workspace overflow,
      docker right-click menus.
- [x] Font family picker is a floating dropdown (keyboard, scroll); private
      "." system fonts hidden. `Select` fallback rows full width.
- [x] Text: no subpixel binning, light hinting for the UI font.
- [x] `ui::tree_row` (depth indent, full-width hover) and `ui::rows` (no gaps);
      docker uses both; row text snapped to pixels.
- [x] Plugin `context_menu` sites are native menus; left: sidebar strip,
      tab bar, plugin host fallback.
- [ ] Small/Large UI scale gives fractional pixels-per-point (1.84/2.24):
      text and rows land off-pixel. Consider snapping.
- [ ] Look at docker panel, font picker and light-theme text weight in the
      running app.

## Round 8

- [x] Colour emoji in names; browser home page.
- [x] Sidebar plugins: drag to reorder, hide from the strip.
- [x] Agent tracking falls back when the inbox points at a closed tab.
- [x] Sidebar drag: no dock marker where the sidebar already sits.
- [x] Pane resize works across the sidebar hole.
- [x] Workspace row: pills `Size::CONTROL` tall, "+" at the right end.
- [x] Key hints: holding Cmd shows shortcuts on the focused tab bar, split
      buttons, workspace pills and "+".
- [x] File tree and remote files: no empty space below the list.
- [x] `boo_plugin::ui::Dialog`: shared modal (edit workspace, save recipe);
      rules in the STYLEGUIDE.
- [x] Traffic lights re-checked after focus and size changes.
- [x] Code editor core in Rust (ropey, tree-sitter).
- [x] Audit A: shared panel widgets (`ui::card`, `notice`, `error_card`,
      `loading`, `two_line_row`, `row_with_trailing`, `fill_remaining`).
- [x] Audit B–D: notes fills its height; tasks, snippets, bookmarks, debug,
      system-info, hosts, kube, docker, 1Password, git on shared widgets.
- [x] Audit E: settings search with "Go to page", per-field reset, path and
      regex checks, sliders, restart badges, foldable plugin groups.
- [x] Audit F: one `keymap` with overrides (`shortcutOverrides`), exact
      modifiers, `digitKeysSelect`, `bookmarkDigitShortcuts`, new bindings.
- [x] Audit G: shortcut recorder, conflicts, reset; hotkey recorder;
      cheatsheet (Cmd+Shift+H); `boo shortcuts [--json]`.
- [x] Audit H: snapshot fixture carries the app commands.
- [x] Audit leftovers: git branch rows on `tree_row`; secondary text on
      `text_secondary`, `muted` for non-text (STYLEGUIDE); docker error bar
      and disconnected notice; review Send at the right edge;
      `list_shortcuts` in `boo-headless`; plugin commands rebindable;
      close/scroll actions in detached windows; key-hint/popup lock deadlock.
- [x] `tree_row_with` (hover actions, mono prefix, badge, focus ring);
      git file/stash/commit rows on it; git empty states on `notice`.
- [x] Plugin commands in `list_shortcuts`, the cheatsheet and
      `keymap::conflicts` (merged in `keymap::sync`).
- [x] Review Send: measured width, same-frame enabled state.
- [x] `cargo gui -- --socket ~/.boo/boo-dev.sock` (`.cargo/config.toml`).
- [x] Agents plugin sidebar tab: crew, start agent, worktrees, config;
      running-agent title and status item. It is the one agents panel
      (robot icon); the built-in `agents.list` is retired and saved
      layouts move to `agents` (`AppSettings::retire_sidebar_panel`).
- [x] Sidebar docked between columns: left edge drags the split divider
      1:1 (`Hole::drag_x`); the right edge follows the pointer 1:1 and the
      left column stays put: `dock::EdgeDrag` re-ratios the split tree
      (`anchor_left`) each frame, applied before the layout, and caps the
      width where a pane right of it hits the minimum.
- [x] `--socket` is made absolute (gui, headless): a relative `BOO_SOCK`
      broke agent hooks run outside the launch folder, so the Agents list
      stayed empty.
- [x] Agents panel: header with counts, groups by state, empty-state notice.
- [x] Cmd-hold key hints: modifier key events no longer block the hold.
- [x] Workspace drags show a ghost (pill, stack front card, overflow rows);
      pills fly into and out of the overflow stack (0.32 s, ease in-out,
      fade only on landing/take-off), neighbours glide on a reshuffle,
      the stack fades in/out and pulses as a card lands. Pills are
      capsules: name only, with a colour dot or pin when set; in flight
      they rise in an arc, grow 6 % and cast a shadow.
- [x] Sidebar grip: the whole sidebar follows the pointer freely (2D,
      past the window edges), the layout docks its slot at the nearest
      target live (panes reflow, the open slot is outlined, no card left
      behind), then it glides into its slot (also on Escape). The grip bar
      slides in from the top edge and takes no header room.
- [x] Panel header: title and context are one baseline-aligned line; the
      context truncates first.
- [ ] Verify the moving sidebar live: panes reflow as the nearest dock
      changes, terminals resize once after the landing, and the drag keeps
      tracking with the pointer outside the window.
- [ ] Claude Code hook installer (Swift `BooPaths.installClaudeHook`):
      the Rust build ships no `boo-claude-hook` and writes no
      `~/.claude/settings.json` entry; works today only via the Swift app.
- [ ] Agents tab: skills/sessions rows, changed-files count in the status
      item, agent start time from the host (runtime counts from the last
      state change).
- [ ] Click through: sidebar drag, pane resize, key hints, traffic lights
      on focus change, dialog look, editor, settings, shortcut recorder,
      cheatsheet, plugin panels.
