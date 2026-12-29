//! Non-blocking wait lifecycle on the event-loop-owned [`WryBackend`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use browser_domain::{BrowserError, TabId};
use page_bridge::{ActionOutcome, BridgeWaitCondition, WaitRequest};

use crate::backend::WryBackend;
use crate::bridge;
use crate::protocol::{ReplyTx, WryUserEvent};

pub(crate) struct PendingWait {
    pub(crate) tab_id: TabId,
    pub(crate) request: WaitRequest,
    pub(crate) deadline: Instant,
    pub(crate) reply: ReplyTx<ActionOutcome>,
    pub(crate) in_flight: bool,
    pub(crate) done: Arc<AtomicBool>,
}

impl WryBackend {
    pub(crate) fn cancel_waits_for_tab(&mut self, tab_id: TabId) {
        let stale_ids: Vec<u64> = self
            .pending_waits
            .iter()
            .filter_map(|(id, wait)| (wait.tab_id == tab_id).then_some(*id))
            .collect();
        for id in stale_ids {
            if let Some(wait) = self.pending_waits.remove(&id) {
                wait.done.store(true, Ordering::Relaxed);
                let _ = wait.reply.send(Err(BrowserError::TabNotFound { tab_id }));
            }
        }
    }

    pub(crate) fn wake_waits_for_tab(&mut self, tab_id: TabId) {
        let wait_ids: Vec<u64> = self
            .pending_waits
            .iter()
            .filter_map(|(id, wait)| (wait.tab_id == tab_id).then_some(*id))
            .collect();
        for wait_id in wait_ids {
            self.poll_wait(wait_id);
        }
    }

    pub(crate) fn start_wait(
        &mut self,
        tab_id: TabId,
        request: WaitRequest,
        reply: ReplyTx<ActionOutcome>,
    ) {
        if let Err(err) = self.tab(tab_id) {
            let _ = reply.send(Err(err));
            return;
        }
        let wait_id = self.next_wait_id;
        self.next_wait_id = self.next_wait_id.wrapping_add(1);
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let fallback_step = match request.condition {
            BridgeWaitCondition::NetworkIdle { idle_ms } => {
                Duration::from_millis(u64::from(idle_ms).min(200))
            }
            _ => Duration::from_millis(200),
        };
        let done = Arc::new(AtomicBool::new(false));
        self.pending_waits.insert(
            wait_id,
            PendingWait {
                tab_id,
                request,
                deadline,
                reply,
                in_flight: false,
                done: Arc::clone(&done),
            },
        );

        self.poll_wait(wait_id);

        if self.pending_waits.contains_key(&wait_id) {
            let proxy = self.proxy.clone();
            thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let sleep_for = deadline.saturating_duration_since(now).min(fallback_step);
                    if !sleep_for.is_zero() {
                        thread::sleep(sleep_for);
                    }
                    if done.load(Ordering::Relaxed) {
                        break;
                    }
                    if proxy
                        .send_event(WryUserEvent::PollWait { wait_id })
                        .is_err()
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                }
            });
        }
    }

    pub(crate) fn poll_wait(&mut self, wait_id: u64) {
        let Some(wait) = self.pending_waits.get(&wait_id) else {
            return;
        };
        if Instant::now() >= wait.deadline {
            self.finish_wait_timeout(wait_id);
            return;
        }
        if wait.in_flight {
            return;
        }
        let tab_id = wait.tab_id;
        let Some(tab) = self.tabs.get(&tab_id) else {
            if let Some(wait) = self.pending_waits.remove(&wait_id) {
                wait.done.store(true, Ordering::Relaxed);
                let _ = wait.reply.send(Err(BrowserError::TabNotFound { tab_id }));
            }
            return;
        };
        if matches!(
            wait.request.condition,
            BridgeWaitCondition::NavigationComplete | BridgeWaitCondition::DomReady
        ) && tab.loading
            && !tab.dom_ready
        {
            return;
        }

        let request = wait.request.clone();
        let revision = tab.revision;
        let proxy = self.proxy.clone();
        if let Some(wait_mut) = self.pending_waits.get_mut(&wait_id) {
            wait_mut.in_flight = true;
        }
        bridge::check_wait_condition_async(
            &tab.webview,
            tab_id,
            revision,
            wait_id,
            &request,
            proxy,
        );
    }

    pub(crate) fn handle_wait_check_result(
        &mut self,
        wait_id: u64,
        result: Result<bool, BrowserError>,
    ) {
        let Some(wait) = self.pending_waits.get_mut(&wait_id) else {
            return;
        };
        wait.in_flight = false;
        match result {
            Ok(true) => {
                if let Some(wait) = self.pending_waits.remove(&wait_id) {
                    wait.done.store(true, Ordering::Relaxed);
                    if let Some(tab) = self.tabs.get_mut(&wait.tab_id) {
                        match wait.request.condition {
                            BridgeWaitCondition::DomReady => {
                                tab.dom_ready = true;
                            }
                            BridgeWaitCondition::NavigationComplete => {
                                tab.dom_ready = true;
                                tab.loading = false;
                            }
                            _ => {}
                        }
                    }
                    let _ = wait.reply.send(Ok(ActionOutcome {
                        performed: true,
                        navigation_observed: false,
                        dom_changed: false,
                        effect: None,
                    }));
                }
            }
            Ok(false) | Err(BrowserError::EngineError { .. }) => {
                if Instant::now() >= wait.deadline {
                    self.finish_wait_timeout(wait_id);
                }
            }
            Err(err) => {
                if let Some(wait) = self.pending_waits.remove(&wait_id) {
                    wait.done.store(true, Ordering::Relaxed);
                    let _ = wait.reply.send(Err(err));
                }
            }
        }
    }

    fn finish_wait_timeout(&mut self, wait_id: u64) {
        if let Some(wait) = self.pending_waits.remove(&wait_id) {
            wait.done.store(true, Ordering::Relaxed);
            let _ = wait.reply.send(Err(BrowserError::Timeout {
                operation: "wait".to_owned(),
                timeout_ms: u64::from(wait.request.timeout_ms),
            }));
        }
    }
}
