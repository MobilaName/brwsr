//! Security and resource-limit middleware for the local MCP HTTP endpoint.
//!
//! Enforces:
//! - Bearer-token authentication using constant-time comparison.
//! - `Origin` header validation (no missing/invalid origins, no wildcard CORS).
//! - `Host` header validation against loopback hosts.
//! - Request body and response size limits.
//! - Per-tool rate limiting on expensive operations (`page_screenshot`, `page_snapshot`).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use browser_domain::BrowserError;
use bytes::Bytes;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde_json::{json, Value};

use crate::RateLimitConfig;

/// Sliding-window rate limiter for expensive MCP tools.
struct ToolRateLimiter {
    config: RateLimitConfig,
    buckets: Mutex<HashMap<&'static str, VecDeque<Instant>>>,
}

impl ToolRateLimiter {
    fn new(config: RateLimitConfig) -> Self {
        Self {
            config,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn check_and_record(&self, tool_name: &str) -> Result<(), BrowserError> {
        let key = match tool_name {
            "page_screenshot" => "page_screenshot",
            "page_snapshot" => "page_snapshot",
            _ => return Ok(()),
        };

        let now = Instant::now();
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deque = guard.entry(key).or_default();
        while let Some(&front) = deque.front() {
            if now.duration_since(front) >= self.config.window {
                deque.pop_front();
            } else {
                break;
            }
        }
        if deque.len() >= self.config.max_requests {
            return Err(BrowserError::ResourceLimit {
                limit: format!("rate_limit:{key}"),
            });
        }
        deque.push_back(now);
        Ok(())
    }
}

/// Shared security state evaluated by the MCP transport middleware.
#[derive(Clone)]
pub(crate) struct SecurityState {
    bearer_token: Arc<RwLock<Option<String>>>,
    allowed_origins: Arc<[String]>,
    bound_port: u16,
    max_body_bytes: usize,
    max_response_bytes: usize,
    rate_limiter: Arc<ToolRateLimiter>,
}

impl SecurityState {
    /// Creates a new [`SecurityState`] from a shared optional bearer token and policy.
    pub(crate) fn new(
        bearer_token: Arc<RwLock<Option<String>>>,
        allowed_origins: Vec<String>,
        bound_port: u16,
        max_body_bytes: usize,
        max_response_bytes: usize,
        rate_limit: RateLimitConfig,
    ) -> Self {
        Self {
            bearer_token,
            allowed_origins: Arc::from(allowed_origins),
            bound_port,
            max_body_bytes,
            max_response_bytes,
            rate_limiter: Arc::new(ToolRateLimiter::new(rate_limit)),
        }
    }
}

/// Constant-time byte-slice comparison to avoid timing side channels on tokens.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

/// Converts a [`BrowserError`] into a structured JSON-RPC 2.0 error response.
pub(crate) fn mcp_error_response(status: StatusCode, error: BrowserError) -> Response {
    let body = json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": {
            "code": -32000,
            "message": error.to_string(),
            "data": {
                "code": error.error_code(),
            }
        }
    });
    (status, Json(body)).into_response()
}

/// Parses a loopback authority (`host` or `host:port`) and returns the optional port.
fn parse_loopback_authority(authority: &str) -> Option<Option<u16>> {
    if authority.is_empty() || authority.contains(['/', '?', '#', '@', ' ', '\t']) {
        return None;
    }

    let (host, port_str) = if let Some(rest) = authority.strip_prefix("[::1]") {
        if rest.is_empty() {
            ("[::1]", None)
        } else {
            let port = rest.strip_prefix(':')?;
            ("[::1]", Some(port))
        }
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };

    let is_loopback_host =
        host == "127.0.0.1" || host == "[::1]" || host.eq_ignore_ascii_case("localhost");
    if !is_loopback_host {
        return None;
    }

    match port_str {
        Some(p) => {
            let port: u16 = p.parse().ok()?;
            if port == 0 {
                return None;
            }
            Some(Some(port))
        }
        None => Some(None),
    }
}

fn validate_origin(
    header_val: Option<&HeaderValue>,
    allowed_origins: &[String],
) -> Result<(), BrowserError> {
    // Non-browser MCP clients (CLI, desktop apps, curl) do not send an Origin
    // header; only validate Origin when a client/browser includes one.
    let Some(val) = header_val else {
        return Ok(());
    };
    let Ok(origin) = val.to_str() else {
        return Err(BrowserError::OriginRejected {
            origin: "invalid".to_owned(),
        });
    };

    if !allowed_origins.is_empty() {
        return if allowed_origins.iter().any(|allowed| allowed == origin) {
            Ok(())
        } else {
            Err(BrowserError::OriginRejected {
                origin: origin.to_owned(),
            })
        };
    }

    let Some(authority) = origin.strip_prefix("http://") else {
        return Err(BrowserError::OriginRejected {
            origin: origin.to_owned(),
        });
    };

    if parse_loopback_authority(authority).is_some() {
        Ok(())
    } else {
        Err(BrowserError::OriginRejected {
            origin: origin.to_owned(),
        })
    }
}

