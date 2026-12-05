#!/bin/bash
# Builds Linux packages from the release binaries of one target:
#   boo_<version>_<arch>.deb, boo-<version>-1.<arch>.rpm,
#   boo-<version>-<arch>.AppImage   (all in rust/dist, plus .sha256 files)
# Usage: scripts/package-linux.sh <deb|rpm|appimage|all> [target]
# The target must be a build that has boo-gui: a glibc one such as
# x86_64-unknown-linux-gnu (the default on Linux hosts). Static musl builds
# leave boo-gui out because it loads X11/Wayland/GL with dlopen, so they
# cannot be packaged. BOO_VERSION overrides the version.
# Tools: dpkg-deb (deb), rpmbuild (rpm), appimagetool (AppImage; set
# APPIMAGETOOL to its path). A missing tool skips that format, unless
# the format was asked for by name.
# Runs on bash 3.2.
set -euo pipefail

. "$(dirname "$0")/lib.sh"

cd "$(dirname "$0")/.."
root="$(pwd)"
tpl="$root/packaging/linux"

what="${1:-all}"
target="${2:-}"
host="$(host_triple)"
if [ -z "$target" ]; then
  target="$host"
fi

case "$what" in
  deb | rpm | appimage | all) ;;
  *)
    echo "usage: package-linux.sh <deb|rpm|appimage|all> [target]" >&2
    exit 2
    ;;
esac

case "$target" in
  x86_64-*-linux-gnu) arch=x86_64 deb_arch=amd64 ;;
  aarch64-*-linux-gnu) arch=aarch64 deb_arch=arm64 ;;
  *-linux-musl)
    echo "package-linux: $target has no boo-gui; use the -gnu target" >&2
    exit 1
    ;;
  *)
    echo "package-linux: unsupported target $target" >&2
    exit 1
    ;;
esac

dir="$(release_dir "$target" "$host")"
if [ ! -f "$dir/boo-gui" ]; then
  echo "package-linux: no $dir/boo-gui (run: cargo build --release --target $target)" >&2
  exit 1
fi

version="$(crate_version)"
date="$(date -u +%Y-%m-%d)"
mkdir -p dist
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# need <tool> <format>: 0 when usable; otherwise skip, or fail if asked by name.
need() {
  if command -v "$1" >/dev/null 2>&1; then
    return 0
  fi
  if [ "$what" = "all" ]; then
    echo "package-linux: $1 not found, skipping $2" >&2
    return 1
  fi
  echo "package-linux: $1 not found, cannot build $2" >&2
  exit 1
}

sum() {
  (
    cd dist
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$1" > "$1.sha256"
    else
      shasum -a 256 "$1" > "$1.sha256"
    fi
  )
  echo "rust/dist/$1"
}

# stage <dir>: the install tree shared by deb and rpm.
stage() {
  local s="$1" bin
  mkdir -p "$s/usr/bin" "$s/usr/share/applications" "$s/usr/share/metainfo"
  for bin in $BINS; do
    if [ ! -f "$dir/$bin" ]; then
      echo "package-linux: missing $dir/$bin" >&2
      exit 1
    fi
    install -m 0755 "$dir/$bin" "$s/usr/bin/$bin"
  done
  install -m 0644 "$tpl/boo.desktop" "$s/usr/share/applications/boo.desktop"
  sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$date/" "$tpl/boo.metainfo.xml" \
    > "$s/usr/share/metainfo/boo.metainfo.xml"
  chmod 0644 "$s/usr/share/metainfo/boo.metainfo.xml"
  mkdir -p "$s/usr/share/icons"
  cp -R "$tpl/icons/hicolor" "$s/usr/share/icons/"
  find "$s/usr/share/icons" -type f -exec chmod 0644 {} +
  find "$s" -type d -exec chmod 0755 {} +
}

build_deb() {
  need dpkg-deb deb || return 0
  local s="$work/deb" size
  stage "$s"
  size="$(du -sk "$s/usr" | cut -f1)"
  mkdir -p "$s/DEBIAN"
  # A pre-release version sorts before its release with "~" in a deb.
  sed -e "s/@VERSION@/$(echo "$version" | sed 's/-/~/')/" \
    -e "s/@DEB_ARCH@/$deb_arch/" -e "s/@SIZE_KB@/$size/" \
    "$tpl/deb-control.in" > "$s/DEBIAN/control"
  local out="boo_${version}_${deb_arch}.deb"
  dpkg-deb --build --root-owner-group "$s" "dist/$out" >/dev/null
  sum "$out"
}

build_rpm() {
  need rpmbuild rpm || return 0
  local s="$work/rpm-stage" top="$work/rpmbuild"
  stage "$s"
  mkdir -p "$top/BUILD" "$top/RPMS" "$top/SPECS"
  sed -e "s/@RPM_VERSION@/$(echo "$version" | sed 's/-/~/')/" \
    -e "s/@RPM_ARCH@/$arch/" -e "s|@STAGE@|$s|" \
    "$tpl/rpm.spec.in" > "$top/SPECS/boo.spec"
  rpmbuild -bb --target "$arch-linux" --define "_topdir $top" "$top/SPECS/boo.spec" >/dev/null
  local out
  out="$(cd "$top/RPMS/$arch" && ls boo-*.rpm | head -n 1)"
  cp "$top/RPMS/$arch/$out" "dist/$out"
  sum "$out"
}

build_appimage() {
  local tool="${APPIMAGETOOL:-appimagetool}"
  need "$tool" AppImage || return 0
  local app="$work/Boo.AppDir" bin
  mkdir -p "$app/usr/bin" "$app/usr/share/metainfo"
  for bin in $BINS; do
    install -m 0755 "$dir/$bin" "$app/usr/bin/$bin"
  done
  install -m 0755 "$tpl/AppRun" "$app/AppRun"
  install -m 0644 "$tpl/boo.desktop" "$app/boo.desktop"
  install -m 0644 "$tpl/icons/hicolor/256x256/apps/boo.png" "$app/boo.png"
  cp "$app/boo.png" "$app/.DirIcon"
  sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$date/" "$tpl/boo.metainfo.xml" \
    > "$app/usr/share/metainfo/boo.metainfo.xml"
  local out="boo-${version}-${arch}.AppImage"
  # Extract-and-run: CI runners have no FUSE.
  ARCH="$arch" APPIMAGE_EXTRACT_AND_RUN=1 "$tool" "$app" "dist/$out" >/dev/null
  sum "$out"
}

case "$what" in
  deb) build_deb ;;
  rpm) build_rpm ;;
  appimage) build_appimage ;;
  all)
    build_deb
    build_rpm
    build_appimage
    ;;
esac
