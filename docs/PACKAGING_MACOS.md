# macOS Packaging & Release Guide (RC Slice)

This document covers building, running, signing, notarizing, and verifying the macOS `.app` bundle for **Brwsr**.

## 1. Version & Protocol Compatibility

- **App version:** `0.1.0` (`CFBundleShortVersionString` / `CFBundleVersion`)
- **Bundle identifier:** `io.brwsr.desktop`
- **Minimum macOS version:** `13.0` (`LSMinimumSystemVersion`)
- **MCP transport & protocol:** Streamable HTTP (`/mcp`, loopback `127.0.0.1` only), MCP protocol `2025-03-26`
- **Page bridge protocol:** `v1` (`page-bridge`)

## 2. Native Runtime Prerequisites

- macOS 13.0 or later (verified on macOS 27.3 Apple Silicon / `arm64`, WebKit framework `22626`).
- System `WebKit.framework` (provided by macOS).
- No Node.js, Python, Docker, Playwright, or separate MCP daemon is required at runtime.

## 3. Building the `.app` Bundle

Run the packaging script from the repository root:

```bash
./scripts/package-macos.sh
```

This builds `target/release/app` and assembles:

```text
target/release/bundle/macos/Brwsr.app/
  Contents/
    Info.plist          # from crates/app/macos/Info.plist
    MacOS/
      brwsr             # release binary
    Resources/
      Brwsr.icns        # app bundle icon from crates/app/macos/Brwsr.icns
```

`Info.plist` and `crates/app/macos/entitlements.plist` are both validated with `plutil -lint` during packaging.

### Privacy Usage Descriptions & Hardened Runtime Entitlements

- **`crates/app/macos/Info.plist`:** Declares `NSCameraUsageDescription`, `NSMicrophoneUsageDescription`, `NSScreenCaptureUsageDescription`, and `NSAudioCaptureUsageDescription` so macOS TCC can present native camera, microphone, and screen/system-audio capture permission prompts when a website requests WebRTC media input or an agent starts call transcription.
- **`crates/app/macos/entitlements.plist`:** Declares `com.apple.security.device.camera` (`true`) and `com.apple.security.device.audio-input` (`true`) for Hardened Runtime (`--options runtime`) code signing.

## 4. App Data & Profile Directory

On macOS, `Brwsr` stores all runtime state under:

```text
~/Library/Application Support/Brwsr/
  brwsr.db              # SQLite metadata (settings, profiles, MCP endpoint config)
  mcp-token             # 0600 bearer token file (not stored in SQLite or manifest)
  mcp-manifest.json     # active MCP connection manifest (removed on clean shutdown)
  models/               # optional local TinyASR models (en-es-it-pt.tzf, silero_vad.onnx)
  profiles/             # per-profile native WebView data directories & profile locks
```

To provision the optional local transcription models (`en-es-it-pt.tzf` + `silero_vad.onnx`, ~34 MiB compressed, SHA-256 verified), run `./scripts/fetch-tinyasr-model.sh` (or set `BRWSR_TINYASR_MODEL_PATH` / `BRWSR_TINYASR_VAD_PATH`).

## 5. Code Signing & Notarization

> [!NOTE]
> **Status on local dev builds:** Local builds default to unsigned unless `MACOS_SIGN_IDENTITY` is set. For local testing of Hardened Runtime + entitlements without an Apple Developer ID certificate, use ad-hoc signing (`MACOS_SIGN_IDENTITY="-"`).

### Local Ad-Hoc Signing (Dev Testing Only)

```bash
MACOS_SIGN_IDENTITY="-" ./scripts/package-macos.sh
```

### Distribution Signing & Notarization (`.dmg`)

For distribution outside the local dev machine, perform the following steps with a valid **Developer ID Application** certificate and App Store Connect API key (or `notarytool` keychain profile):

1. **Build, sign, and create a signed `.dmg`:**

   ```bash
   MACOS_SIGN_IDENTITY="Developer ID Application: <Org Name> (<TEAM_ID>)" \
     CREATE_DMG=1 \
     ./scripts/package-macos.sh
   ```

   (`scripts/package-macos.sh` signs `Brwsr.app` with `--options runtime --timestamp --entitlements crates/app/macos/entitlements.plist`, verifies the signature with `codesign --verify --deep --strict`, builds `Brwsr.dmg` with an `Applications` symlink, and signs the `.dmg`.)

2. **Submit `.dmg` to Apple Notary Service and staple:**

   ```bash
   xcrun notarytool submit \
     target/release/bundle/macos/Brwsr.dmg \
     --keychain-profile "<notarytool-profile>" \
     --wait
   xcrun stapler staple target/release/bundle/macos/Brwsr.dmg
   xcrun stapler validate target/release/bundle/macos/Brwsr.dmg
   ```

### CI/CD Release Pipeline (`.github/workflows/release.yml`)

The `macos-arm64` job in `.github/workflows/release.yml` automatically signs and notarizes `brwsr-macos-arm64.dmg` when the following repository secrets are configured (and skips signing/notarization gracefully when absent):

- `MACOS_CERTIFICATE_BASE64`: Base64-encoded `.p12` Developer ID Application certificate.
- `MACOS_CERTIFICATE_PWD`: Password for the `.p12` file.
- `MACOS_SIGN_IDENTITY`: Signing identity string (e.g., `Developer ID Application: <Org Name> (<TEAM_ID>)`).
- `APPLE_API_KEY_BASE64`: Base64-encoded App Store Connect API `.p8` key.
- `APPLE_API_KEY_ID`: App Store Connect API Key ID.
- `APPLE_API_ISSUER_ID`: App Store Connect API Issuer ID.

## 6. Release Checklist Verification (DEVELOPMENT.md §7)

Run the clean-install-from-bundle integration test on macOS after building the bundle:

```bash
./scripts/package-macos.sh
cargo test -p app --test macos_packaging -- --ignored --nocapture
```

| Checklist Item | Status | Notes |
|---|---|---|
| Clean install | **Verified on dev machine** | Tested with isolated clean `HOME` (`~/Library/Application Support/Brwsr`); fresh OS image / VM not tested here |
| MCP endpoint starts automatically | **Verified** | `mcp-manifest.json` published automatically on bundle launch |
| Endpoint binds to loopback | **Verified** | Manifest endpoint is `http://127.0.0.1:<port>/mcp` |
| Token authentication works | **Verified** | Unauthenticated requests return `401 Unauthorized` |
| Origin validation works | **Verified** | Disallowed `Origin` returns `403 Forbidden` |
| Tabs and interactions pass smoke tests | **Verified** | `tabs_open`, `page_wait`, `page_snapshot`, `page_type` (password + text), `page_click`, `tabs_close` |
| Profile survives restart | **Verified** | Profile directory and DB persist across bundle restart |
| Logs contain no secrets or page content | **Verified** | Stdout/stderr asserted free of bearer token, typed password/text, and page content |
| Native runtime prerequisites documented | **Verified** | Documented in §2 and `DEPENDENCIES.md` |
| App shuts down cleanly | **Verified** | `SIGTERM` / window close exits `0` and removes `mcp-manifest.json` |
| Version and protocol compatibility recorded | **Verified** | Recorded in §1 and `Info.plist` |
