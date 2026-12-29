//! macOS `WKDownloadDelegate` + `WKNavigationDelegate` interception for managed downloads.
//!
//! All functions in this module must be called on the main/event-loop thread.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::ptr::null_mut;

use block2::DynBlock;
use browser_domain::{DownloadId, DownloadInfo, DownloadPolicy, DownloadState, OsRandom, TabId};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_foundation::{
    NSData, NSError, NSObject, NSObjectProtocol, NSProgressReporting, NSString, NSURLResponse,
    NSURL,
};
use objc2_web_kit::{
    WKDownload, WKDownloadDelegate, WKNavigationAction, WKNavigationDelegate, WKNavigationResponse,
    WKWebView,
};
use tao::event_loop::EventLoopProxy;
use wry::{WebView, WebViewExtMacOS};

use crate::downloads::{download_urls_allowed, resolve_unique_download_path};
use crate::protocol::WryUserEvent;

struct ActiveDownloadEntry {
    download: Retained<WKDownload>,
    /// Keeps the `WKDownloadDelegate` alive until the download terminates even
    /// if the originating tab is closed while the download is still in progress.
    _delegate: Retained<BrwsrDownloadDelegate>,
    info: DownloadInfo,
    dest_path: PathBuf,
}

thread_local! {
    static ACTIVE_DOWNLOADS: RefCell<HashMap<DownloadId, ActiveDownloadEntry>> =
        RefCell::new(HashMap::new());
    static PTR_TO_DOWNLOAD_ID: RefCell<HashMap<usize, DownloadId>> =
        RefCell::new(HashMap::new());
}

fn download_ptr_key(download: &WKDownload) -> usize {
    std::ptr::from_ref(download) as usize
}

/// Cancels an active macOS `WKDownload` on the main/event-loop thread,
/// removing it from both active maps and cleaning up any partial file.
/// Returns `true` if the download was found in the active map and cancelled.
pub(crate) fn cancel_native_download(download_id: DownloadId) -> bool {
    let entry = ACTIVE_DOWNLOADS.with(|map| map.borrow_mut().remove(&download_id));
    let Some(entry) = entry else {
        return false;
    };
    let ptr_key = download_ptr_key(&entry.download);
    PTR_TO_DOWNLOAD_ID.with(|map| {
        map.borrow_mut().remove(&ptr_key);
    });
    unsafe {
        entry.download.cancel(None);
    }
    let _ = std::fs::remove_file(&entry.dest_path);
    true
}

/// Reads the live `bytes_received` count from `WKDownload.progress()` for an active download.
pub(crate) fn active_download_bytes(download_id: DownloadId) -> Option<u64> {
    ACTIVE_DOWNLOADS.with(|map| {
        let map = map.borrow();
        let entry = map.get(&download_id)?;
        let progress = entry.download.progress();
        let completed = progress.completedUnitCount();
        u64::try_from(completed).ok()
    })
}

