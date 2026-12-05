.PHONY: build bundle run stop clean ghostty ironmark editor setup release test app sign notarize zip zip-from-app dmg dmg-from-app dist lint format rust rust-test rust-lint rust-release rust-dist rust-linux-build rust-deb rust-rpm rust-appimage rust-linux-packages

# ── Configuration ────────────────────────────────────────────────────────────

APP_NAME     := Boo
BUNDLE_ID    := com.boo.app
VERSION      := $(shell /usr/libexec/PlistBuddy -c "Print CFBundleShortVersionString" Boo/App/Info.plist 2>/dev/null || echo "0.1.0")
BUILD_DIR    := .build
APP_BUNDLE   := $(BUILD_DIR)/$(APP_NAME).app
ZIP_NAME     := $(APP_NAME)-$(VERSION).zip
DMG_NAME     := $(APP_NAME)-$(VERSION).dmg
DSYM_BUNDLE  := $(BUILD_DIR)/$(APP_NAME).app.dSYM
DSYM_ZIP     := $(APP_NAME)-$(VERSION).dSYM.zip

# Signing (set via environment or CI secrets)
SIGNING_IDENTITY ?=
APPLE_ID         ?=
APPLE_TEAM_ID    ?=
APPLE_PASSWORD   ?=
# Identity `make run` signs with when present (see scripts/create-signing-cert.sh).
# A stable identity keeps macOS privacy grants across rebuilds; ad-hoc resets them.
LOCAL_SIGNING_IDENTITY ?= Boo Self-Signed

# ── GhosttyKit (macOS) ──────────────────────────────────────────────────────

# Xcode 26 beta ships macOS SDK .tbd stubs with only arm64e (no arm64), which
# breaks zig 0.15's linker. The CLT macOS SDK still includes arm64. This
# wrapper intercepts `xcrun --sdk macosx --show-sdk-path` to return the CLT
# SDK while letting all other xcrun calls (iOS SDK, metal, etc.) pass through.
XCRUN_WRAPPER_DIR := $(BUILD_DIR)/xcrun-wrapper

$(XCRUN_WRAPPER_DIR)/xcrun:
	@mkdir -p $(XCRUN_WRAPPER_DIR)
	@CLT_SDK=$$(DEVELOPER_DIR=/Library/Developer/CommandLineTools xcrun --sdk macosx --show-sdk-path 2>/dev/null); \
	XCODE_SDK=$$(xcrun --sdk macosx --show-sdk-path 2>/dev/null); \
	XCODE_TBD="$$XCODE_SDK/usr/lib/libSystem.B.tbd"; \
	NEED_WRAPPER=false; \
	if [ -n "$$CLT_SDK" ] && [ "$$CLT_SDK" != "$$XCODE_SDK" ] && [ -f "$$XCODE_TBD" ]; then \
		TOP_TARGETS=$$(head -4 "$$XCODE_TBD" | grep '^targets:'); \
		if echo "$$TOP_TARGETS" | grep -q 'arm64e-macos' && \
		   ! echo "$$TOP_TARGETS" | grep -qE '[ ,]arm64-macos[ ,\]]'; then \
			NEED_WRAPPER=true; \
		fi; \
	fi; \
	if $$NEED_WRAPPER; then \
		echo "==> Xcode macOS SDK missing arm64 stubs; using CLT SDK for zig"; \
		printf '#!/bin/bash\n\
sdk_is_macosx=false; has_show_sdk_path=false\n\
for arg in "$$@"; do\n\
  case "$$arg" in macosx) sdk_is_macosx=true ;; --show-sdk-path) has_show_sdk_path=true ;; esac\n\
done\n\
if $$sdk_is_macosx && $$has_show_sdk_path; then echo "%s"; exit 0; fi\n\
exec /usr/bin/xcrun "$$@"\n' "$$CLT_SDK" > $(XCRUN_WRAPPER_DIR)/xcrun; \
	else \
		printf '#!/bin/bash\nexec /usr/bin/xcrun "$$@"\n' > $(XCRUN_WRAPPER_DIR)/xcrun; \
	fi
	@chmod +x $(XCRUN_WRAPPER_DIR)/xcrun

