# Boo

A terminal for coding agents on macOS, Linux and Windows, written in Rust. The
code is a cargo workspace at the repository root. The window is drawn with egui on wgpu.

- Rust 1.85 or newer
- `Vendor/ghostty` (git submodule): the Ghostty terminal core (the default), the
  Remote Control wasm and the Ghostty theme gallery
- `documentation/`: the docs site and landing page (Vocs, pnpm)

## Build

From the repository root:

```bash
make build           # cargo build (debug), every program
make run             # boo-gui on ~/.boo/boo-dev.sock
make test            # cargo test
make lint            # cargo fmt --all --check + cargo clippy --all-targets -D warnings
make format          # cargo fmt --all
make release         # optimized build; RUST_TARGET=<triple> picks a target
make dist            # release build packed into dist (scripts/package.sh)
make linux-packages  # .deb, .rpm and AppImage of a glibc build
make ghostty-wasm    # ghostty-vt.wasm for the Remote Control UI (Zig 0.17)
```

Plain cargo works too. Build or test one crate with `-p`:
`cargo test -p boo-core split_tree`.

Linux targets link with `zig cc` through `scripts/zig-cc`. Static musl
builds (`RUST_TARGET=x86_64-unknown-linux-musl make dist`) leave out `boo-gui`:
winit and glutin load X11, Wayland and GL with `dlopen`, which a static binary
cannot do.

`make run` reads `~/.boo/session.json` and the settings but saves the session
only with `--save`: a `boo-gui` inside a cargo `target` folder does not save by
default, an installed one does. Only its socket differs from an installed Boo.

## Programs

| Binary         | Crate      | What it does                                                    |
| -------------- | ---------- | --------------------------------------------------------------- |
| `boo-gui`      | `boo-gui`  | The window. `--socket`, `--session`, `--[no-]save`, `--shell`   |
| `boo`          | `boo-cli`  | The command line tool: agents, panes, tabs, recipes             |
| `boo-mcp`      | `boo-mcp`  | MCP server over stdio, forwards tool calls to the socket        |
| `boo-headless` | `boo-app`  | The app core without a window; serves the socket                 |
| `boo-server`     | `boo-server` | Keeps terminals running while the app quits, updates or crashes |

## Crates

- `boo-ipc`: the control socket. Unix sockets, named pipes on Windows
  (`\\.\pipe\boo-<stem>-<hash of the socket path>`, current user only).
  Newline-delimited JSON. `command` decodes the commands, `server` is the
  server core (subscriptions, events, same-user check) behind a `Handler` trait.
- `boo-core`: the platform-independent model. `session` reads and writes
  `~/.boo/session.json` losslessly; `workspace`, `split_tree`, `pane` (tabs,
  groups, crews), `settings` (`AppSettings` over a `SettingsStore`), `profile`,
  `rules`, `agents` (inbox, crew handles and messages, cost ledger), `content`,
  `recipe`, `remote`, `tmux`, `sync`.
- `boo-app`: the app core. `AppState` (windows, session, settings),
  `AppHandler` (socket and control commands) and the `Frontend` trait for what
  needs a UI. `agents.rs` runs the `agent_*` commands; `tasks.rs` runs
  `new_agent_task`, recipes, `get_view`, `agent_timeline` and
  `wait_for_events`. A new agent always opens beside its caller: branches,
  worktrees and merging stay with the user. `themes/` holds the theme catalog.
- `boo-term`: PTY (portable-pty, ConPTY on Windows), terminal emulation
  (libghostty-vt by default, built with zig; alacritty_terminal with
  `--features boo-term/alacritty`)
  and `Session`, which ties them together.
- `boo-server`: the PTY server process and its client. On SSH hosts it
  runs remote Boo terminals; `boo-app/src/remote_hosts.rs` keeps the ssh
  tunnels, and `remote_hosts/install.rs` installs it on a host that lacks it
  (after the GUI asks) and `boo-server --uninstall` removes it.
- `boo-gui`: the window. `app.rs` owns the state and runs the frame loop.
  Everything around the terminals is a part in `src/chrome/` behind a small
  contract; see `crates/boo-gui/README.md`. `core.rs` (`GuiCore`) owns
  the boo-app core and serves the socket. `plugin_host/` hosts the plugins.
