#!/bin/bash
# Builds Boo.app from the release binaries of one macOS target, signs it and,
# with Apple credentials, notarizes it.
#
# Usage: scripts/package-macos.sh <release dir> <output .app>
#   e.g. scripts/package-macos.sh target/release dist/Boo.app
#
# Environment:
#   BOO_VERSION       version for Info.plist (default: Cargo.toml)
#   SIGNING_IDENTITY  codesign identity; unset signs ad hoc. A fixed identity
#                     keeps macOS privacy grants across updates: ad-hoc
#                     signatures change with every build.
#   APPLE_ID, APPLE_TEAM_ID, APPLE_PASSWORD
#                     notarize and staple (needs a Developer ID identity)
#   GHOSTTY_THEMES    themes folder for the gallery (see ghostty-themes.sh)
#   BOO_NO_THEMES=1   leave the theme gallery out
# Runs on bash 3.2.
set -eu

. "$(dirname "$0")/lib.sh"

dir="${1:?usage: package-macos.sh <release dir> <output .app>}"
app="${2:?usage: package-macos.sh <release dir> <output .app>}"
cd "$(dirname "$0")/.."

if [ ! -f "$dir/boo-gui" ]; then
  echo "package-macos: no $dir/boo-gui (build first: cargo build --release)" >&2
  exit 1
fi

version="$(crate_version)"
tpl=packaging/macos
# The bundle is put together under a name without .app and moved into
# place once complete: once a folder looks like an app, macOS fails writes
# into it now and then (EBADF, EIO), which broke the theme pack.
stage="$app.partial"
contents="$stage/Contents"

rm -rf "$stage"
mkdir -p "$contents/MacOS" "$contents/Resources"

for bin in $BINS; do
  if [ -f "$dir/$bin" ]; then
    cp "$dir/$bin" "$contents/MacOS/"
    chmod 0755 "$contents/MacOS/$bin"
  fi
done
sed "s/@VERSION@/$version/g" "$tpl/Info.plist" > "$contents/Info.plist"
printf 'APPL????' > "$contents/PkgInfo"
cp "$tpl/AppIcon.icns" "$contents/Resources/"
cp LICENSE NOTICE "$contents/Resources/" 2>/dev/null || true

# The theme gallery reads Contents/Resources/ghostty/themes.pack.
if [ "${BOO_NO_THEMES:-}" != 1 ]; then
  scripts/ghostty-themes.sh "$contents/Resources/ghostty/themes.pack"
fi
rm -rf "$app"
mv "$stage" "$app"
contents="$app/Contents"

# Sign the helpers first, then the bundle, which seals them in.
entitlements="$tpl/Boo.entitlements"
notarize=""
if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ]; then
  notarize=1
fi
if [ -n "${SIGNING_IDENTITY:-}" ]; then
  set -- --force --options runtime --entitlements "$entitlements" --sign "$SIGNING_IDENTITY"
  if [ -n "$notarize" ]; then
    set -- "$@" --timestamp
  fi
else
  echo "package-macos: SIGNING_IDENTITY not set, signing ad hoc"
  set -- --force --entitlements "$entitlements" --sign -
fi
for bin in "$contents/MacOS/"*; do
  name="${bin##*/}"
  if [ "$name" != boo-gui ]; then
    codesign "$@" --identifier "com.boo.app.$name" "$bin"
  fi
done
codesign "$@" "$app"
codesign --verify --strict "$app"

if [ -n "$notarize" ]; then
  zip="$app.notarize.zip"
  ditto -c -k --keepParent "$app" "$zip"
  xcrun notarytool submit "$zip" \
    --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD" --wait
  rm -f "$zip"
  xcrun stapler staple "$app"
fi

echo "$app"
