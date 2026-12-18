# References

Technical references consulted while preparing this architecture. Verify APIs and versions again when implementation begins.

- Wry crate documentation: https://docs.rs/wry/latest/wry/
- Wry WebView API: https://docs.rs/wry/latest/wry/struct.WebView.html
- Wry WebViewBuilder API: https://docs.rs/wry/latest/wry/struct.WebViewBuilder.html
- Wry source repository: https://github.com/tauri-apps/wry
- MCP Streamable HTTP transport specification: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports

## Notes

- Wry uses WKWebView on macOS, WebView2 on Windows, and WebKitGTK on Linux.
- Wry exposes script evaluation and initialization scripts, but this does not by itself provide a complete browser automation API.
- Linux requires GTK/WebKitGTK dependencies. X11 and Wayland support depend on the selected windowing/GTK integration and must be tested separately.
- MCP Streamable HTTP security guidance includes loopback binding, Origin validation, and authentication.
