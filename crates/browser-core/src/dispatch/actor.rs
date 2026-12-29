use std::time::Duration;

use browser_domain::{
    BrowserError, DialogResponse, DownloadId, DownloadInfo, EngineCapabilities, TabId,
};
use browser_engine::{
    BrowserEngine, EngineInfo, NavigationOutcome, ScreenshotData, ScreenshotOptions, SelectRequest,
    TabState, WindowSize,
};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::event_bus::EventBus;
use crate::tab_manager::DEFAULT_TAB_QUEUE_CAPACITY;

use super::BrowserHandle;

/// Default bounded capacity of the engine command channel.
pub const DEFAULT_ENGINE_CHANNEL_CAPACITY: usize = 64;

/// Default timeout for [`BrowserHandle::send_and_wait`].
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Typed command sent from [`BrowserHandle`] to [`EngineActor`].
#[derive(Debug)]
pub enum EngineCommand {
    /// Query supported engine capabilities.
    Capabilities,
    /// Query engine name and version metadata.
    EngineInfo,
    /// Create a new tab, optionally navigating to `initial_url`.
    CreateTab {
        /// Optional initial URL to load.
        initial_url: Option<String>,
    },
    /// Close an existing tab.
    CloseTab {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// Focus an existing tab.
    FocusTab {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// List all open tabs.
    ListTabs,
    /// Navigate `tab_id` to `url`.
    Navigate {
        /// Target tab identifier.
        tab_id: TabId,
        /// Destination URL.
        url: String,
    },
    /// Reload the current document in `tab_id`.
    Reload {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// Navigate backward in `tab_id`'s history.
    GoBack {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// Navigate forward in `tab_id`'s history.
    GoForward {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// Query current tab state from the engine.
    TabState {
        /// Target tab identifier.
        tab_id: TabId,
    },
    /// Evaluate a restricted bridge request inside `tab_id`.
    EvalBridge {
        /// Target tab identifier.
        tab_id: TabId,
        /// Bridge request payload.
        request: BridgeRequest,
    },
    /// Capture a raw DOM/accessibility snapshot from `tab_id`.
    CaptureSnapshot {
        /// Target tab identifier.
        tab_id: TabId,
        /// Snapshot options.
        options: SnapshotRequest,
    },
    /// Extract main readable content and tables as bounded Markdown from `tab_id`.
    ReadPage {
        /// Target tab identifier.
        tab_id: TabId,
        /// Read options.
        options: ReadRequest,
    },
    /// Click an element identified by its bridge-local ID.
    Click {
        /// Target tab identifier.
        tab_id: TabId,
        /// Bridge-local element ID.
        element_id: String,
    },
    /// Hover over an element identified by its bridge-local ID.
    Hover {
        /// Target tab identifier.
        tab_id: TabId,
        /// Bridge-local element ID.
        element_id: String,
    },
    /// Drag an element onto another element or by a bounded pixel offset.
    Drag {
        /// Target tab identifier.
        tab_id: TabId,
        /// Drag parameters.
        request: DragRequest,
    },
    /// Type text into an element identified by its bridge-local ID.
    TypeText {
        /// Target tab identifier.
        tab_id: TabId,
        /// Typing parameters.
        request: TypeRequest,
    },
    /// Press a key or modifier chord on the focused element or a specified element.
    PressKey {
        /// Target tab identifier.
        tab_id: TabId,
        /// Key press parameters.
        request: PressKeyRequest,
    },
    /// Scroll the viewport or a scrollable container in `tab_id`.
    Scroll {
        /// Target tab identifier.
        tab_id: TabId,
        /// Scroll parameters.
        request: ScrollRequest,
    },
    /// Select an option in a `<select>` or listbox element.
    Select {
        /// Target tab identifier.
        tab_id: TabId,
        /// Selection parameters.
        request: SelectRequest,
    },
    /// Wait for a page condition up to a bounded timeout.
    Wait {
        /// Target tab identifier.
        tab_id: TabId,
        /// Wait parameters.
        request: WaitRequest,
    },
    /// Capture a bounded screenshot of `tab_id`.
    CaptureScreenshot {
        /// Target tab identifier.
        tab_id: TabId,
        /// Screenshot options.
        options: ScreenshotOptions,
    },
    /// Resize the host browser window to the requested logical dimensions.
    ResizeWindow {
        /// Requested width in logical pixels.
        width: u32,
        /// Requested height in logical pixels.
        height: u32,
    },
    /// Resolve an active native JavaScript dialog on `tab_id`.
    RespondDialog {
        /// Target tab identifier.
        tab_id: TabId,
        /// Dialog resolution action and optional prompt input.
        response: DialogResponse,
    },
    /// List recent managed downloads tracked by the engine.
    ListDownloads,
    /// Cancel an active managed download.
    CancelDownload {
        /// Target download identifier.
        download_id: DownloadId,
    },
    /// Attach one or more host-authorized local files to an `<input type="file">` element.
    UploadFiles {
        /// Target tab identifier.
        tab_id: TabId,
        /// Bridge-local element ID.
        element_id: String,
        /// Requested local file paths (validated by engine upload policy).
        paths: Vec<String>,
    },
}

/// Typed reply returned by [`EngineActor`] to [`BrowserHandle`].
#[derive(Debug)]
pub enum EngineReply {
    /// Empty acknowledgement.
    Unit,
    /// Engine capability set.
    Capabilities(EngineCapabilities),
    /// Engine name and version metadata.
    EngineInfo(EngineInfo),
    /// Single tab state.
    TabState(TabState),
    /// List of tab states.
    TabList(Vec<TabState>),
    /// Navigation outcome.
    Navigation(NavigationOutcome),
    /// Bridge evaluation response.
    Bridge(BridgeResponse),
    /// Raw snapshot payload.
    Snapshot(RawSnapshot),
    /// Raw readable Markdown payload.
    Read(RawReadResult),
    /// Interaction outcome.
    Action(ActionOutcome),
    /// Encoded screenshot data.
    Screenshot(ScreenshotData),
    /// Logical window dimensions after resize.
    WindowSize(WindowSize),
    /// List of recent managed downloads.
    Downloads(Vec<DownloadInfo>),
    /// Single managed download state.
    Download(DownloadInfo),
}

/// Bounded channel message pairing an [`EngineCommand`] with a oneshot reply channel.
#[derive(Debug)]
pub struct EngineEnvelope {
    /// Command to execute on the engine.
    pub command: EngineCommand,
    /// Reply channel for the command result.
    pub reply: oneshot::Sender<Result<EngineReply, BrowserError>>,
}

impl EngineEnvelope {
    /// Executes the command against `engine` and sends the result on the reply channel.
    pub fn execute<E: BrowserEngine>(self, engine: &mut E) {
        let result = dispatch_to_engine(engine, self.command);
        let _ = self.reply.send(result);
    }
}

fn dispatch_to_engine<E: BrowserEngine>(
    engine: &mut E,
    command: EngineCommand,
) -> Result<EngineReply, BrowserError> {
    match command {
        EngineCommand::Capabilities => Ok(EngineReply::Capabilities(engine.capabilities())),
        EngineCommand::EngineInfo => Ok(EngineReply::EngineInfo(engine.engine_info())),
        EngineCommand::CreateTab { initial_url } => engine
            .create_tab(initial_url.as_deref())
            .map(EngineReply::TabState),
        EngineCommand::CloseTab { tab_id } => engine.close_tab(tab_id).map(|()| EngineReply::Unit),
        EngineCommand::FocusTab { tab_id } => engine.focus_tab(tab_id).map(|()| EngineReply::Unit),
        EngineCommand::ListTabs => engine.list_tabs().map(EngineReply::TabList),
        EngineCommand::Navigate { tab_id, url } => {
            engine.navigate(tab_id, &url).map(EngineReply::Navigation)
        }
        EngineCommand::Reload { tab_id } => engine.reload(tab_id).map(EngineReply::Navigation),
        EngineCommand::GoBack { tab_id } => engine.go_back(tab_id).map(EngineReply::Navigation),
        EngineCommand::GoForward { tab_id } => {
            engine.go_forward(tab_id).map(EngineReply::Navigation)
        }
        EngineCommand::TabState { tab_id } => engine.tab_state(tab_id).map(EngineReply::TabState),
        EngineCommand::EvalBridge { tab_id, request } => engine
            .eval_bridge(tab_id, &request)
            .map(EngineReply::Bridge),
        EngineCommand::CaptureSnapshot { tab_id, options } => engine
            .capture_snapshot(tab_id, &options)
            .map(EngineReply::Snapshot),
        EngineCommand::ReadPage { tab_id, options } => {
            engine.read_page(tab_id, &options).map(EngineReply::Read)
        }
        EngineCommand::Click { tab_id, element_id } => {
            engine.click(tab_id, &element_id).map(EngineReply::Action)
        }
        EngineCommand::Hover { tab_id, element_id } => {
            engine.hover(tab_id, &element_id).map(EngineReply::Action)
        }
        EngineCommand::Drag { tab_id, request } => {
            engine.drag(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::TypeText { tab_id, request } => {
            engine.type_text(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::PressKey { tab_id, request } => {
            engine.press_key(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::Scroll { tab_id, request } => {
            engine.scroll(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::Select { tab_id, request } => {
            engine.select(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::Wait { tab_id, request } => {
            engine.wait(tab_id, &request).map(EngineReply::Action)
        }
        EngineCommand::CaptureScreenshot { tab_id, options } => engine
            .capture_screenshot(tab_id, &options)
            .map(EngineReply::Screenshot),
        EngineCommand::ResizeWindow { width, height } => engine
            .resize_window(width, height)
            .map(EngineReply::WindowSize),
        EngineCommand::RespondDialog { tab_id, response } => engine
            .respond_dialog(tab_id, &response)
            .map(|()| EngineReply::Unit),
        EngineCommand::ListDownloads => engine.list_downloads().map(EngineReply::Downloads),
        EngineCommand::CancelDownload { download_id } => engine
            .cancel_download(download_id)
            .map(EngineReply::Download),
        EngineCommand::UploadFiles {
            tab_id,
            element_id,
            paths,
        } => engine
            .upload_files(tab_id, &element_id, &paths)
            .map(EngineReply::Action),
    }
}

/// Owns a [`BrowserEngine`] instance and processes [`EngineEnvelope`] commands sequentially.
pub struct EngineActor<E: BrowserEngine> {
    engine: E,
    receiver: mpsc::Receiver<EngineEnvelope>,
}

impl<E: BrowserEngine> EngineActor<E> {
    /// Creates an [`EngineActor`] and its paired [`BrowserHandle`] with default timeout and event bus.
    pub fn new(engine: E, channel_capacity: usize) -> Result<(BrowserHandle, Self), BrowserError> {
        Self::with_config(
            engine,
            channel_capacity,
            DEFAULT_TAB_QUEUE_CAPACITY,
            DEFAULT_COMMAND_TIMEOUT,
            EventBus::default(),
        )
    }

    /// Creates an [`EngineActor`] and [`BrowserHandle`] with explicit channel, queue, timeout, and event bus settings.
    pub fn with_config(
        engine: E,
        channel_capacity: usize,
        queue_capacity: usize,
        command_timeout: Duration,
        event_bus: EventBus,
    ) -> Result<(BrowserHandle, Self), BrowserError> {
        if channel_capacity == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "engine channel capacity must be greater than zero".to_owned(),
            });
        }
        let (sender, receiver) = mpsc::channel(channel_capacity);
        let handle = BrowserHandle::new(sender, queue_capacity, command_timeout, event_bus)?;
        Ok((handle, Self { engine, receiver }))
    }

    /// Runs the actor loop asynchronously until all [`BrowserHandle`] senders are dropped.
    pub async fn run(mut self) {
        while let Some(envelope) = self.receiver.recv().await {
            envelope.execute(&mut self.engine);
        }
    }

    /// Runs the actor loop synchronously on the current thread until all senders are dropped.
    pub fn run_blocking(mut self) {
        while let Some(envelope) = self.receiver.blocking_recv() {
            envelope.execute(&mut self.engine);
        }
    }
}

impl<E: BrowserEngine + 'static> EngineActor<E> {
    /// Spawns a dedicated OS thread that constructs `E` and runs the actor loop.
    ///
    /// Because `make_engine` executes on the owning engine thread, `E` does not
    /// need to implement `Send`.
    pub fn spawn_thread<F>(
        channel_capacity: usize,
        make_engine: F,
    ) -> Result<(BrowserHandle, std::thread::JoinHandle<()>), BrowserError>
    where
        F: FnOnce() -> E + Send + 'static,
    {
        Self::spawn_thread_with_config(
            channel_capacity,
            DEFAULT_TAB_QUEUE_CAPACITY,
            DEFAULT_COMMAND_TIMEOUT,
            EventBus::default(),
            make_engine,
        )
    }

    /// Spawns a dedicated OS thread with explicit channel, queue, timeout, and event bus settings.
    pub fn spawn_thread_with_config<F>(
        channel_capacity: usize,
        queue_capacity: usize,
        command_timeout: Duration,
        event_bus: EventBus,
        make_engine: F,
    ) -> Result<(BrowserHandle, std::thread::JoinHandle<()>), BrowserError>
    where
        F: FnOnce() -> E + Send + 'static,
    {
        if channel_capacity == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "engine channel capacity must be greater than zero".to_owned(),
            });
        }
        let (sender, receiver) = mpsc::channel(channel_capacity);
        let handle = BrowserHandle::new(sender, queue_capacity, command_timeout, event_bus)?;
        let join = std::thread::Builder::new()
            .name("browser-engine".to_owned())
            .spawn(move || {
                let engine = make_engine();
                EngineActor { engine, receiver }.run_blocking();
            })
            .map_err(|_| BrowserError::EngineError {
                detail: "failed to spawn engine thread".to_owned(),
            })?;
        Ok((handle, join))
    }
}

impl<E: BrowserEngine + Send + 'static> EngineActor<E> {
    /// Spawns the actor loop onto the current Tokio runtime.
    pub fn spawn(self) -> JoinHandle<()> {
        tokio::spawn(self.run())
    }
}
