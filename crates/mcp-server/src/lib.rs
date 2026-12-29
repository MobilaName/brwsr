//! MCP transport, tools, schemas, authentication.
//!
//! Serves the MCP Streamable HTTP endpoint on `127.0.0.1` using `rmcp`
//! over Axum. Handlers validate arguments, route through typed browser-core
//! commands (never native WebView APIs), map `BrowserError` to structured MCP
//! error codes, and never log secrets.

mod batch_handler;
mod credential_handlers;
mod dialog_handlers;
mod download_handlers;
mod find_handler;
mod handlers;
pub mod manifest;
mod middleware;
pub mod registry;
mod screenshot_handler;
mod skills;
mod transcription_handlers;
mod upload_handlers;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::middleware as axum_middleware;
use axum::Router;
use browser_core::BrowserHandle;
use browser_domain::{BrowserError, RequestLimits, UrlPolicy};
use credentials::CredentialService;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, GetSkillRequestParams, GetSkillResult, Implementation,
    InitializeResult, ListResourcesResult, ListSkillsResult, ListToolsResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ServerCapabilities,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::ErrorData as McpError;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use transcription::TranscriptionHandle;

use crate::middleware::{enforce_transport_security, SecurityState};
pub use manifest::{
    ConnectionManifest, ManifestError, ManifestHandle, TokenStore, DEFAULT_MANIFEST_FILENAME,
    DEFAULT_TOKEN_FILENAME, MANIFEST_APP_NAME, MANIFEST_SCHEMA_VERSION, MANIFEST_TRANSPORT,
};

/// Errors produced when starting or managing the MCP HTTP server.
#[derive(Debug, Error)]
pub enum McpServerError {
    #[error("failed to bind loopback listener: {0}")]
    Bind(#[from] std::io::Error),
    #[error("invalid server configuration: {0}")]
    InvalidConfig(#[from] BrowserError),
}

/// Default maximum MCP HTTP response size in bytes (8 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// Sliding-window rate limit configuration for expensive MCP operations
/// (`page_screenshot`, `page_snapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Maximum number of requests allowed within [`window`](Self::window).
    pub max_requests: usize,
    /// Sliding time window duration.
    pub window: Duration,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            max_requests: 20,
            window: Duration::from_secs(1),
        }
    }
}

/// Configuration for the local MCP Streamable HTTP server.
#[derive(Clone)]
pub struct McpServerConfig {
    /// TCP port to bind on `127.0.0.1`. `0` selects an ephemeral port.
    pub port: u16,
    /// Optional bearer token for authenticating every MCP request. When `None`,
    /// bearer-token authentication is disabled.
    pub bearer_token: Option<String>,
    /// Explicit Origin allowlist. When empty, only loopback `http://` origins
    /// (`127.0.0.1`, `localhost`, `[::1]`) are accepted.
    pub allowed_origins: Vec<String>,
    /// Request body size and timeout bounds.
    pub request_limits: RequestLimits,
    /// Maximum response body size in bytes.
    pub max_response_bytes: usize,
    /// Rate limit applied to `page_screenshot` and `page_snapshot` tool calls.
    pub expensive_op_rate_limit: RateLimitConfig,
    /// URL policy applied to `tabs_open` and `page_navigate`.
    pub url_policy: UrlPolicy,
    /// Optional credential vault service for `credential_*` tools.
    pub credentials: Option<Arc<CredentialService>>,
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerConfig")
            .field("port", &self.port)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("allowed_origins", &self.allowed_origins)
            .field("request_limits", &self.request_limits)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("expensive_op_rate_limit", &self.expensive_op_rate_limit)
            .field("url_policy", &self.url_policy)
            .field(
                "credentials",
                &self.credentials.as_ref().map(|_| "CredentialService"),
            )
            .finish()
    }
}

