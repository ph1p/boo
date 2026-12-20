#!/bin/bash
# Packs the release binaries of one target into dist:
#   boo-<version>-<target>.tar.gz (.zip for Windows targets). On macOS the
#   archive holds a signed Boo.app (scripts/package-macos.sh) in place of
#   loose binaries; the updater swaps that bundle as a whole. Windows gets
#   only boo-gui.exe and boo.exe (scripts/package-windows.sh builds the
#   installer).
# Usage: scripts/package.sh [target]  (default: the host). Build first with
# `make rust-release RUST_TARGET=<target>`. BOO_VERSION overrides the version.
# Also writes <archive>.sha256 in the sha256sum format.
# Runs on bash 3.2.
set -eu

. "$(dirname "$0")/lib.sh"

cd "$(dirname "$0")/.."

target="${1:-}"
host="$(host_triple)"
if [ -z "$target" ]; then
  target="$host"
fi

dir="$(release_dir "$target" "$host")"
if [ ! -d "$dir" ]; then
  echo "package: no release build for $target (run: make rust-release RUST_TARGET=$target)" >&2
  exit 1
fi

version="$(crate_version)"
case "$target" in
  *windows*) exe=".exe" ;;
  *) exe="" ;;
esac

name="boo-$version-$target"
stage="dist/$name"
rm -rf "$stage"
mkdir -p "$stage"

found=0
case "$target" in
  *apple-darwin*)
    scripts/package-macos.sh "$dir" "$stage/Boo.app" >/dev/null
    BINS=""
    found=1
    ;;
  *windows*)
    # Two exes on Windows: boo-gui.exe also runs `--headless`, boo.exe also
    # `boo mcp`. boo-server only runs on Unix.
    BINS="$WINDOWS_BINS"
    ;;
esac
for bin in $BINS; do
  if [ -f "$dir/$bin$exe" ]; then
    cp "$dir/$bin$exe" "$stage/"
    found=$((found + 1))
  fi
done
if [ "$found" -eq 0 ]; then
  echo "package: no binaries in $dir" >&2
  exit 1
fi
cp LICENSE "$stage/" 2>/dev/null || true
case "$target" in
  *windows*)
    cat > "$stage/README.txt" <<EOF
Boo $version for $target

boo-gui.exe   the Boo window (terminal panes, tabs, workspaces)
              boo-gui.exe --headless: Boo without a window, serving the
              socket for scripts and agents
boo.exe       the CLI (boo help); boo mcp is the MCP server for coding agents

The installer (boo-$version-$target-setup.exe) puts both in
%LOCALAPPDATA%\\Programs\\Boo, adds a Start menu entry and puts boo on PATH.
EOF
    ;;
  *)
    cat > "$stage/README.txt" <<EOF
Boo $version for $target

boo-gui       the Boo window (terminal panes, tabs, workspaces)
boo-headless  Boo without a window: serves the socket for scripts and agents
boo           the CLI (boo help)
boo-mcp       MCP server for coding agents (boo-mcp --help)
boo-server    background server that keeps terminals running after the window closes (started by boo-gui; keep it next to it)

Not every build has every program: static musl builds have no boo-gui.
EOF
    ;;
esac
case "$target" in
  *apple-darwin*)
    cat >> "$stage/README.txt" <<EOF

On macOS the programs live in Boo.app/Contents/MacOS. Move Boo.app to
/Applications and open it; Boo puts the boo CLI on the PATH of its shells.
EOF
    ;;
esac

cd dist
case "$target" in
  *windows*)
    rm -f "$name.zip"
    if command -v 7z >/dev/null 2>&1; then
      7z a -tzip "$name.zip" "$name" >/dev/null
    else
      zip -qr "$name.zip" "$name"
    fi
    archive="$name.zip"
    ;;
  *)
    tar -czf "$name.tar.gz" "$name"
    archive="$name.tar.gz"
    ;;
esac
rm -rf "$name"
# A sums file beside the archive, so the updater can check what it downloads.
write_sha256 "$archive"
echo "dist/$archive"
