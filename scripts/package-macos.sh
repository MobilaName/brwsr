#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "error: scripts/package-macos.sh must run on macOS" >&2
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-$ROOT_DIR/target/release/bundle/macos}"
APP_NAME="Brwsr.app"
APP_BUNDLE="$OUT_DIR/$APP_NAME"
PLIST_SRC="$ROOT_DIR/crates/app/macos/Info.plist"
ICON_SRC="$ROOT_DIR/crates/app/macos/Brwsr.icns"
ENTITLEMENTS_SRC="$ROOT_DIR/crates/app/macos/entitlements.plist"
BIN_SRC="$ROOT_DIR/target/release/app"

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    cargo build --release -p app --manifest-path "$ROOT_DIR/Cargo.toml"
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

plutil -lint "$APP_BUNDLE/Contents/Info.plist" >/dev/null
plutil -lint "$ENTITLEMENTS_SRC" >/dev/null

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
    codesign --force --deep --options runtime --entitlements "$ENTITLEMENTS_SRC" --sign "$MACOS_SIGN_IDENTITY" "$APP_BUNDLE"
    echo "Built and signed: $APP_BUNDLE (identity: $MACOS_SIGN_IDENTITY)"
else
    echo "Built unsigned bundle: $APP_BUNDLE (signing/notarization not performed)"
fi