impl McpServerConfig {
    /// Creates a new configuration binding to an ephemeral loopback port with
    /// the given bearer token.
    #[must_use]
    pub fn new(bearer_token: impl Into<String>) -> Self {
        Self {
            port: 0,
            bearer_token: Some(bearer_token.into()),
            allowed_origins: Vec::new(),
            request_limits: RequestLimits::default_limits(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            expensive_op_rate_limit: RateLimitConfig::default(),
            url_policy: UrlPolicy::default(),
            credentials: None,
        }
    }

    /// Creates a new configuration binding to an ephemeral loopback port
    /// without bearer-token authentication.
    #[must_use]
    pub fn without_auth() -> Self {
        Self {
            port: 0,
            bearer_token: None,
            allowed_origins: Vec::new(),
            request_limits: RequestLimits::default_limits(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            expensive_op_rate_limit: RateLimitConfig::default(),
            url_policy: UrlPolicy::default(),
            credentials: None,
        }
    }
}

/// Running MCP Streamable HTTP server bound to `127.0.0.1`.
pub struct McpServerHandle {
    addr: SocketAddr,
    bearer_token: Arc<RwLock<Option<String>>>,
    manifest: Option<ManifestHandle>,
    cancellation_token: CancellationToken,
    join_handle: JoinHandle<()>,
}

fn validate_bearer_token(token: &str) -> Result<(), McpServerError> {
    if token.trim().is_empty() {
        return Err(McpServerError::InvalidConfig(
            BrowserError::InvalidArgument {
                message: "bearer_token must not be empty".to_owned(),
            },
        ));
    }
    Ok(())
}

impl McpServerHandle {
    /// Binds an Axum + `rmcp` Streamable HTTP server on `127.0.0.1:<port>` without an attached browser handle.
    pub async fn bind_loopback(config: McpServerConfig) -> Result<Self, McpServerError> {
        Self::bind_with_services(config, None, None).await
    }

    /// Binds an Axum + `rmcp` Streamable HTTP server on `127.0.0.1:<port>` backed by `browser`.
    pub async fn bind_with_browser(
        config: McpServerConfig,
        browser: BrowserHandle,
    ) -> Result<Self, McpServerError> {
        Self::bind_with_services(config, Some(browser), None).await
    }

    /// Binds an Axum + `rmcp` Streamable HTTP server on `127.0.0.1:<port>` backed by optional
    /// browser and transcription handles.
    pub async fn bind_with_services(
        config: McpServerConfig,
        browser: Option<BrowserHandle>,
        transcription: Option<TranscriptionHandle>,
    ) -> Result<Self, McpServerError> {
        Self::bind_internal(config, browser, transcription).await
    }

    async fn bind_internal(
        config: McpServerConfig,
        browser: Option<BrowserHandle>,
        transcription: Option<TranscriptionHandle>,
    ) -> Result<Self, McpServerError> {
        if let Some(token) = &config.bearer_token {
            validate_bearer_token(token)?;
        }
        if config.max_response_bytes == 0 {
            return Err(McpServerError::InvalidConfig(
                BrowserError::InvalidArgument {
                    message: "max_response_bytes must be at least 1".to_owned(),
                },
            ));
        }
        if config.expensive_op_rate_limit.max_requests == 0
            || config.expensive_op_rate_limit.window.is_zero()
        {
            return Err(McpServerError::InvalidConfig(
                BrowserError::InvalidArgument {
                    message: "expensive_op_rate_limit must be positive".to_owned(),
                },
            ));
        }

        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.port));
        let listener = TcpListener::bind(bind_addr).await?;
        let addr = listener.local_addr()?;

        let bearer_token = Arc::new(RwLock::new(config.bearer_token.clone()));
        let cancellation_token = CancellationToken::new();
        let router = build_mcp_router(
            cancellation_token.child_token(),
            config,
            Arc::clone(&bearer_token),
            addr.port(),
            browser,
            transcription,
        );
        let shutdown_token = cancellation_token.clone();

        let join_handle = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                shutdown_token.cancelled().await;
            });
            let _ = server.await;
        });

        Ok(Self {
            addr,
            bearer_token,
            manifest: None,
            cancellation_token,
            join_handle,
        })
    }

    /// Attaches a published [`ManifestHandle`] so it is cleaned up on [`shutdown`](Self::shutdown).
    pub fn attach_manifest(&mut self, manifest: ManifestHandle) {
        self.manifest = Some(manifest);
    }

    /// Replaces the active bearer token on the running server, immediately
    /// invalidating the previous token.
    pub fn rotate_token(&self, new_token: impl Into<String>) -> Result<(), McpServerError> {
        let new_token = new_token.into();
        validate_bearer_token(&new_token)?;
        let mut guard = self
            .bearer_token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(new_token);
        Ok(())
    }

    /// Returns the actual bound loopback socket address.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Returns the Streamable HTTP endpoint URL (`http://127.0.0.1:<port>/mcp`).
    #[must_use]
    pub fn endpoint_url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    /// Signals graceful shutdown, waits for the server task to finish, and
    /// removes any attached connection manifest.
    pub async fn shutdown(self) {
        self.shutdown_with_timeout(Duration::MAX).await;
    }

    /// Signals graceful shutdown, waits up to `timeout` for the server task
    /// to finish (aborting it if the timeout elapses), and removes any
    /// attached connection manifest.
    pub async fn shutdown_with_timeout(mut self, timeout: Duration) {
        self.cancellation_token.cancel();
        if timeout == Duration::MAX {
            let _ = (&mut self.join_handle).await;
        } else if tokio::time::timeout(timeout, &mut self.join_handle)
            .await
            .is_err()
        {
            self.join_handle.abort();
            let _ = (&mut self.join_handle).await;
        }
        if let Some(manifest) = self.manifest.take() {
            let _ = manifest.remove();
        }
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.cancellation_token.cancel();
        self.join_handle.abort();
    }
}