pub(crate) struct BrwsrDownloadDelegateIvars {
    tab_id: TabId,
    proxy: EventLoopProxy<WryUserEvent>,
    download_dir: PathBuf,
    download_policy: DownloadPolicy,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BrwsrDownloadDelegateIvars]
    pub(crate) struct BrwsrDownloadDelegate;

    unsafe impl NSObjectProtocol for BrwsrDownloadDelegate {}

    unsafe impl WKDownloadDelegate for BrwsrDownloadDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        unsafe fn decide_destination(
            &self,
            download: &WKDownload,
            response: &NSURLResponse,
            suggested_filename: &NSString,
            completion_handler: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let (original_url, response_url) = extract_download_urls(download, response);
            if !download_urls_allowed(
                &self.ivars().download_policy,
                original_url.as_deref(),
                response_url.as_deref(),
            ) {
                tracing::debug!(
                    operation = "download_denied",
                    tab_id = %self.ivars().tab_id,
                    "download blocked by download_policy"
                );
                completion_handler.call((null_mut(),));
                return;
            }

            let suggested = suggested_filename.to_string();
            let reserved: HashSet<PathBuf> = ACTIVE_DOWNLOADS.with(|map| {
                map.borrow()
                    .values()
                    .map(|entry| entry.dest_path.clone())
                    .collect()
            });
            let Ok((filename, dest_path)) =
                resolve_unique_download_path(&self.ivars().download_dir, &suggested, &reserved)
            else {
                completion_handler.call((null_mut(),));
                return;
            };

            let mime_type = response
                .MIMEType()
                .map(|m| m.to_string())
                .filter(|m| !m.is_empty());

            let mut rng = OsRandom;
            let download_id = DownloadId::generate(&mut rng);
            let info = DownloadInfo {
                download_id,
                tab_id: Some(self.ivars().tab_id),
                filename,
                mime_type,
                state: DownloadState::InProgress,
                bytes_received: 0,
                path: None,
            };

            let ptr_key = download_ptr_key(download);
            let retained_dl = download.retain();
            let retained_delegate = self.retain();
            ACTIVE_DOWNLOADS.with(|map| {
                map.borrow_mut().insert(
                    download_id,
                    ActiveDownloadEntry {
                        download: retained_dl,
                        _delegate: retained_delegate,
                        info: info.clone(),
                        dest_path: dest_path.clone(),
                    },
                );
            });
            PTR_TO_DOWNLOAD_ID.with(|map| {
                map.borrow_mut().insert(ptr_key, download_id);
            });

            let _ = self
                .ivars()
                .proxy
                .send_event(WryUserEvent::DownloadUpdated { download: info });

            let ns_path = NSString::from_str(&dest_path.to_string_lossy());
            let ns_url = NSURL::fileURLWithPath_isDirectory(&ns_path, false);
            completion_handler.call((Retained::as_ptr(&ns_url) as *mut NSURL,));
        }

        #[unsafe(method(downloadDidFinish:))]
        unsafe fn download_did_finish(&self, download: &WKDownload) {
            let Some(mut entry) = take_active_download(download) else {
                return;
            };
            let final_size = std::fs::metadata(&entry.dest_path)
                .map(|m| m.len())
                .unwrap_or(entry.info.bytes_received);
            entry.info.state = DownloadState::Completed;
            entry.info.bytes_received = final_size;
            entry.info.path = Some(entry.dest_path.to_string_lossy().into_owned());
            let _ = self
                .ivars()
                .proxy
                .send_event(WryUserEvent::DownloadUpdated {
                    download: entry.info,
                });
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        unsafe fn download_did_fail(
            &self,
            download: &WKDownload,
            _error: &NSError,
            _resume_data: Option<&NSData>,
        ) {
            let Some(mut entry) = take_active_download(download) else {
                return;
            };
            let _ = std::fs::remove_file(&entry.dest_path);
            entry.info.state = DownloadState::Failed;
            entry.info.path = None;
            let _ = self
                .ivars()
                .proxy
                .send_event(WryUserEvent::DownloadUpdated {
                    download: entry.info,
                });
        }
    }
);

impl BrwsrDownloadDelegate {
    fn new(
        mtm: MainThreadMarker,
        tab_id: TabId,
        proxy: EventLoopProxy<WryUserEvent>,
        download_dir: PathBuf,
        download_policy: DownloadPolicy,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BrwsrDownloadDelegateIvars {
            tab_id,
            proxy,
            download_dir,
            download_policy,
        });
        unsafe { msg_send![super(this), init] }
    }
}

fn take_active_download(download: &WKDownload) -> Option<ActiveDownloadEntry> {
    let ptr_key = download_ptr_key(download);
    let download_id = PTR_TO_DOWNLOAD_ID.with(|map| map.borrow_mut().remove(&ptr_key))?;
    ACTIVE_DOWNLOADS.with(|map| map.borrow_mut().remove(&download_id))
}

unsafe fn extract_download_urls(
    download: &WKDownload,
    response: &NSURLResponse,
) -> (Option<String>, Option<String>) {
    let original_url = unsafe { download.originalRequest() }
        .and_then(|req| req.URL())
        .and_then(|url| url.absoluteString())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());
    let response_url = response
        .URL()
        .and_then(|url| url.absoluteString())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());
    (original_url, response_url)
}

