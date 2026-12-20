#!/bin/bash
# Shared by the package scripts; source it, do not run it.
# The functions use relative paths: call them from the repository root.
# Runs on bash 3.2.

# Every program a package ships.
BINS="boo boo-gui boo-mcp boo-headless boo-server"
# What Windows ships: boo-gui.exe runs `--headless`, boo.exe runs `boo mcp`,
# and boo-server runs only on Unix.
WINDOWS_BINS="boo boo-gui"

# host_triple: the host target of the Rust toolchain.
host_triple() {
  rustc -vV | sed -n 's/^host: //p'
}

# release_dir <target> <host>: where the release build of <target> lives. A
# build without --target lands in target/release.
release_dir() {
  local dir="target/$1/release"
  if [ ! -d "$dir" ] && [ "$1" = "$2" ]; then
    dir="target/release"
  fi
  echo "$dir"
}

# crate_version: BOO_VERSION, else the version in Cargo.toml.
crate_version() {
  echo "${BOO_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
}

# write_sha256 <file>: writes <file>.sha256 beside it, in the sums format the
# updater reads ("<hash>  <name>", the name without its folder).
write_sha256() {
  (
    cd "$(dirname "$1")" || exit 1
    local name
    name="$(basename "$1")"
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$name" > "$name.sha256"
    else
      shasum -a 256 "$name" > "$name.sha256"
    fi
  )
}
