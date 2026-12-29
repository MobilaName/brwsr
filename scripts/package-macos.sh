#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "error: scripts/package-macos.sh must run on macOS" >&2
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_TRIPLE="${CARGO_TARGET:-}"
if [[ -n "$TARGET_TRIPLE" ]]; then
    DEFAULT_OUT_DIR="$ROOT_DIR/target/$TARGET_TRIPLE/release/bundle/macos"
    DEFAULT_BIN_SRC="$ROOT_DIR/target/$TARGET_TRIPLE/release/app"
else
    DEFAULT_OUT_DIR="$ROOT_DIR/target/release/bundle/macos"
    DEFAULT_BIN_SRC="$ROOT_DIR/target/release/app"
fi

OUT_DIR="${1:-$DEFAULT_OUT_DIR}"
APP_NAME="Brwsr.app"
APP_BUNDLE="$OUT_DIR/$APP_NAME"
PLIST_SRC="$ROOT_DIR/crates/app/macos/Info.plist"
ICON_SRC="$ROOT_DIR/crates/app/macos/Brwsr.icns"
ENTITLEMENTS_SRC="$ROOT_DIR/crates/app/macos/entitlements.plist"
BIN_SRC="${BIN_SRC:-$DEFAULT_BIN_SRC}"

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    if [[ -n "$TARGET_TRIPLE" ]]; then
        cargo build --release --locked -p app --target "$TARGET_TRIPLE" --manifest-path "$ROOT_DIR/Cargo.toml"
    else
        cargo build --release -p app --manifest-path "$ROOT_DIR/Cargo.toml"
    fi
fi

if [[ ! -x "$BIN_SRC" ]]; then
    echo "error: release binary not found at $BIN_SRC" >&2
    exit 1
fi

rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$PLIST_SRC" "$APP_BUNDLE/Contents/Info.plist"
cp "$ICON_SRC" "$APP_BUNDLE/Contents/Resources/Brwsr.icns"
cp "$BIN_SRC" "$APP_BUNDLE/Contents/MacOS/brwsr"
chmod 755 "$APP_BUNDLE/Contents/MacOS/brwsr"

SHORT_VERSION="$(plutil -extract CFBundleShortVersionString raw "$APP_BUNDLE/Contents/Info.plist")"
GIT_SHA="$(git -C "$ROOT_DIR" rev-parse --short HEAD 2>/dev/null || echo dev)"
BUNDLE_VERSION="${BUNDLE_VERSION:-${SHORT_VERSION}+${GIT_SHA}}"
plutil -replace CFBundleVersion -string "$BUNDLE_VERSION" "$APP_BUNDLE/Contents/Info.plist"

plutil -lint "$APP_BUNDLE/Contents/Info.plist" >/dev/null
plutil -lint "$ENTITLEMENTS_SRC" >/dev/null

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
    if [[ "$MACOS_SIGN_IDENTITY" != "-" ]]; then
        codesign --force --deep --options runtime --timestamp --entitlements "$ENTITLEMENTS_SRC" --sign "$MACOS_SIGN_IDENTITY" "$APP_BUNDLE"
    else
        codesign --force --deep --options runtime --entitlements "$ENTITLEMENTS_SRC" --sign "$MACOS_SIGN_IDENTITY" "$APP_BUNDLE"
    fi
    codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"
    echo "Built and signed: $APP_BUNDLE (identity: $MACOS_SIGN_IDENTITY)"
else
    echo "Built unsigned bundle: $APP_BUNDLE (signing/notarization not performed)"
fi

if [[ "${CREATE_DMG:-0}" == "1" || -n "${DMG_PATH:-}" ]]; then
    DMG_OUT="${DMG_PATH:-$OUT_DIR/Brwsr.dmg}"
    mkdir -p "$(dirname "$DMG_OUT")"
    DMG_STAGING="$(mktemp -d)"
    trap 'rm -rf "$DMG_STAGING"' EXIT

    ditto "$APP_BUNDLE" "$DMG_STAGING/$APP_NAME"
    ln -s /Applications "$DMG_STAGING/Applications"

    rm -f "$DMG_OUT"
    hdiutil create -volname "Brwsr" -srcfolder "$DMG_STAGING" -ov -format UDZO "$DMG_OUT" >/dev/null

    if [[ -n "${MACOS_SIGN_IDENTITY:-}" && "$MACOS_SIGN_IDENTITY" != "-" ]]; then
        codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$DMG_OUT"
        codesign --verify --verbose=2 "$DMG_OUT"
        echo "Created and signed DMG: $DMG_OUT"
    else
        echo "Created unsigned DMG: $DMG_OUT"
    fi
fi
