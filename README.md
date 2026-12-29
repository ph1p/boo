<p align="center"><img width="251" height="251" alt="Boo Logo" src="./documentation/public/logo.png" /></p>

# Boo

A terminal for coding agents, on macOS, Linux and Windows. Workspaces, split panes, agent tracking, change review and a plugin sidebar, written in Rust.

**Docs:** https://ph1p.github.io/boo/

## Screenshots

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./documentation/public/app-dark.png" />
    <img width="100%" alt="Boo with split panes and the file explorer" src="./documentation/public/app-light.png" />
  </picture>
  <img width="100%" alt="Boo with a git diff and the Git sidebar" src="./documentation/public/git.png" />
</p>

## Install

Download the file for your system from [GitHub Releases](https://github.com/ph1p/boo/releases):

| System                | File                                                                         |
| --------------------- | ---------------------------------------------------------------------------- |
| macOS (Apple Silicon) | `boo-<version>-aarch64-apple-darwin.tar.gz`                                  |
| Linux (x86_64)        | `boo-<version>-x86_64-unknown-linux-gnu.tar.gz`, `.deb`, `.rpm`, `.AppImage`  |
| Linux (arm64)         | `boo-<version>-aarch64-unknown-linux-gnu.tar.gz`, `.deb`, `.rpm`, `.AppImage` |
| Windows (x86_64)      | `boo-<version>-x86_64-pc-windows-msvc-setup.exe` (installer), `.zip`        |

On Linux, unpack the archive, put the folder on your `PATH` and run `boo-gui`. The archive also holds `boo` (the command line tool), `boo-mcp` (the MCP server), `boo-server` (keeps terminals alive when Boo quits) and `boo-headless`.

On Windows, run the installer: it installs Boo for your user, adds it to the Start menu and puts `boo` on your `PATH`. Windows has two programs, `boo-gui.exe` and `boo.exe`; `boo mcp` is the MCP server there. The `.zip` holds the same two.

On macOS, the archive holds a signed `Boo.app` with the same programs. Move it to `/Applications` and open it.

> **macOS blocks Boo.app?** A release is notarized only when it was built with Apple credentials. Remove the quarantine flag:
>
> ```bash
> xattr -dr com.apple.quarantine /Applications/Boo.app
> ```

Boo checks GitHub Releases for updates (**Boo → Check for Updates...**, on Windows **Help → Check for Updates...**) and verifies each download against its SHA-256. See [Installation](https://ph1p.github.io/boo/installation) for the Linux packages, data folders and uninstalling.

## Features

- **Agents**: one inbox for Claude Code, Codex, OpenCode, Copilot, pi and Hermes, approve or deny from the sidebar, change review with comments sent back to the agent, timeline and cost, crash recovery, the `boo` CLI and an MCP server ([docs](https://ph1p.github.io/boo/agents))
- **Workspaces, panes and tabs**: folders as workspaces, splits in any direction, floating and detached panes, multiple windows, session and scrollback restore ([docs](https://ph1p.github.io/boo/windows-and-splits))
- **Tabs beyond the terminal**: browser, code editor, image, PDF, markdown, video and recording viewers ([docs](https://ph1p.github.io/boo/multi-content-tabs))
- **File explorer**: live file tree with git status, for local folders and for SSH, Mosh, container and VM shells; drop or paste files into either ([docs](https://ph1p.github.io/boo/remote-sessions))
- **Sidebar plugins**: Git, Docker, Kubernetes, SSH hosts, notes, snippets, bookmarks, tasks, system info. Each one is a Cargo feature ([docs](https://ph1p.github.io/boo/plugins))
- **Terminal tools**: command palette, go to anything, quick terminal, quick select, copy mode, command blocks, broadcast input, session recording ([docs](https://ph1p.github.io/boo/features))
- **Themes**: curated themes plus the Ghostty theme gallery, a theme editor, iTerm2 and Ghostty theme import ([docs](https://ph1p.github.io/boo/theming))
- **Profiles and rules**: per-tab theme, font, shell and environment by host, folder or process ([docs](https://ph1p.github.io/boo/rules-and-profiles))
- **History and sync**: search every command run in Boo, sync settings across machines ([docs](https://ph1p.github.io/boo/history-and-sync))
- **Remote control**: optional web UI to drive Boo from another device on your LAN ([docs](https://ph1p.github.io/boo/remote-control))
- **Scripting**: a local socket for status, layout, agents and plugin commands ([docs](https://ph1p.github.io/boo/ipc-socket))

All shortcuts are listed in the [docs](https://ph1p.github.io/boo/keyboard-shortcuts) and can be rebound in **Settings → Shortcuts**.

## Build from Source

You need Rust 1.85 or newer ([rustup](https://rustup.rs)). On Linux, install the window libraries first:

```bash
# Debian / Ubuntu
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
  libxrandr-dev libxi-dev libgl1-mesa-dev
# Fedora
sudo dnf install libxkbcommon-devel wayland-devel libX11-devel libXcursor-devel \
  libXrandr-devel libXi-devel mesa-libGL-devel
```

```bash
git clone --recursive https://github.com/ph1p/boo.git
cd boo
make run      # Build and start boo-gui on a dev socket
```

`make run` uses `~/.boo/boo-dev.sock`, so it does not collide with an installed Boo. It reads your session but does not save it.

| Target                | Description                                                         |
| --------------------- | ------------------------------------------------------------------- |
| `make build`          | Debug build of every program                                        |
| `make run`            | Build and start `boo-gui` on `~/.boo/boo-dev.sock`                  |
| `make test`           | Run the tests                                                       |
| `make lint`           | `cargo fmt --check` and `clippy -D warnings`, as CI runs them        |
| `make format`         | Format the code                                                     |
| `make release`        | Optimized build (`RUST_TARGET` picks a target)                      |
| `make dist`           | Release build packed into `dist/` with a `.sha256`             |
| `make linux-packages` | `.deb`, `.rpm` and AppImage (needs `dpkg-deb`, `rpmbuild`, `appimagetool`) |
| `make ghostty-wasm`   | Build `ghostty-vt.wasm` for the Remote Control UI (needs Zig 0.17)  |

The terminal core is Ghostty's libghostty-vt. Building it, and `make ghostty-wasm`, needs [Zig](https://ziglang.org) 0.17 and the `Vendor/ghostty` submodule. `--features boo-term/alacritty` builds with the Rust `alacritty_terminal` core instead, without Zig.

See [Installation](https://ph1p.github.io/boo/installation#build-from-source), [Architecture](https://ph1p.github.io/boo/architecture), [Contributing](https://ph1p.github.io/boo/contributing) and [AGENTS.md](AGENTS.md) for more.

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
