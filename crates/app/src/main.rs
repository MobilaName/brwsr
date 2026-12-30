//! Brwsr desktop application entry point.

// Avoid spawning a console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use app::lifecycle::{AppConfig, AppRuntime, WhisperDownloadCoordinator};
use app::shell::{run_desktop_shell, McpStatus, ShellConfig};
use tokio::sync::mpsc;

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
                let _ = handle
                    .set_whisper_status(runtime.initial_whisper_status())
                    .await;
                let _ = handle.set_credentials_service(runtime.credentials()).await;
                if let Ok(legacy_db) = persistence::Db::open(runtime.db_path()) {
                    let _ = handle
                        .set_legacy_credentials(
                            legacy_db,
                            std::sync::Arc::new(credentials::KeyringStore),
                        )
                        .await;
                }

                let mut download_rx = handle.take_download_requests();
                let mut downloader = WhisperDownloadCoordinator::new(runtime.whisper_model_path());
                let (whisper_status_tx, mut whisper_status_rx) = mpsc::channel(16);

                loop {
                    tokio::select! {
                        () = handle.wait_closed() => break,
                        () = wait_for_termination_signal() => {
                            let _ = handle.request_shutdown().await;
                            break;
                        }
                        Some(()) = recv_download_request(&mut download_rx) => {
                            downloader.start(whisper_status_tx.clone());
                        }
                        Some(status) = whisper_status_rx.recv() => {
                            let _ = handle.set_whisper_status(status).await;
                        }
                    }
                }

                downloader.abort().await;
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
            eprintln!("brwsr exited with error: {err}");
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

async fn recv_download_request(rx: &mut Option<mpsc::Receiver<()>>) -> Option<()> {
    if let Some(receiver) = rx.as_mut() {
        if let Some(()) = receiver.recv().await {
            return Some(());
        }
        *rx = None;
    }
    std::future::pending().await
}
