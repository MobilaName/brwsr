//! Agent Browser desktop application entry point.

use std::process::ExitCode;

use app::lifecycle::{AppConfig, AppRuntime};
use app::shell::{run_desktop_shell, McpStatus, ShellConfig};

fn main() -> ExitCode {
    let config = ShellConfig {
        initial_mcp_status: McpStatus::Starting,
        ..ShellConfig::default()
    };

    match run_desktop_shell(config, |mut handle| async move {
        let app_config = AppConfig::new(AppConfig::default_app_data_dir());
        match AppRuntime::boot_with_browser(app_config, handle.browser().clone()).await {
            Ok(runtime) => {
                let _ = handle.set_mcp_status(runtime.mcp_status().clone()).await;
                tokio::select! {
                    () = handle.wait_closed() => {}
                    () = wait_for_termination_signal() => {
                        let _ = handle.request_shutdown().await;
                    }
                }
                let _ = runtime.shutdown().await;
            }
            Err(err) => {
                let _ = handle
                    .set_mcp_status(McpStatus::Error {
                        message: err.to_string(),
                    })
                    .await;
                tokio::select! {
                    () = handle.wait_closed() => {}
                    () = wait_for_termination_signal() => {
                        let _ = handle.request_shutdown().await;
                    }
                }
            }
        }
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("agent-browser exited with error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let ctrl_c = tokio::signal::ctrl_c();
        match sigterm.as_mut() {
            Some(term) => {
                tokio::select! {
                    _ = ctrl_c => {}
                    _ = term.recv() => {}
                }
            }
            None => {
                let _ = ctrl_c.await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
