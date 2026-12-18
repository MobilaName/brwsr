//! MCP transport, tools, schemas, authentication.
//!
//! Serves the MCP Streamable HTTP endpoint on `127.0.0.1` with bearer-token
//! auth and Origin validation. Handlers validate arguments, route through
//! typed browser-core commands (never native WebView APIs), map `BrowserError`
//! to structured MCP error codes, and never log secrets.
