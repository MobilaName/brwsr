//! Bounded event bus for tab, navigation, and state lifecycle events.

use std::sync::{Arc, Mutex, PoisonError};

use browser_domain::{BrowserError, DialogInfo, DocumentRevision, DownloadInfo, TabId};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

/// Default per-subscriber queue capacity for [`EventBus`].
pub const DEFAULT_EVENT_BUS_CAPACITY: usize = 256;

/// Observable lifecycle events emitted by `browser-core`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BrowserEvent {
    /// A new tab was created.
    TabCreated {
        /// Identifier of the created tab.
        tab_id: TabId,
        /// Initial URL loaded in the tab.
        url: String,
        /// Initial document revision.
        revision: DocumentRevision,
    },
    /// An existing tab was closed.
    TabClosed {
        /// Identifier of the closed tab.
        tab_id: TabId,
    },
    /// Focus switched to `tab_id`.
    TabFocused {
        /// Identifier of the newly active tab.
        tab_id: TabId,
    },
    /// A navigation started and incremented the tab's document revision.
    NavigationStarted {
        /// Identifier of the navigating tab.
        tab_id: TabId,
        /// Target URL for the navigation.
        url: String,
        /// New document revision assigned on navigation start.
        revision: DocumentRevision,
    },
    /// A navigation completed successfully.
    NavigationCompleted {
        /// Identifier of the navigated tab.
        tab_id: TabId,
        /// Final URL after navigation.
        url: String,
        /// Resulting document title.
        title: String,
        /// Current document revision.
        revision: DocumentRevision,
    },
    /// A navigation failed after starting.
    NavigationFailed {
        /// Identifier of the tab whose navigation failed.
        tab_id: TabId,
        /// Document revision associated with the failed navigation attempt.
        revision: DocumentRevision,
        /// Stable MCP error code describing the failure (never raw details).
        error_code: String,
    },
    /// A native JavaScript dialog (`alert`, `confirm`, `prompt`, `beforeunload`)
    /// opened on `tab_id` and is awaiting resolution.
    DialogOpened {
        /// Identifier of the tab that opened the dialog.
        tab_id: TabId,
        /// Bounded metadata describing the pending dialog.
        dialog: DialogInfo,
    },
    /// A managed browser download started, progressed, completed, failed, or was cancelled.
    DownloadUpdated {
        /// Current metadata and progress snapshot of the download.
        download: DownloadInfo,
    },
}

/// Bounded fan-out event bus.
///
/// Each subscriber receives a bounded [`mpsc::Receiver<BrowserEvent>`] of
/// fixed `capacity`. Attempting to emit when any active subscriber's queue is
/// full fails immediately with [`BrowserError::ResourceLimit`] rather than
/// growing unboundedly or blocking the caller.
#[derive(Clone, Debug)]
pub struct EventBus {
    capacity: usize,
    subscribers: Arc<Mutex<Vec<mpsc::Sender<BrowserEvent>>>>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_EVENT_BUS_CAPACITY,
            subscribers: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl EventBus {
    /// Creates a new [`EventBus`] with the given per-subscriber capacity.
    pub fn new(capacity: usize) -> Result<Self, BrowserError> {
        if capacity == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "event bus capacity must be greater than zero".to_owned(),
            });
        }
        Ok(Self {
            capacity,
            subscribers: Arc::new(Mutex::new(Vec::new())),
        })
    }

    /// Returns the configured per-subscriber queue capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Subscribes a new bounded receiver to future events.
    pub fn subscribe(&self) -> mpsc::Receiver<BrowserEvent> {
        let (tx, rx) = mpsc::channel(self.capacity);
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.retain(|s| !s.is_closed());
        subscribers.push(tx);
        rx
    }

    /// Emits `event` to all active subscribers without blocking.
    ///
    /// Closed subscribers are pruned automatically. If any active subscriber's
    /// bounded queue is full, returns [`BrowserError::ResourceLimit`].
    pub fn emit(&self, event: BrowserEvent) -> Result<(), BrowserError> {
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.retain(|s| !s.is_closed());

        let mut overflowed = false;
        let mut disconnected = false;

        for sender in subscribers.iter() {
            match sender.try_send(event.clone()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    overflowed = true;
                }
                Err(TrySendError::Closed(_)) => {
                    disconnected = true;
                }
            }
        }

        if disconnected {
            subscribers.retain(|s| !s.is_closed());
        }

        if overflowed {
            return Err(BrowserError::ResourceLimit {
                limit: "event_bus".to_owned(),
            });
        }

        Ok(())
    }
}