pub(crate) struct BrwsrNavigationDelegateIvars {
    download_delegate: Retained<BrwsrDownloadDelegate>,
    inner: Option<Retained<ProtocolObject<dyn WKNavigationDelegate>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BrwsrNavigationDelegateIvars]
    pub(crate) struct BrwsrNavigationDelegate;

    unsafe impl NSObjectProtocol for BrwsrNavigationDelegate {
        #[unsafe(method(respondsToSelector:))]
        unsafe fn responds_to_selector(&self, a_selector: Sel) -> Bool {
            let super_responds: bool =
                unsafe { msg_send![super(self), respondsToSelector: a_selector] };
            if super_responds {
                return Bool::YES;
            }
            if let Some(ref inner) = self.ivars().inner {
                let inner_responds: bool =
                    unsafe { msg_send![&**inner, respondsToSelector: a_selector] };
                return Bool::new(inner_responds);
            }
            Bool::NO
        }
    }

    impl BrwsrNavigationDelegate {
        #[unsafe(method(forwardingTargetForSelector:))]
        unsafe fn forwarding_target_for_selector(&self, a_selector: Sel) -> *mut AnyObject {
            if let Some(ref inner) = self.ivars().inner {
                let inner_responds: bool =
                    unsafe { msg_send![&**inner, respondsToSelector: a_selector] };
                if inner_responds {
                    return Retained::as_ptr(inner) as *mut AnyObject;
                }
            }
            null_mut()
        }
    }

    unsafe impl WKNavigationDelegate for BrwsrNavigationDelegate {
        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        unsafe fn navigation_action_did_become_download(
            &self,
            _web_view: &WKWebView,
            _navigation_action: &WKNavigationAction,
            download: &WKDownload,
        ) {
            let proto = ProtocolObject::from_ref(&*self.ivars().download_delegate);
            unsafe {
                download.setDelegate(Some(proto));
            }
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        unsafe fn navigation_response_did_become_download(
            &self,
            _web_view: &WKWebView,
            _navigation_response: &WKNavigationResponse,
            download: &WKDownload,
        ) {
            let proto = ProtocolObject::from_ref(&*self.ivars().download_delegate);
            unsafe {
                download.setDelegate(Some(proto));
            }
        }
    }
);

impl BrwsrNavigationDelegate {
    fn new(
        mtm: MainThreadMarker,
        download_delegate: Retained<BrwsrDownloadDelegate>,
        inner: Option<Retained<ProtocolObject<dyn WKNavigationDelegate>>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BrwsrNavigationDelegateIvars {
            download_delegate,
            inner,
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// Retains the macOS `WKNavigationDelegate` wrapper and `WKDownloadDelegate`
/// for the lifetime of a `WryTab`.
pub(crate) struct DownloadDelegateGuard {
    _nav_delegate: Retained<BrwsrNavigationDelegate>,
}

/// Installs a `WKNavigationDelegate` wrapper on `webview` that intercepts
/// `WKDownload` creation and routes downloads through [`BrwsrDownloadDelegate`].
pub(crate) fn install_download_delegate(
    webview: &WebView,
    tab_id: TabId,
    proxy: EventLoopProxy<WryUserEvent>,
    download_dir: PathBuf,
    download_policy: DownloadPolicy,
) -> Option<DownloadDelegateGuard> {
    let mtm = MainThreadMarker::new()?;
    let wk = webview.webview();
    let inner = unsafe { wk.navigationDelegate() };
    let download_delegate =
        BrwsrDownloadDelegate::new(mtm, tab_id, proxy, download_dir, download_policy);
    let nav_delegate = BrwsrNavigationDelegate::new(mtm, download_delegate, inner);
    unsafe {
        wk.setNavigationDelegate(Some(ProtocolObject::from_ref(&*nav_delegate)));
    }
    Some(DownloadDelegateGuard {
        _nav_delegate: nav_delegate,
    })
}
