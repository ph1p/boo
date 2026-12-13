#!/bin/bash
# Packs Ghostty's theme collection into one file for Boo's theme gallery
# (boo-app themes::catalog). Hundreds of small files each take a full disk
# block; one file takes about an eighth of the space.
#
# Format: each theme starts with a line of \036 (ASCII record separator) and
# its name, followed by the theme file's lines.
#
# Usage: scripts/ghostty-themes.sh <output file>
# Themes come from GHOSTTY_THEMES (a folder), else a local Ghostty build
# (Vendor/ghostty/zig-out/share/ghostty/themes), else the iterm2_themes
# package pinned in Vendor/ghostty/build.zig.zon: downloaded, and checked
# against the pinned hash with `zig fetch`.
# Runs on bash 3.2.
set -eu

out="${1:?usage: ghostty-themes.sh <output file>}"
cd "$(dirname "$0")/.."

zon=Vendor/ghostty/build.zig.zon
src="${GHOSTTY_THEMES:-}"
tmp=""
cleanup() { if [ -n "$tmp" ]; then rm -rf "$tmp"; fi; }
trap cleanup EXIT

if [ -z "$src" ] && [ -d Vendor/ghostty/zig-out/share/ghostty/themes ]; then
  src=Vendor/ghostty/zig-out/share/ghostty/themes
fi
if [ -z "$src" ]; then
  if [ ! -f "$zon" ]; then
    echo "ghostty-themes: no $zon (run: git submodule update --init --depth 1 Vendor/ghostty)" >&2
    exit 1
  fi
  if ! command -v zig >/dev/null 2>&1; then
    echo "ghostty-themes: zig is needed to check the themes package" >&2
    exit 1
  fi
  url="$(sed -n '/\.iterm2_themes = /,/}/s/.*\.url = "\(.*\)".*/\1/p' "$zon")"
  want="$(sed -n '/\.iterm2_themes = /,/}/s/.*\.hash = "\(.*\)".*/\1/p' "$zon")"
  if [ -z "$url" ] || [ -z "$want" ]; then
    echo "ghostty-themes: no iterm2_themes url and hash in $zon" >&2
    exit 1
  fi
  tmp="$(mktemp -d)"
  curl -fsSL -o "$tmp/themes.tgz" "$url"
  got="$(zig fetch "$tmp/themes.tgz" 2>/dev/null)"
  if [ "$got" != "$want" ]; then
    echo "ghostty-themes: $url has hash $got, $zon pins $want" >&2
    exit 1
  fi
  mkdir "$tmp/x"
  tar -xzf "$tmp/themes.tgz" -C "$tmp/x"
  src="$tmp/x/ghostty"
fi

mkdir -p "$(dirname "$out")"
part="$out.tmp"
: >"$part"
count=0
for file in "$src"/*; do
  [ -f "$file" ] || continue
  case "$file" in *.md) continue ;; esac
  printf '\036%s\n' "${file##*/}" >>"$part"
  cat "$file" >>"$part"
  printf '\n' >>"$part"
  count=$((count + 1))
done
if [ "$count" -eq 0 ]; then
  rm -f "$part"
  echo "ghostty-themes: no themes in $src" >&2
  exit 1
fi
mv "$part" "$out"
echo "ghostty-themes: $count themes in $out"
