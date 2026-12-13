.PHONY: build run test lint format clean release app dist linux-build deb rpm appimage linux-packages ghostty-wasm

# Boo is a cargo workspace (this folder). It builds on macOS, Linux and Windows.

# Socket for `make run`, so a dev build never takes over the socket of an
# installed Boo (~/.boo/boo.sock).
DEV_SOCKET ?= $(HOME)/.boo/boo-dev.sock

# ── Develop ──────────────────────────────────────────────────────────────────

build:
	cargo build

# Starts the window with its own socket. The session is not saved (no --save).
run:
	cargo run -p boo-gui -- --socket $(DEV_SOCKET)

test:
	cargo test

lint:
	cargo fmt --all --check && cargo clippy --all-targets -- -D warnings

format:
	cargo fmt --all

clean:
	cargo clean
	rm -rf dist

# ── Release ──────────────────────────────────────────────────────────────────

# RUST_TARGET=aarch64-unknown-linux-musl make release (default: host).
# Linux targets link with `zig cc` (scripts/zig-cc): static, no sysroot.
# Static musl builds leave out boo-gui: it loads X11/Wayland/GL with dlopen.
RUST_TARGET_ENV = $(shell echo $(RUST_TARGET) | tr a-z- A-Z_)
RUST_RELEASE_SCOPE = $(if $(findstring musl,$(RUST_TARGET)),--workspace --exclude boo-gui)
release:
ifneq ($(findstring linux,$(RUST_TARGET)),)
	rustup target add $(RUST_TARGET)
	ZIG_TARGET=$(subst -unknown,,$(RUST_TARGET)) \
		CARGO_TARGET_$(RUST_TARGET_ENV)_LINKER=$(CURDIR)/scripts/zig-cc \
		cargo build --release --target $(RUST_TARGET) $(RUST_RELEASE_SCOPE)
else
	cargo build --release $(if $(RUST_TARGET),--target $(RUST_TARGET))
endif

# macOS: dist/Boo.app from a host release build, signed with SIGNING_IDENTITY
# (ad hoc without it). See scripts/package-macos.sh.
app:
	cargo build --release
	scripts/package-macos.sh target/release dist/Boo.app

# Archive of the release binaries in dist (tar.gz; zip for Windows).
dist: release
	scripts/package.sh $(RUST_TARGET)

# Linux packages (deb, rpm, AppImage) of a glibc build, which carries boo-gui:
#   RUST_TARGET=x86_64-unknown-linux-gnu make linux-packages
# Needs dpkg-deb, rpmbuild, appimagetool (APPIMAGETOOL=path); see
# scripts/package-linux.sh. linux-packages skips tools that are missing.
linux-build:
	cargo build --release $(if $(RUST_TARGET),--target $(RUST_TARGET))

deb: linux-build
	scripts/package-linux.sh deb $(RUST_TARGET)

rpm: linux-build
	scripts/package-linux.sh rpm $(RUST_TARGET)

appimage: linux-build
	scripts/package-linux.sh appimage $(RUST_TARGET)

linux-packages: linux-build
	scripts/package-linux.sh all $(RUST_TARGET)

# ── Ghostty ──────────────────────────────────────────────────────────────────

# Rebuilds the libghostty-vt WebAssembly module of the Remote Control page.
# Run after updating Vendor/ghostty. Needs zig 0.17.1.
REMOTE_CONTROL_WASM = crates/boo-app/assets/remote-control/ghostty-vt.wasm
ghostty-wasm:
	@if [ ! -f Vendor/ghostty/build.zig ]; then git submodule update --init --depth 1 Vendor/ghostty; fi
	cd Vendor/ghostty && zig build -Demit-lib-vt -Dtarget=wasm32-freestanding -Doptimize=ReleaseSmall
	cp Vendor/ghostty/zig-out/bin/ghostty-vt.wasm $(REMOTE_CONTROL_WASM)
