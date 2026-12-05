#!/bin/bash
# Packs the release binaries of one target into rust/dist:
#   boo-<version>-<target>.tar.gz (.zip for Windows targets).
# Usage: scripts/package.sh [target]  (default: the host). Build first with
# `make rust-release RUST_TARGET=<target>`. BOO_VERSION overrides the version.
# Also writes <archive>.sha256 in the sha256sum format.
# Runs on bash 3.2.
set -eu

cd "$(dirname "$0")/.."

target="${1:-}"
host="$(rustc -vV | sed -n 's/^host: //p')"
if [ -z "$target" ]; then
  target="$host"
fi

# A build without --target lands in target/release.
dir="target/$target/release"
if [ ! -d "$dir" ] && [ "$target" = "$host" ]; then
  dir="target/release"
fi
if [ ! -d "$dir" ]; then
  echo "package: no release build for $target (run: make rust-release RUST_TARGET=$target)" >&2
  exit 1
fi

version="${BOO_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
case "$target" in
  *windows*) exe=".exe" ;;
  *) exe="" ;;
esac

name="boo-$version-$target"
stage="dist/$name"
rm -rf "$stage"
mkdir -p "$stage"

found=0
for bin in boo boo-mcp boo-headless boo-gui; do
  if [ -f "$dir/$bin$exe" ]; then
    cp "$dir/$bin$exe" "$stage/"
    found=$((found + 1))
  fi
done
if [ "$found" -eq 0 ]; then
  echo "package: no binaries in $dir" >&2
  exit 1
fi
cp ../LICENSE "$stage/" 2>/dev/null || true
cat > "$stage/README.txt" <<EOF
Boo $version for $target

boo-gui       the Boo window (terminal panes, tabs, workspaces)
boo-headless  Boo without a window: serves the socket for scripts and agents
boo           the CLI (boo help)
boo-mcp       MCP server for coding agents (boo-mcp --help)

Not every build has every program: static musl builds have no boo-gui.
EOF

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
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$archive" > "$archive.sha256"
else
  shasum -a 256 "$archive" > "$archive.sha256"
fi
echo "rust/dist/$archive"
