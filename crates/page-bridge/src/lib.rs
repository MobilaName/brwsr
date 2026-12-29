//! Injected JavaScript bridge protocol.
//!
//! Defines the versioned message schema exchanged between the page and the
//! Rust host and ships the injected JS asset. Bridge messages are untrusted
//! input: the bridge is not a security boundary, so Rust re-validates and
//! bounds everything it receives.

pub mod protocol;

/// Embedded v1 JavaScript bridge asset injected into WebViews.
pub const BRIDGE_JS_V1: &str = concat!(
    include_str!("../../../assets/bridge/bridge-v1.js"),
    "\n",
    include_str!("../../../assets/bridge/bridge-v1-read.js"),
    "\n",
    include_str!("../../../assets/bridge/bridge-v1-screenshot.js"),
    "\n",
    include_str!("../../../assets/bridge/bridge-v1-upload.js"),
    "\n",
    include_str!("../../../assets/bridge/bridge-v1-interactions.js"),
);

/// Default maximum number of elements tracked in the JS bridge registry.
pub const DEFAULT_MAX_REGISTRY_SIZE: usize = 2_000;

pub use protocol::{
    ActionOutcome, AnnotatedElementRect, BridgeError, BridgeErrorCode, BridgeEvent,
    BridgeEventKind, BridgeMessage, BridgeOp, BridgePayload, BridgeProtocolError, BridgeRequest,
    BridgeResponse, BridgeResult, BridgeUploadFile, BridgeWaitCondition, ClickRequest, DragRequest,
    ElementRect, HoverRequest, KeyModifier, PressKeyRequest, RawBridgeElement, RawReadResult,
    RawSnapshot, ReadRequest, ScreenshotMetrics, ScreenshotMetricsRequest, ScrollDirection,
    ScrollRequest, SelectRequest, SnapshotRequest, TypeRequest, UploadFileRequest, WaitRequest,
    BRIDGE_PROTOCOL_VERSION, DEFAULT_NETWORK_IDLE_MS, DEFAULT_READ_MAX_CHARS, MAX_DRAG_DELTA,
    MAX_NETWORK_IDLE_MS, MAX_READ_MAX_CHARS, MAX_WAIT_TEXT_LEN, MAX_WAIT_TIMEOUT_MS,
    MAX_WAIT_URL_PATTERN_LEN, MIN_NETWORK_IDLE_MS, MIN_READ_MAX_CHARS,
};