fn validate_host(header_val: Option<&HeaderValue>, bound_port: u16) -> Result<(), BrowserError> {
    let Some(val) = header_val else {
        return Err(BrowserError::OriginRejected {
            origin: "missing-host".to_owned(),
        });
    };
    let Ok(host) = val.to_str() else {
        return Err(BrowserError::OriginRejected {
            origin: "invalid-host".to_owned(),
        });
    };

    match parse_loopback_authority(host) {
        Some(Some(port)) if port == bound_port => Ok(()),
        Some(None) => Ok(()),
        _ => Err(BrowserError::OriginRejected {
            origin: host.to_owned(),
        }),
    }
}

fn content_length_exceeds(headers: &axum::http::HeaderMap, max_bytes: usize) -> bool {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|len| len > max_bytes)
}

async fn collect_bounded_body(
    body: Body,
    max_bytes: usize,
    limit_name: &str,
    exceeded_status: StatusCode,
) -> Result<Bytes, Response> {
    match Limited::new(body, max_bytes).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(err) => {
            if err.is::<LengthLimitError>() {
                Err(mcp_error_response(
                    exceeded_status,
                    BrowserError::ResourceLimit {
                        limit: limit_name.to_owned(),
                    },
                ))
            } else {
                Err(mcp_error_response(
                    StatusCode::BAD_REQUEST,
                    BrowserError::InvalidArgument {
                        message: "malformed HTTP body".to_owned(),
                    },
                ))
            }
        }
    }
}

fn tool_name_from_rpc_item(item: &Value) -> Option<String> {
    if item.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    item.get("params")?.get("name")?.as_str().map(str::to_owned)
}

fn extract_rate_limited_tools(body: &[u8]) -> Vec<String> {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    match val {
        Value::Array(items) => items.iter().filter_map(tool_name_from_rpc_item).collect(),
        other => tool_name_from_rpc_item(&other).into_iter().collect(),
    }
}

fn authenticate_bearer(
    headers: &axum::http::HeaderMap,
    expected_token: &str,
) -> Result<(), BrowserError> {
    let Some(auth_header) = headers.get(header::AUTHORIZATION) else {
        return Err(BrowserError::Unauthorized);
    };
    let Ok(auth_str) = auth_header.to_str() else {
        return Err(BrowserError::Unauthorized);
    };
    let Some(presented_token) = auth_str.strip_prefix("Bearer ") else {
        return Err(BrowserError::Unauthorized);
    };
    if constant_time_eq(presented_token.as_bytes(), expected_token.as_bytes()) {
        Ok(())
    } else {
        Err(BrowserError::Unauthorized)
    }
}

/// Middleware enforcing bearer-token authentication, Origin validation, Host
/// checks, rate limiting, and request/response size limits on `/mcp`.
pub(crate) async fn enforce_transport_security(
    State(state): State<SecurityState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let auth_result = {
        let expected_token = state
            .bearer_token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match expected_token.as_deref() {
            Some(token) => authenticate_bearer(req.headers(), token),
            None => Ok(()),
        }
    };
    if let Err(err) = auth_result {
        return mcp_error_response(StatusCode::UNAUTHORIZED, err);
    }

    if let Err(err) = validate_origin(req.headers().get(header::ORIGIN), &state.allowed_origins) {
        return mcp_error_response(StatusCode::FORBIDDEN, err);
    }

    if let Err(err) = validate_host(req.headers().get(header::HOST), state.bound_port) {
        return mcp_error_response(StatusCode::FORBIDDEN, err);
    }

    if content_length_exceeds(req.headers(), state.max_body_bytes) {
        return mcp_error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            BrowserError::ResourceLimit {
                limit: "max_body_bytes".to_owned(),
            },
        );
    }

    let is_post = req.method() == Method::POST;
    let (parts, body) = req.into_parts();
    let req_bytes = match collect_bounded_body(
        body,
        state.max_body_bytes,
        "max_body_bytes",
        StatusCode::PAYLOAD_TOO_LARGE,
    )
    .await
    {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    if is_post {
        for tool_name in extract_rate_limited_tools(&req_bytes) {
            if let Err(err) = state.rate_limiter.check_and_record(&tool_name) {
                return mcp_error_response(StatusCode::TOO_MANY_REQUESTS, err);
            }
        }
    }

    let req = Request::from_parts(parts, Body::from(req_bytes));
    let resp = next.run(req).await;

    if content_length_exceeds(resp.headers(), state.max_response_bytes) {
        return mcp_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            BrowserError::ResourceLimit {
                limit: "max_response_bytes".to_owned(),
            },
        );
    }

    if !is_post {
        return resp;
    }

    let (mut resp_parts, resp_body) = resp.into_parts();
    match collect_bounded_body(
        resp_body,
        state.max_response_bytes,
        "max_response_bytes",
        StatusCode::INTERNAL_SERVER_ERROR,
    )
    .await
    {
        Ok(bytes) => {
            resp_parts.headers.remove(header::CONTENT_LENGTH);
            Response::from_parts(resp_parts, Body::from(bytes))
        }
        Err(err_resp) => err_resp,
    }
}
