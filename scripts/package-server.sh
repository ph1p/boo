#!/bin/bash
# Copies one boo-server binary into dist as a release asset of its own:
#   dist/boo-server-<version>-<target> plus a .sha256 beside it.
# Boo downloads it when it installs Boo Server on an SSH host (remote
# sessions), so the host needs no Boo package. Linux assets are static musl
# builds that run on any distribution.
# Usage: scripts/package-server.sh <binary> <target>
# BOO_VERSION overrides the version. Runs on bash 3.2.
set -eu

. "$(dirname "$0")/lib.sh"

cd "$(dirname "$0")/.."

if [ "$#" -ne 2 ]; then
  echo "usage: scripts/package-server.sh <binary> <target>" >&2
  exit 2
fi
binary="$1"
target="$2"
if [ ! -f "$binary" ]; then
  echo "package-server: no binary at $binary" >&2
  exit 1
fi

name="boo-server-$(crate_version)-$target"
mkdir -p dist
cp "$binary" "dist/$name"
chmod 755 "dist/$name"
cd dist
# The sums format the updater reads: "<hash>  <name>".
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$name" > "$name.sha256"
else
  shasum -a 256 "$name" > "$name.sha256"
fi
echo "dist/$name"
