#!/bin/bash
# Builds each downloadable grammar package as a library and copies it into
# dist as a release asset of its own:
#   dist/boo-grammar-<package>-<version>-<target>.<dylib|so|dll> plus .sha256
# Boo leaves these grammars out of the app and downloads one the first time
# a file needs it (crates/plugins/viewer-editor/src/grammars.rs).
# Usage: scripts/package-grammars.sh [package...]
# Without arguments it packages DOWNLOADABLE. BOO_VERSION overrides the
# version. Runs on bash 3.2.
set -eu

. "$(dirname "$0")/lib.sh"

cd "$(dirname "$0")/.."

# The packages the viewer-editor plugin does not build in; keep in step with
# its boo-grammars features (a test there checks).
DOWNLOADABLE="cpp ruby php swift kotlin sql"

packages="${*:-$DOWNLOADABLE}"
target="$(host_triple)"
version="$(crate_version)"
case "$(uname -s)" in
  Darwin) ext=dylib; built=libboo_grammar_dylib.dylib ;;
  MINGW* | MSYS* | CYGWIN*) ext=dll; built=boo_grammar_dylib.dll ;;
  *) ext=so; built=libboo_grammar_dylib.so ;;
esac

mkdir -p dist
for package in $packages; do
  cargo build --release -p boo-grammar-dylib --features "$package"
  name="boo-grammar-$package-$version-$target.$ext"
  cp "target/release/$built" "dist/$name"
  (
    cd dist
    # The sums format Boo reads: "<hash>  <name>".
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$name" > "$name.sha256"
    else
      shasum -a 256 "$name" > "$name.sha256"
    fi
  )
  echo "dist/$name"
done
