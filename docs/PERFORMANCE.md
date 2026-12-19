# Performance Baselines (macOS)

Measured performance baselines for **Agent Browser** on the macOS development host. All numbers below are **observed measurements** from running the `--release` build; no targets or projections are invented.

Linux and Windows baselines are **not measured** (no host hardware/runtime verification on this machine; see [PLATFORMS.md](PLATFORMS.md)).

## Environment

| Property | Value |
|---|---|
| OS | macOS 27.3 (Build `26C62`) |
| CPU | Apple M3 (8 cores) |
| Memory | 24 GiB (`25,769,803,776` bytes) |
| Rust Toolchain | `rustc 1.99.1` (`58cf8f9c3 2026-10-13`) |
| Build Profile | `--release` (`optimized`) |
| Windowing / WebView | `tao 0.38.0` + `wry 0.58.2` (`WKWebView`, WebKit `22626`) |
| Harness | [`crates/app/examples/perf_baseline.rs`](../crates/app/examples/perf_baseline.rs) |

## Reproducibility

```bash
cargo build --release -p app
cargo run --release -p app --example perf_baseline
```

## Measured Baselines

### 1. Cold Start to MCP-Ready

Measured over `n = 5` fresh spawns of `target/release/app` with an isolated `HOME` directory (fresh SQLite DB, profile directory, bearer token, and connection manifest):

| Metric | Min | Median | p95 | Max |
|---|---|---|---|---|
| Process spawn → manifest published (`mcp-manifest.json`) | `244.92 ms` | `253.38 ms` | `615.11 ms` | `615.11 ms` |
| Process spawn → MCP `initialize` + `notifications/initialized` HTTP 200 | `247.35 ms` | `255.27 ms` | `617.23 ms` | `617.23 ms` |

*Note:* Run 0 (`615.11 ms` / `617.23 ms`) reflects cold OS/dyld page cache; runs 1–4 settled between `244.92 ms` and `278.76 ms`.

### 2. Idle RSS

Measured `250 ms` after MCP-ready across the `n = 5` cold-start runs using `ps -axo pid,ppid,rss,comm`. Because `WKWebView` runs out-of-process XPC services, newly spawned `com.apple.WebKit.*` processes (not present before launch) are tracked separately from the host `app` process:

| Component | Process Count | Range (KiB) | Median (KiB / MiB) |
|---|---|---|---|
| Host `app` process | 1 | `92,944 – 101,200` | `93,056 KiB` (`90.9 MiB`) |
| New WebKit XPC processes (`2× WebContent`, `1× Networking`, `1× GPU`) | 4 | `94,720 – 109,936` | `95,056 KiB` (`92.8 MiB`) |
| **Combined idle footprint** | **5** | — | **`188,112 KiB` (`183.7 MiB`)** |

*Note:* Two `WebContent` processes are present at idle because the desktop shell uses one `WKWebView` for the browser chrome UI and one `WKWebView` for the initial tab.

### 3. Per-Tab RSS

Measured inside the release shell (`1024×768`) by opening additional tabs to the local `/form` fixture (`tabs_open` + `page_wait(dom_ready)` + `250 ms` settle):

| State | Host `app` RSS | WebKit Total RSS | `WebContent` Count | `WebContent` RSS | Δ WebKit Total vs Previous |
|---|---|---|---|---|---|
| Baseline (0 extra tabs) | `95,264 KiB` (`93.0 MiB`) | `110,288 KiB` (`107.7 MiB`) | 2 | `67,936 KiB` | — |
| `+1` tab (`/form`) | `97,984 KiB` (`95.7 MiB`) | `148,944 KiB` (`145.5 MiB`) | 3 | `100,208 KiB` | `+38,656 KiB` (`+37.7 MiB`) |
| `+2` tabs (`/form`) | `98,320 KiB` (`96.0 MiB`) | `181,584 KiB` (`177.3 MiB`) | 4 | `131,776 KiB` | `+32,640 KiB` (`+31.9 MiB`) |
| `+3` tabs (`/form`) | `98,800 KiB` (`96.5 MiB`) | `213,504 KiB` (`208.5 MiB`) | 5 | `163,264 KiB` | `+31,920 KiB` (`+31.2 MiB`) |

Each additional tab spawns a dedicated `com.apple.WebKit.WebContent` process adding **`~31–32 MiB`** of `WebContent` RSS (and `~0.3–2.7 MiB` in the host process).

### 4. MCP Operation Latencies (End-to-End over Localhost HTTP)

Every operation below was measured end-to-end from the HTTP client (`POST /mcp` -> bearer auth & Origin middleware -> `browser-core` -> `WryEngine` -> `WKWebView` / JS bridge -> JSON-RPC response) after `1` warmup call, across `n = 10` measured iterations (`70 ms` spacing between rate-limited `page_snapshot` / `page_screenshot` calls):

| Operation | Fixture / Scope | Min | Median | p95 | Max |
|---|---|---|---|---|---|
| `page_snapshot` (100 nodes) | `/large?count=100`, `max_elements=100` (100 returned) | `1.71 ms` | `5.51 ms` | `6.38 ms` | `6.38 ms` |
| `page_snapshot` (500 nodes) | `/large?count=500`, `max_elements=500` (500 returned) | `7.23 ms` | `11.08 ms` | `13.52 ms` | `13.52 ms` |
| `page_snapshot` (2000 nodes) | `/large?count=2000`, `max_elements=2000` (2000 returned) | `15.55 ms` | `20.75 ms` | `25.77 ms` | `25.77 ms` |
| `page_type` | `/form` (`#name` input) | `0.21 ms` | `0.30 ms` | `4.92 ms` | `4.92 ms` |
| `page_click` | `/form` (`Submit Order` button) | `0.29 ms` | `0.33 ms` | `0.39 ms` | `0.39 ms` |
| `page_screenshot` (PNG) | `/form` (`1024×768` window, `130,724` B base64) | `27.45 ms` | `31.68 ms` | `33.88 ms` | `33.88 ms` |

## Methodology Notes

1. **Process attribution on macOS:** `com.apple.WebKit.*` XPC processes are parented to `launchd` (`PPID = 1`), not the `app` PID. The harness snapshots all `ps` rows immediately before launching `app` and attributes only newly appearing `com.apple.WebKit.{WebContent,Networking,GPU}` PIDs to the run.
2. **Fixture server:** All page loads, DOM snapshots, interactions, and screenshots ran against an in-process localhost HTTP fixture server (`127.0.0.1:0`) so external network latency is excluded.
3. **Interactive action timing:** `page_type` and `page_click` measure the full MCP round-trip until the bridge reports completion; they do not include external navigation waits.
4. **Rate-limit spacing:** `mcp-server` enforces a sliding-window rate limit of `20 req/s` on `page_snapshot` and `page_screenshot`. The `70 ms` inter-iteration sleep avoids triggering `RESOURCE_LIMIT` without altering per-request latency.