# The static archive GhosttyKit emits and Package.swift links against. Upstream has
# renamed this before (it used to carry a `-fat` suffix), and the failure mode is a
# bare `ld: library not found` from a clean checkout while a stale local copy keeps
# working — so keep this the single source of truth and assert it after building.
GHOSTTY_LIB_NAME = ghostty-internal
GHOSTTY_LIB = Vendor/ghostty/macos/GhosttyKit.xcframework/macos-arm64/lib$(GHOSTTY_LIB_NAME).a
# Prelinked libghostty-vt for the recording video exporter (CGhosttyVT).
GHOSTTY_VT_LIB = Vendor/ghostty/macos/GhosttyVT/libghostty-vt-boo.a

# Initialize Ghostty submodule and build GhosttyKit xcframework (macOS)
ghostty: $(XCRUN_WRAPPER_DIR)/xcrun
	@if [ ! -f Vendor/ghostty/build.zig ]; then \
		echo "==> Initializing Ghostty submodule..."; \
		git submodule update --init --depth 1 Vendor/ghostty; \
	fi
	@$(MAKE) ghostty-patches
	@# Stamp = submodule commit + patches: a restored CI cache from an older Ghostty
	@# revision must rebuild too, not just a patch change.
	@PATCH_HASH=$$( (git -C Vendor/ghostty rev-parse HEAD; cat Vendor/patches/*.patch 2>/dev/null) | shasum -a 256 | cut -d' ' -f1); \
	STAMP=Vendor/ghostty/macos/.patches-stamp; \
	if [ ! -f $(GHOSTTY_LIB) ] \
		|| [ "$$(cat $$STAMP 2>/dev/null)" != "$$PATCH_HASH" ]; then \
		echo "==> Building GhosttyKit..."; \
		(cd Vendor/ghostty && PATH="$(CURDIR)/$(XCRUN_WRAPPER_DIR):$$PATH" zig build -Demit-xcframework=true -Dxcframework-target=native -Demit-macos-app=false -Doptimize=ReleaseFast) && \
		PATH="$(CURDIR)/$(XCRUN_WRAPPER_DIR):$$PATH" scripts/build-ghostty-vt.sh && \
		echo "$$PATCH_HASH" > "$(CURDIR)/$$STAMP"; \
	elif [ ! -f $(GHOSTTY_VT_LIB) ]; then \
		PATH="$(CURDIR)/$(XCRUN_WRAPPER_DIR):$$PATH" scripts/build-ghostty-vt.sh; \
	else \
		echo "==> GhosttyKit already built"; \
	fi
	@if ! cmp -s Vendor/ghostty/include/ghostty.h CGhostty/include/ghostty.h; then \
		echo "==> Syncing CGhostty/include/ghostty.h from Vendor/ghostty"; \
		cp Vendor/ghostty/include/ghostty.h CGhostty/include/ghostty.h; \
	fi
	@if [ ! -f $(GHOSTTY_LIB) ]; then \
		echo "ERROR: expected $(GHOSTTY_LIB) after building GhosttyKit."; \
		echo "       Upstream may have renamed the archive. Emitted instead:"; \
		ls Vendor/ghostty/macos/GhosttyKit.xcframework/macos-arm64/*.a 2>/dev/null || echo "       (none)"; \
		echo "       Update GHOSTTY_LIB_NAME in the Makefile and the matching"; \
		echo "       .linkedLibrary(...) in Package.swift."; \
		exit 1; \
	fi

# Apply local Ghostty patches (Vendor/patches/*.patch). Idempotent: a patch
# that no longer applies forward but applies in reverse is already in.
ghostty-patches:
	@for p in Vendor/patches/*.patch; do \
		[ -f "$$p" ] || continue; \
		if git -C Vendor/ghostty apply --check "../../$$p" 2>/dev/null; then \
			echo "==> Applying $$p"; \
			git -C Vendor/ghostty apply "../../$$p"; \
		elif git -C Vendor/ghostty apply --check --reverse "../../$$p" 2>/dev/null; then \
			echo "==> $$p already applied"; \
		else \
			echo "ERROR: $$p does not apply to Vendor/ghostty" >&2; \
			exit 1; \
		fi; \
	done

# Build the libghostty-vt WebAssembly module used by the Remote Control web
# UI and copy it into the app resources. Run after updating Vendor/ghostty.
ghostty-wasm: $(XCRUN_WRAPPER_DIR)/xcrun ghostty-patches
	@echo "==> Building ghostty-vt.wasm..."
	@cd Vendor/ghostty && PATH="$(CURDIR)/$(XCRUN_WRAPPER_DIR):$$PATH" zig build -Demit-lib-vt -Dtarget=wasm32-freestanding -Doptimize=ReleaseSmall
	@cp Vendor/ghostty/zig-out/bin/ghostty-vt.wasm Boo/Resources/RemoteControl/ghostty-vt.wasm
	@echo "==> Copied to Boo/Resources/RemoteControl/ghostty-vt.wasm"

# ── Ironmark (macOS) ────────────────────────────────────────────────────────

# Build ironmark static library for markdown rendering
ironmark:
	@if [ ! -f Vendor/ironmark/Cargo.toml ]; then \
		echo "==> Initializing ironmark submodule..."; \
		git submodule update --init --depth 1 Vendor/ironmark; \
	fi
	@echo "==> Building ironmark..."
	@cd Vendor/ironmark && \
		CARGO_TARGET_DIR=target-macos15 \
		MACOSX_DEPLOYMENT_TARGET=15.0 RUSTFLAGS="-C link-arg=-mmacosx-version-min=15.0" \
		cargo build --release --target aarch64-apple-darwin && \
		mkdir -p macos-arm64 && \
		cp target-macos15/aarch64-apple-darwin/release/libironmark.a macos-arm64/

# Build the bundled CodeMirror editor assets with Vite
editor:
	cd Boo/Resources/EditorSource && CI=true pnpm install --frozen-lockfile && pnpm build

editor-lint:
	cd Boo/Resources/EditorSource && CI=true pnpm install --frozen-lockfile && pnpm lint

editor-format:
	cd Boo/Resources/EditorSource && CI=true pnpm install --frozen-lockfile && pnpm format

# ── Build ────────────────────────────────────────────────────────────────────

# Full setup: Ghostty, ironmark, then Boo
setup: ghostty ironmark build

# Build Boo (macOS — requires GhosttyKit)
build: editor
	swift build
	@# Bundle Ghostty resources next to the executable so shell integration works
	@for dir in .build/debug .build/arm64-apple-macosx/debug; do \
		if [ -d "$$dir" ]; then \
			mkdir -p "$$dir/ghostty-resources"; \
			rsync -a --delete --delete-excluded --exclude themes Vendor/ghostty/zig-out/share/ghostty/ "$$dir/ghostty-resources/ghostty/"; \
			scripts/pack-ghostty-themes.sh Vendor/ghostty/zig-out/share/ghostty/themes "$$dir/ghostty-resources/ghostty/themes.pack"; \
			rsync -a --delete Vendor/ghostty/zig-out/share/terminfo/ "$$dir/ghostty-resources/terminfo/"; \
		fi; \
	done
	@echo "==> Ghostty resources bundled"

# Assemble .build/debug/Boo.app without starting it
bundle: build
	@mkdir -p .build/debug/Boo.app/Contents/MacOS
	@mkdir -p .build/debug/Boo.app/Contents/Resources
	@mkdir -p .build/debug/Boo.app/Contents/Frameworks
	@cp .build/debug/BooApp .build/debug/Boo.app/Contents/MacOS/Boo
	@cp Boo/App/Info.plist .build/debug/Boo.app/Contents/
	@/usr/libexec/PlistBuddy -c "Delete SUFeedURL" .build/debug/Boo.app/Contents/Info.plist 2>/dev/null || true
	@/usr/libexec/PlistBuddy -c "Delete SUPublicEDKey" .build/debug/Boo.app/Contents/Info.plist 2>/dev/null || true
	@for bundle in .build/debug/*.bundle; do \
		if [ -d "$$bundle" ]; then \
			rsync -a --delete "$$bundle" .build/debug/Boo.app/Contents/Resources/; \
		fi; \
	done
	@for dir in .build/debug .build/arm64-apple-macosx/debug; do \
		if [ -d "$$dir" ]; then \
			for framework in "$$dir"/*.framework; do \
				if [ -d "$$framework" ]; then \
					rm -rf ".build/debug/Boo.app/Contents/Frameworks/$$(basename "$$framework")"; \
					rsync -a "$$framework" .build/debug/Boo.app/Contents/Frameworks/; \
				fi; \
			done; \
		fi; \
	done
	@rsync -a --delete .build/debug/ghostty-resources/ghostty/ .build/debug/Boo.app/Contents/Resources/ghostty/ 2>/dev/null || true
	@rsync -a .build/debug/ghostty-resources/terminfo .build/debug/Boo.app/Contents/Resources/ 2>/dev/null || true
	@rsync -a Resources/shell-integration .build/debug/Boo.app/Contents/Resources/
	@ID="$(SIGNING_IDENTITY)"; \
	if [ -z "$$ID" ] && security find-identity -p codesigning 2>/dev/null | grep -q "\"$(LOCAL_SIGNING_IDENTITY)\""; then \
		ID="$(LOCAL_SIGNING_IDENTITY)"; \
	fi; \
	codesign --force --deep --sign "$${ID:--}" --entitlements Boo/App/Boo.entitlements .build/debug/Boo.app 2>/dev/null || true

# Build and run as a proper .app bundle so macOS menu/shortcut wiring works
run: bundle
	@$(MAKE) --no-print-directory stop
	open .build/debug/Boo.app

# Quit the dev build only. Matches this checkout's .build path: `pkill -x Boo` or a bare
# `Boo.app/Contents/MacOS/Boo` pattern also kills the installed /Applications/Boo.app.
DEV_BOO_PATTERN = $(CURDIR)/\.build/.*/Boo\.app/Contents/MacOS/Boo
stop:
	@pkill -f '$(DEV_BOO_PATTERN)' 2>/dev/null || true; \
	for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do pkill -0 -f '$(DEV_BOO_PATTERN)' 2>/dev/null || break; sleep 0.02; done

# Release build
release: editor
	swift build -c release
	@for dir in .build/release .build/arm64-apple-macosx/release; do \
		if [ -d "$$dir" ]; then \
			mkdir -p "$$dir/ghostty-resources"; \
			rsync -a --delete --delete-excluded --exclude themes Vendor/ghostty/zig-out/share/ghostty/ "$$dir/ghostty-resources/ghostty/"; \
			scripts/pack-ghostty-themes.sh Vendor/ghostty/zig-out/share/ghostty/themes "$$dir/ghostty-resources/ghostty/themes.pack"; \
			rsync -a --delete Vendor/ghostty/zig-out/share/terminfo/ "$$dir/ghostty-resources/terminfo/"; \
		fi; \
	done
	@echo "==> Release build complete"

# Run tests (macOS only — tests depend on AppKit types)
test: editor
	swift test --disable-swift-testing

# ── App Bundle (macOS) ───────────────────────────────────────────────────────

# Find the release binary (SPM may use different output dirs)
RELEASE_BIN = $(shell \
	if [ -f .build/release/BooApp ]; then echo .build/release/BooApp; \
	elif [ -f .build/arm64-apple-macosx/release/BooApp ]; then echo .build/arm64-apple-macosx/release/BooApp; \
	fi)

# Create macOS .app bundle from release build
app: release
	@echo "==> Creating $(APP_NAME).app bundle..."
	@rm -rf "$(APP_BUNDLE)"
	@mkdir -p "$(APP_BUNDLE)/Contents/MacOS"
	@mkdir -p "$(APP_BUNDLE)/Contents/Resources"
	@mkdir -p "$(APP_BUNDLE)/Contents/Frameworks"
	@cp "$(RELEASE_BIN)" "$(APP_BUNDLE)/Contents/MacOS/$(APP_NAME)"
	@# dSYM must come from the unstripped binary (its debug map points at the .o files);
	@# same build → same UUID, so release crash logs symbolicate against it.
	@rm -rf "$(DSYM_BUNDLE)"
	@dsymutil "$(APP_BUNDLE)/Contents/MacOS/$(APP_NAME)" -o "$(DSYM_BUNDLE)"
	@strip "$(APP_BUNDLE)/Contents/MacOS/$(APP_NAME)"
	@cp Boo/App/Info.plist "$(APP_BUNDLE)/Contents/"
	@RESOURCE_BUILD_DIR="$$(dirname "$(RELEASE_BIN)")"; \
	for bundle in "$$RESOURCE_BUILD_DIR"/*.bundle; do \
		if [ -d "$$bundle" ]; then \
			rsync -a "$$bundle" "$(APP_BUNDLE)/Contents/Resources/"; \
		fi; \
	done
	@for dir in .build/release .build/arm64-apple-macosx/release; do \
		if [ -d "$$dir" ]; then \
			for framework in "$$dir"/*.framework; do \
				if [ -d "$$framework" ]; then \
					rm -rf "$(APP_BUNDLE)/Contents/Frameworks/$$(basename "$$framework")"; \
					rsync -a "$$framework" "$(APP_BUNDLE)/Contents/Frameworks/"; \
				fi; \
			done; \
		fi; \
	done
	@# Ghostty's ~900 theme files go in as one packed file (see the script).
	@rsync -a --delete --delete-excluded --exclude themes Vendor/ghostty/zig-out/share/ghostty/ "$(APP_BUNDLE)/Contents/Resources/ghostty/"
	@scripts/pack-ghostty-themes.sh Vendor/ghostty/zig-out/share/ghostty/themes "$(APP_BUNDLE)/Contents/Resources/ghostty/themes.pack"
	@rsync -a Vendor/ghostty/zig-out/share/terminfo/ "$(APP_BUNDLE)/Contents/Resources/terminfo/"
	@# Boo's shell integration and agent hooks; installed into ~/.boo on launch.
	@rsync -a Resources/shell-integration "$(APP_BUNDLE)/Contents/Resources/"
	@if [ -f assets/AppIcon.icns ]; then \
		cp assets/AppIcon.icns "$(APP_BUNDLE)/Contents/Resources/"; \
		cp assets/AppIcon-*.icns "$(APP_BUNDLE)/Contents/Resources/"; \
	fi
	@echo "==> $(APP_BUNDLE) created"

# ── Code Signing (macOS) ────────────────────────────────────────────────────

sign:
	@if [ -z "$(SIGNING_IDENTITY)" ]; then \
		echo "ERROR: SIGNING_IDENTITY not set. Export it or pass via make sign SIGNING_IDENTITY='...'"; \
		exit 1; \
	fi
	@echo "==> Signing $(APP_BUNDLE)..."
	codesign --force --deep --options runtime --sign "$(SIGNING_IDENTITY)" \
		--entitlements Boo/App/Boo.entitlements \
		"$(APP_BUNDLE)"
	@echo "==> Signed"

# ── Notarization (macOS) ────────────────────────────────────────────────────

notarize:
	@if [ -z "$(APPLE_ID)" ] || [ -z "$(APPLE_TEAM_ID)" ] || [ -z "$(APPLE_PASSWORD)" ]; then \
		echo "ERROR: Set APPLE_ID, APPLE_TEAM_ID, and APPLE_PASSWORD"; \
		exit 1; \
	fi
	@echo "==> Submitting for notarization..."
	@ditto -c -k --keepParent "$(APP_BUNDLE)" "$(BUILD_DIR)/$(APP_NAME)-notarize.zip"
	xcrun notarytool submit "$(BUILD_DIR)/$(APP_NAME)-notarize.zip" \
		--apple-id "$(APPLE_ID)" \
		--team-id "$(APPLE_TEAM_ID)" \
		--password "$(APPLE_PASSWORD)" \
		--wait
	xcrun stapler staple "$(APP_BUNDLE)"
	@rm -f "$(BUILD_DIR)/$(APP_NAME)-notarize.zip"
	@echo "==> Notarized and stapled"

# ── DMG Packaging (macOS) ───────────────────────────────────────────────────

zip: app zip-from-app

zip-from-app:
	@echo "==> Creating $(ZIP_NAME)..."
	@rm -f "$(BUILD_DIR)/$(ZIP_NAME)"
	@ditto -c -k --keepParent "$(APP_BUNDLE)" "$(BUILD_DIR)/$(ZIP_NAME)"
	@echo "==> $(BUILD_DIR)/$(ZIP_NAME) created"
	@if [ -d "$(DSYM_BUNDLE)" ]; then \
		rm -f "$(BUILD_DIR)/$(DSYM_ZIP)"; \
		ditto -c -k --keepParent "$(DSYM_BUNDLE)" "$(BUILD_DIR)/$(DSYM_ZIP)"; \
		echo "==> $(BUILD_DIR)/$(DSYM_ZIP) created"; \
	fi

dmg: app dmg-from-app

dmg-from-app:
	@echo "==> Creating $(DMG_NAME)..."
	@rm -f "$(BUILD_DIR)/$(DMG_NAME)"
	@mkdir -p "$(BUILD_DIR)/dmg-staging"
	@cp -R "$(APP_BUNDLE)" "$(BUILD_DIR)/dmg-staging/"
	@ln -sf /Applications "$(BUILD_DIR)/dmg-staging/Applications"
	@hdiutil create -volname "$(APP_NAME)" \
		-srcfolder "$(BUILD_DIR)/dmg-staging" \
		-ov -format UDZO \
		"$(BUILD_DIR)/$(DMG_NAME)"
	@rm -rf "$(BUILD_DIR)/dmg-staging"
	@echo "==> $(BUILD_DIR)/$(DMG_NAME) created"

# Full macOS distribution pipeline
dist: app
	@if [ -n "$(SIGNING_IDENTITY)" ]; then \
		$(MAKE) sign; \
	else \
		echo "==> Skipping signing (SIGNING_IDENTITY not set)"; \
	fi
	@if [ -n "$(APPLE_ID)" ] && [ -n "$(APPLE_TEAM_ID)" ] && [ -n "$(APPLE_PASSWORD)" ]; then \
		$(MAKE) notarize; \
	else \
		echo "==> Skipping notarization (Apple credentials not set)"; \
	fi
	$(MAKE) zip-from-app

# ── Rust port (rust/: boo CLI, boo-mcp; builds on Linux, macOS, Windows) ──

rust:
	cd rust && cargo build

rust-test:
	cd rust && cargo test

rust-lint:
	cd rust && cargo fmt --all --check && cargo clippy --all-targets -- -D warnings

# RUST_TARGET=aarch64-unknown-linux-musl make rust-release (default: host).
# Linux targets link with `zig cc` (rust/scripts/zig-cc): static, no sysroot.
# Static musl builds leave out boo-gui: it loads X11/Wayland/GL with dlopen.
RUST_TARGET_ENV = $(shell echo $(RUST_TARGET) | tr a-z- A-Z_)
RUST_RELEASE_SCOPE = $(if $(findstring musl,$(RUST_TARGET)),--workspace --exclude boo-gui)
rust-release:
ifneq ($(findstring linux,$(RUST_TARGET)),)
	rustup target add $(RUST_TARGET)
	cd rust && ZIG_TARGET=$(subst -unknown,,$(RUST_TARGET)) \
		CARGO_TARGET_$(RUST_TARGET_ENV)_LINKER=$(CURDIR)/rust/scripts/zig-cc \
		cargo build --release --target $(RUST_TARGET) $(RUST_RELEASE_SCOPE)
else
	cd rust && cargo build --release $(if $(RUST_TARGET),--target $(RUST_TARGET))
endif

# Archive of the release binaries in rust/dist (tar.gz; zip for Windows).
rust-dist: rust-release
	rust/scripts/package.sh $(RUST_TARGET)

# Linux packages (deb, rpm, AppImage) of a glibc build, which carries boo-gui:
#   RUST_TARGET=x86_64-unknown-linux-gnu make rust-linux-packages
# Needs dpkg-deb, rpmbuild, appimagetool (APPIMAGETOOL=path); see
# rust/scripts/package-linux.sh. rust-linux-packages skips tools that are missing.
rust-linux-build:
	cd rust && cargo build --release $(if $(RUST_TARGET),--target $(RUST_TARGET))

rust-deb: rust-linux-build
	rust/scripts/package-linux.sh deb $(RUST_TARGET)

rust-rpm: rust-linux-build
	rust/scripts/package-linux.sh rpm $(RUST_TARGET)

rust-appimage: rust-linux-build
	rust/scripts/package-linux.sh appimage $(RUST_TARGET)

rust-linux-packages: rust-linux-build
	rust/scripts/package-linux.sh all $(RUST_TARGET)

# ── Lint & Format ────────────────────────────────────────────────────────────

lint:
	$(MAKE) editor-lint
	swift-format lint --strict --recursive Boo/ BooApp/ Tests/

format:
	$(MAKE) editor-format
	swift-format format --in-place --recursive Boo/ BooApp/ Tests/

# ── Cleanup ──────────────────────────────────────────────────────────────────

clean:
	swift package clean
	rm -rf .build

clean-ghostty:
	rm -rf Vendor/ghostty/macos/GhosttyKit.xcframework
	rm -rf Vendor/ghostty/.zig-cache Vendor/ghostty/zig-out