fn build_mcp_router(
    cancellation_token: CancellationToken,
    config: McpServerConfig,
    bearer_token: Arc<RwLock<Option<String>>>,
    bound_port: u16,
    browser: Option<BrowserHandle>,
    transcription: Option<TranscriptionHandle>,
) -> Router {
    let mut http_config = StreamableHttpServerConfig::default();
    http_config.cancellation_token = cancellation_token;

    let credentials = config.credentials.clone();
    let handler = BrowserMcpHandler {
        browser,
        transcription,
        credentials,
        url_policy: config.url_policy,
    };
    let session_manager = Arc::new(LocalSessionManager::default());
    let service =
        StreamableHttpService::new(move || Ok(handler.clone()), session_manager, http_config);

    let security_state = SecurityState::new(
        bearer_token,
        config.allowed_origins,
        bound_port,
        config.request_limits.max_body_bytes,
        config.max_response_bytes,
        config.expensive_op_rate_limit,
    );

    Router::new()
        .nest_service("/mcp", service)
        .layer(DefaultBodyLimit::disable())
        .layer(axum_middleware::from_fn_with_state(
            security_state,
            enforce_transport_security,
        ))
}

#[derive(Debug, Clone, Default)]
struct BrowserMcpHandler {
    browser: Option<BrowserHandle>,
    transcription: Option<TranscriptionHandle>,
    credentials: Option<Arc<CredentialService>>,
    url_policy: UrlPolicy,
}

impl ServerHandler for BrowserMcpHandler {
    fn get_info(&self) -> InitializeResult {
        InitializeResult::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_skills()
                .build(),
        )
        .with_server_info(Implementation::new("brwsr", env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(registry::mvp_tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        handlers::dispatch_call_tool(
            self.browser.as_ref(),
            self.transcription.as_ref(),
            self.credentials.as_deref(),
            self.url_policy,
            request,
        )
        .await
    }

    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, McpError> {
        Ok(skills::list_skills())
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, McpError> {
        skills::get_skill(&request.uri)
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(skills::list_resources())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        skills::read_resource(&request.uri).map(Into::into)
    }
}
