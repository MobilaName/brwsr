#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use app::shell::{run_desktop_shell, McpStatus, ShellAction, ShellConfig, ShellState};
use tokio::sync::watch;

fn spawn_test_server() -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test http server");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking on test listener");
    let addr = listener.local_addr().expect("local_addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0_u8; 1024];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        continue;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body = if req.contains("GET /two") {
                        "<!doctype html><html><head><title>Page Two</title></head><body><h1>Two</h1></body></html>"
                    } else if req.contains("GET /link") {
                        "<!doctype html><html><head><title>Link Source</title></head><body><a id=\"go\" href=\"/two\">Go</a><script>if (!sessionStorage.getItem('clicked')) { sessionStorage.setItem('clicked', '1'); setTimeout(() => document.getElementById('go').click(), 100); }</script></body></html>"
                    } else {
                        "<!doctype html><html><head><title>Page One</title></head><body><h1>One</h1></body></html>"
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://127.0.0.1:{}", addr.port()), stop)
}

async fn wait_for_state(
    rx: &mut watch::Receiver<ShellState>,
    predicate: impl Fn(&ShellState) -> bool,
) -> ShellState {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let current = rx.borrow().clone();
        if predicate(&current) {
            return current;
        }
        tokio::select! {
            res = rx.changed() => {
                if res.is_err() {
                    panic!("shell state channel closed before predicate matched: {current:?}");
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                panic!("timed out waiting for shell state; last={current:?}");
            }
        }
    }
}

fn main() {
    let (base_url, stop_server) = spawn_test_server();
    let config = ShellConfig {
        title: "Brwsr Smoke".to_owned(),
        width: 960.0,
        height: 680.0,
        visible: false,
        initial_url: Some("about:blank".to_owned()),
        initial_mcp_status: McpStatus::Starting,
        ..ShellConfig::default()
    };

    let url_one = format!("{base_url}/one");
    let url_two = format!("{base_url}/two");
    let url_link = format!("{base_url}/link");

    let result = run_desktop_shell(config, move |shell| async move {
        let mut rx = shell.subscribe_state();
        let initial = wait_for_state(&mut rx, |s| s.tabs.len() == 1).await;
        assert_eq!(initial.mcp_status, McpStatus::Starting);
        let first_tab = initial.active_tab.expect("first tab");

        shell
            .set_mcp_status(McpStatus::Ready {
                endpoint: "http://127.0.0.1:49201/mcp".to_owned(),
            })
            .await
            .expect("set_mcp_status");
        let ready =
            wait_for_state(&mut rx, |s| matches!(s.mcp_status, McpStatus::Ready { .. })).await;
        assert!(ready.last_error.is_none());

        shell
            .send_action(ShellAction::Navigate {
                url: url_one.clone(),
            })
            .await
            .expect("navigate one");
        let after_one = wait_for_state(&mut rx, |s| s.address_url == url_one && !s.loading).await;
        assert!(after_one.can_go_back);

        shell
            .send_action(ShellAction::Navigate {
                url: url_two.clone(),
            })
            .await
            .expect("navigate two");
        let _ = wait_for_state(&mut rx, |s| s.address_url == url_two && !s.loading).await;

        shell.send_action(ShellAction::GoBack).await.expect("back");
        let after_back = wait_for_state(&mut rx, |s| s.address_url == url_one && !s.loading).await;
        assert!(after_back.can_go_forward);

        shell
            .send_action(ShellAction::GoForward)
            .await
            .expect("forward");
        let _ = wait_for_state(&mut rx, |s| s.address_url == url_two && !s.loading).await;

        shell
            .send_action(ShellAction::Reload)
            .await
            .expect("reload");
        let _ = wait_for_state(&mut rx, |s| s.address_url == url_two && !s.loading).await;

        // Move to url_one so url_two is distinct even if watch coalesces url_link -> url_two.
        shell
            .send_action(ShellAction::GoBack)
            .await
            .expect("back before link");
        let _ = wait_for_state(&mut rx, |s| s.address_url == url_one && !s.loading).await;

        shell
            .send_action(ShellAction::Navigate {
                url: url_link.clone(),
            })
            .await
            .expect("navigate link source");
        let after_link = wait_for_state(&mut rx, |s| s.address_url == url_two && !s.loading).await;
        assert!(after_link.can_go_back);
        assert_eq!(after_link.tabs[0].url, url_two);

        shell
            .send_action(ShellAction::GoBack)
            .await
            .expect("back from link");
        let after_link_back =
            wait_for_state(&mut rx, |s| s.address_url == url_link && !s.loading).await;
        assert!(after_link_back.can_go_forward);

        shell
            .send_action(ShellAction::GoForward)
            .await
            .expect("forward after link");
        let _ = wait_for_state(&mut rx, |s| s.address_url == url_two && !s.loading).await;

        shell
            .send_action(ShellAction::NewTab)
            .await
            .expect("new_tab");
        let two_tabs = wait_for_state(&mut rx, |s| s.tabs.len() == 2).await;
        let second_tab = two_tabs.active_tab.expect("second tab");
        assert_ne!(second_tab, first_tab);

        shell
            .send_action(ShellAction::CloseTab { tab_id: second_tab })
            .await
            .expect("close_tab");
        let one_tab = wait_for_state(&mut rx, |s| s.tabs.len() == 1).await;
        assert_eq!(one_tab.active_tab, Some(first_tab));

        shell
            .send_action(ShellAction::SetCredentialsPanel { open: true })
            .await
            .expect("open_credentials_panel");
        let creds_opened = wait_for_state(&mut rx, |s| s.credentials_open).await;
        assert!(creds_opened.credentials_open);

        shell
            .send_action(ShellAction::SetCredentialsPanel { open: false })
            .await
            .expect("close_credentials_panel");
        let creds_closed = wait_for_state(&mut rx, |s| !s.credentials_open).await;
        assert!(!creds_closed.credentials_open);

        shell.shutdown().await.expect("shutdown");
    });

    stop_server.store(true, Ordering::Relaxed);
    result.expect("desktop shell smoke test failed");
}
