//! Regression test for `bring_webview_to_front` on macOS.
//!
//! Verifies that bringing an earlier child `WebView` (like `ChromeHost`) to the
//! front places both its `NSView` and its backing `CALayer` above later child
//! `WebView`s (like open tabs).

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_test {
    use std::process::ExitCode;
    use std::thread;
    use std::time::Duration;

    use browser_domain::BrowserError;
    use browser_engine::BrowserEngine;
    use browser_engine_wry::{
        bring_webview_to_front, run_event_loop_with_shell, ShellHost, WryConfig,
    };
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{Rect, WebView, WebViewBuilder, WebViewExtMacOS};

    struct Host {
        webview: WebView,
    }

    impl ShellHost for Host {
        fn on_shell_message(&mut self, payload: String) {
            if payload == "bring" {
                let _ = self.webview.set_bounds(Rect {
                    position: LogicalPosition::new(0.0, 0.0).into(),
                    size: LogicalSize::new(800.0, 600.0).into(),
                });
                bring_webview_to_front(&self.webview);
            } else if payload == "verify" {
                let wk = self.webview.webview();
                unsafe {
                    let superview: *mut AnyObject = msg_send![&*wk, superview];
                    assert!(!superview.is_null(), "chrome webview must have superview");

                    let subviews: *mut AnyObject = msg_send![superview, subviews];
                    let count: usize = msg_send![subviews, count];
                    assert_eq!(count, 2, "expected chrome + 1 tab subview");
                    let last_view: *mut AnyObject = msg_send![subviews, lastObject];
                    let wk_ptr: *const AnyObject = Retained::as_ptr(&wk).cast();
                    assert_eq!(
                        last_view.cast_const(),
                        wk_ptr,
                        "chrome WKWebView must be the topmost subview"
                    );

                    let sv_layer: *mut AnyObject = msg_send![superview, layer];
                    let wk_layer: *mut AnyObject = msg_send![&*wk, layer];
                    if !sv_layer.is_null() && !wk_layer.is_null() {
                        let sublayers: *mut AnyObject = msg_send![sv_layer, sublayers];
                        let lcount: usize = if sublayers.is_null() {
                            0
                        } else {
                            msg_send![sublayers, count]
                        };
                        assert_eq!(lcount, 2, "expected chrome + 1 tab sublayer");
                        let last_layer: *mut AnyObject = msg_send![sublayers, lastObject];
                        assert_eq!(
                            last_layer.cast_const(),
                            wk_layer.cast_const(),
                            "chrome CALayer must be the topmost sublayer"
                        );
                    }
                }
            }
        }
    }

    pub fn run() -> ExitCode {
        let config = WryConfig {
            visible: false,
            width: 800.0,
            height: 600.0,
            content_top_inset: 76.0,
            ..WryConfig::default()
        };

        let res = run_event_loop_with_shell(
            config,
            |window| {
                let webview = WebViewBuilder::new()
                    .with_html("<html><body>chrome</body></html>")
                    .with_transparent(true)
                    .with_visible(true)
                    .with_bounds(Rect {
                        position: LogicalPosition::new(0.0, 0.0).into(),
                        size: LogicalSize::new(800.0, 76.0).into(),
                    })
                    .build_as_child(window)
                    .map_err(|e| BrowserError::EngineError {
                        detail: e.to_string(),
                    })?;
                Ok(Host { webview })
            },
            |mut engine| {
                thread::spawn(move || {
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _tab = engine.create_tab(None).expect("create_tab");
                        engine
                            .send_shell_message("bring".to_owned())
                            .expect("send bring");
                        thread::sleep(Duration::from_millis(100));
                        engine
                            .send_shell_message("verify".to_owned())
                            .expect("send verify");
                        thread::sleep(Duration::from_millis(100));
                    }));
                    let _ = engine.shutdown();
                    outcome
                })
            },
        );

        match res {
            Ok(Ok(())) => {
                println!("bring_to_front: passed");
                ExitCode::SUCCESS
            }
            Ok(Err(_)) => {
                eprintln!("bring_to_front: worker panicked");
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("bring_to_front: event loop error: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos_test::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::ExitCode::SUCCESS
    }
}
