# Boo in Rust

The Rust port of Boo runs on macOS, Linux and Windows, on x86_64 and arm64.
The Swift app in `../Boo` stays the macOS reference. This folder is a cargo
workspace that builds the same app from portable crates.

## Start the app

You need Rust 1.85 or newer. Install it with [rustup](https://rustup.rs).

```sh
cd rust
cargo run --release -p boo-gui
```

The first build takes a few minutes. Later builds take seconds.

**If the Swift Boo is running too**, both apps use `~/.boo/boo.sock` by
default. Give the Rust app its own socket so the two do not collide:

```sh
cargo run --release -p boo-gui -- --socket ~/.boo/boo-rust.sock
```

The app reads your session (`~/.boo/session.json`) and settings, but does not
save the session unless you pass `--save`. This keeps it from overwriting the
Swift app's session while you try it.

### Options

```
boo-gui [--socket <path>] [--session <file>] [--save] [--shell <program>]
```

| Option              | Effect                                                  |
| ------------------- | ------------------------------------------------------- |
| `--socket <path>`   | Control socket to serve (default `~/.boo/boo.sock`)     |
| `--session <file>`  | Session file to load (default `~/.boo/session.json`)    |
| `--save`            | Save the session on quit                                |
| `--shell <program>` | Shell for new terminals (default: your login shell)     |

### Linux

Install the libraries the window needs:

```sh
# Debian / Ubuntu
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev \
  libxrandr-dev libxi-dev libgl1-mesa-dev
# Fedora
sudo dnf install libxkbcommon-devel wayland-devel libX11-devel libXcursor-devel \
  libXrandr-devel libXi-devel mesa-libGL-devel
```

### Run the binary directly

```sh
cargo build --release -p boo-gui
./target/release/boo-gui
```

Copy `target/release/boo-gui`, `boo` and `boo-mcp` anywhere on your `PATH`.

## The other binaries

| Binary          | Crate      | What it is                                          |
| --------------- | ---------- | --------------------------------------------------- |
| `boo-gui`       | `boo-gui`  | The app window                                      |
| `boo`           | `boo-cli`  | The `boo` command line (`boo run`, `boo agents`...) |
| `boo-mcp`       | `boo-mcp`  | The MCP server agents use to drive Boo              |
| `boo-headless`  | `boo-app`  | The app without a window, serving the socket        |

`boo` and `boo-mcp` talk to whichever app serves the socket. Point them at the
Rust app's socket with `BOO_SOCK`:

```sh
BOO_SOCK=~/.boo/boo-rust.sock ./target/release/boo agents
```

## Pick the plugins

Every feature beyond the terminal is a plugin crate in `crates/plugins/`.
All are on by default. Build a slim app with only the ones you want:

```sh
cargo run --release -p boo-gui --no-default-features --features git,file-tree,viewer-editor
```

The feature names are in `crates/boo-gui/Cargo.toml`. How to write a plugin is
in [`crates/plugins/README.md`](crates/plugins/README.md).

## Updates

**Boo → Check for Updates...** looks for a newer release. If it finds one,
the app asks before it installs. It then swaps `boo-gui`, `boo`, `boo-mcp`
and `boo-headless` in place and offers a relaunch. The `update` feature (on
by default) adds the menu item, and the `crates/boo-update` crate does the
work. That crate works on macOS, Linux and Windows.

- **Feed:** the GitHub Releases API (`api.github.com/repos/ph1p/boo/releases`).
  A release qualifies when it carries an archive named the way
  `scripts/package.sh` names it: `boo-<version>-<target>.tar.gz`, or `.zip`
  on Windows.
- **Checksum:** the archive must match a SHA-256. That comes from a
  `<archive>.sha256` or `SHA256SUMS` file in the release, or else the digest
  GitHub reports for the archive. If no checksum exists, the app refuses to
  install, unless **Install updates without a published checksum** is on.
- **Settings:** in Settings → Updates.
  - automatic checks (default: on)
  - check interval (default: 24 h)
  - pre-releases
  - feed URL
- **Release builds only:** only builds compiled with `BOO_VERSION=<version>`
  check on their own. Plain cargo builds report the crate version and never
  install over `target/`.

Each release attaches the Rust archives and their `.sha256` files. The
`rust-release` job in `.github/workflows/ci.yml` builds them on every runner,
stamped with `BOO_VERSION`, after semantic-release tags a version. Releases
from before this job carry no Rust archives, so a check skips them.

## Develop

From the repository root:

```sh
make rust        # debug build
make rust-test   # tests
make rust-lint   # rustfmt check + clippy -D warnings
RUST_TARGET=aarch64-unknown-linux-musl make rust-dist   # static CLI archive in rust/dist
```

Static musl builds leave out `boo-gui`, because the window loads X11, Wayland
and GL at run time.
