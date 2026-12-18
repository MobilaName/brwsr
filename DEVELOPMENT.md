# Development Guide

## 1. Prerequisites

Install:
- Rust stable toolchain;
- Git;
- platform C/C++ build tools;
- native WebView development dependencies for the host OS.

See [DEPENDENCIES.md](DEPENDENCIES.md) for OS-specific prerequisites.

## 2. Initial repository setup

Suggested commands once the workspace is scaffolded:

```bash
rustup update stable
cargo check --workspace
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Do not add build scripts or platform dependencies until the M0 spike proves they are needed.

## 3. Development order

1. Create a minimal Wry window and one WebView.
2. Verify bridge injection and two-way messages.
3. Add a second tab and lifecycle management.
4. Verify profile persistence.
5. Add typed browser-core commands.
6. Add the HTTP MCP server and authentication.
7. Add snapshots and stable element IDs.
8. Add click/type/scroll/wait.
9. Add packaging and CI per OS.

Keep a working vertical slice at every milestone.

## 4. Testing strategy

### Unit tests
- URL validation;
- IDs and revision logic;
- snapshot truncation;
- permission policy;
- MCP argument validation;
- error mapping.

### Integration tests
Use controlled local HTML fixtures:
- basic forms;
- buttons and links;
- dynamically changing DOM;
- single-page application navigation;
- iframe behavior;
- password and payment-like fields;
- large DOM;
- delayed navigation;
- downloads and permission prompts when implemented.

### Platform tests
Run native integration tests on each OS. Do not rely solely on cross-compilation.

Linux must test X11 and Wayland separately. Windows must test with the supported WebView2 Runtime deployment mode. macOS must test supported minimum OS versions.

## 5. CI

Recommended matrix:
- macOS: supported Apple Silicon runner; add Intel only if product support requires it.
- Windows: x64 MSVC.
- Linux: Ubuntu build and integration environment; additional distro smoke tests before release.

CI should run:
- formatting;
- clippy;
- unit tests;
- dependency/license checks;
- build;
- integration tests where GUI runners are available.

## 6. Debugging

In debug builds:
- enable WebView developer tools where supported;
- use structured tracing;
- include platform and WebView runtime versions in diagnostics;
- provide a safe diagnostics export that excludes page content and secrets.

Never enable privileged debug endpoints in release builds.

## 7. Release checklist

- [ ] clean install on a fresh OS image;
- [ ] MCP endpoint starts automatically;
- [ ] endpoint binds to loopback;
- [ ] token authentication works;
- [ ] Origin validation works;
- [ ] tabs and interactions pass smoke tests;
- [ ] profile survives restart;
- [ ] logs contain no secrets or page content;
- [ ] native runtime prerequisites are documented;
- [ ] app shuts down cleanly;
- [ ] version and protocol compatibility are recorded.
