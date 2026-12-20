#!/bin/bash
# Builds the Windows installer from the release binaries of one target:
#   dist/boo-<version>-<target>-setup.exe  (plus its .sha256)
# Usage: scripts/package-windows.sh [target]  (default: the host)
# Needs Inno Setup 6: ISCC on PATH, ISCC set to its path, or the default
# install folder. Runs in Git Bash on Windows. BOO_VERSION overrides the
# version. The installer script is packaging/windows/boo.iss.
# Runs on bash 3.2.
set -euo pipefail

. "$(dirname "$0")/lib.sh"

cd "$(dirname "$0")/.."

target="${1:-}"
host="$(host_triple)"
if [ -z "$target" ]; then
  target="$host"
fi

case "$target" in
  x86_64-*-windows-*) arch=x64compatible ;;
  aarch64-*-windows-*) arch=arm64 ;;
  *)
    echo "package-windows: $target is not a Windows target" >&2
    exit 1
    ;;
esac

dir="$(release_dir "$target" "$host")"
for bin in $WINDOWS_BINS; do
  if [ ! -f "$dir/$bin.exe" ]; then
    echo "package-windows: no $dir/$bin.exe (run: cargo build --release --target $target)" >&2
    exit 1
  fi
done

iscc="${ISCC:-}"
if [ -z "$iscc" ]; then
  if command -v iscc >/dev/null 2>&1; then
    iscc=iscc
  else
    iscc="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
  fi
fi
if ! command -v "$iscc" >/dev/null 2>&1 && [ ! -x "$iscc" ]; then
  echo "package-windows: Inno Setup not found (install it, or set ISCC)" >&2
  exit 1
fi

# winpath <path>: the path as ISCC reads it (C:\...).
winpath() {
  if command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$1"
  else
    echo "$1"
  fi
}

version="$(crate_version)"
# VersionInfoVersion takes numbers only: drop a pre-release (1.2.0-beta.1).
file_version="${version%%-*}"
name="boo-$version-$target-setup"
mkdir -p dist

# Git Bash rewrites arguments that start with / into Windows paths, which
# turns /Q and /D... into extra script names. Pass them through untouched.
MSYS2_ARG_CONV_EXCL='*' MSYS_NO_PATHCONV=1 "$iscc" /Q \
  "/DBooVersion=$version" \
  "/DFileVersion=$file_version" \
  "/DBinDir=$(winpath "$(pwd)/$dir")" \
  "/DArch=$arch" \
  "/DOutputDir=$(winpath "$(pwd)/dist")" \
  "/DOutputName=$name" \
  "$(winpath "$(pwd)/packaging/windows/boo.iss")"

write_sha256 "dist/$name.exe"
echo "dist/$name.exe"