- `boo-plugin`: the plugin API. Sidebar panels, status items, commands,
  settings, content viewers, windows, and the shared UI kit (`ui`, `style`).
- `boo-update`: self-update from GitHub Releases: feed, asset choice, download,
  SHA-256 check, install in place.
- `plugins/*`: every feature beyond the terminal. Each crate is a cargo
  feature of `boo-gui` (`all-plugins` is on by default). A slim build:
  `cargo run -p boo-gui --no-default-features --features git,viewer-editor`.

## Plugins

Read `crates/plugins/README.md` before you touch a plugin. The short form:

- A plugin depends on `boo-plugin`, never on `boo-gui`.
- Keep model (pure, unit-tested), fetch (processes, files) and view (egui)
  apart.
- Never block the UI thread. Run git, docker, ssh and file walks through
  `Poller` or `Task`.
- Reach the app only through `cx.host`.
- Keep plugin ids and setting keys stable. Prefix command ids with the plugin
  id (`git.commit`).
- Take fonts, spacing, radii and icons from `boo_plugin::style`. No literal
  font sizes (a test checks), no emoji as icons.
- Start a new plugin by copying `plugins/debug/`.

## IPC

- The socket is `~/.boo/boo.sock` (`~/.boo/boo-dev.sock` for `make run`).
  `boo-gui` refuses a socket a live Boo already serves.
- Terminals get `BOO_TAB_ID`, `BOO_PANE_ID`, `BOO_TOKEN` and `BOO_SOCK`. The
  CLI and MCP default pane arguments to the caller's pane.
- A new socket command needs a case in `boo_ipc::command` and a handler in
  `boo-app`, or the socket answers "unknown command".
- A change to a CLI command or an MCP tool (schema, instructions, output)
  belongs in `boo-cli` or `boo-mcp`, and in the docs pages `agents.mdx` and
  `ipc-socket.mdx`.

## Guidelines

- Zero warnings: CI runs clippy with `-D warnings`.
- Code must build on macOS, Linux and Windows. Gate OS-specific calls with
  `cfg` and degrade to a message rather than fail.
- Shortcuts use `Primary` (Cmd on macOS, Ctrl elsewhere) and must work on a
  German QWERTZ layout. Keyboard input comes from text events, so AltGr works.
- Colors come from `Tokens` (`boo-gui/src/chrome/tokens.rs`) and the theme,
  never inline `Color32` literals in chrome.
- A test that depends on a setting pins it and restores it, because local
  runs read your real settings.
- New dependencies must be small, pure Rust where possible, with default
  features off.

## Release

On a push to `main`, CI (`.github/workflows/ci.yml`) runs:

1. `rust`: fmt, clippy and tests on Linux (x86_64, arm64), macOS and Windows.
2. `rust-ghostty`: the `ghostty` feature of `boo-term`.
3. `release`: semantic-release tags the version and writes the notes.
4. `publish`: each OS builds with `BOO_VERSION`, packs the archive with
   `scripts/package.sh` (plus `.deb`, `.rpm` and AppImage on Linux) and
   uploads it to the GitHub release. On Linux and macOS it also uploads a
   loose `boo-server` (`scripts/package-server.sh`; static musl on Linux),
   which Boo copies to SSH hosts that lack one.

CI skips every job when the newest pushed commit starts with `chore` or `docs`.

## Commit Conventions

[Conventional Commits](https://www.conventionalcommits.org/): semantic-release uses them for version bumps.

| Prefix      | Version bump | Use                     |
| ----------- | ------------ | ----------------------- |
| `feat:`     | Minor        | New feature             |
| `fix:`      | Patch        | Bug fix                 |
| `perf:`     | Patch        | Performance improvement |
| `style:`    | Patch        | Visual polish           |
| `chore:`    | None         | Cleanup, deps, config   |
| `docs:`     | None         | Documentation only      |
| `ci:`       | None         | CI changes              |
| `refactor:` | None         | Code restructuring      |
| `test:`     | None         | Test changes            |

Breaking changes: `feat!:` or `BREAKING CHANGE:` in the body give a major bump.
