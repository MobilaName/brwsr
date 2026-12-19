#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::Ordering;
use std::time::Duration;

use browser_domain::BrowserError;
use transcription::{
    AudioSource, MockAudioCapture, MockTranscriber, TranscribedChunk, TranscriptionSessionState,
    TranscriptionWorker, WhisperCppTranscriber, WorkerConfig, MODEL_FILENAME, MODEL_NAME,
};

fn test_config(chunk_samples: usize, max_segments: usize) -> WorkerConfig {
    WorkerConfig {
        chunk_samples,
        ring_capacity_per_source: 16_000 * 10,
        max_segments,
        poll_interval: Duration::from_millis(10),
        ..WorkerConfig::default()
    }
}

#[tokio::test]
async fn lifecycle_start_capture_paginate_and_flush_on_stop() {
    // 250 samples at 16 kHz with chunk_samples = 100:
    // - 2 full chunks of 100 samples for System
    // - 1 remainder chunk of 50 samples flushed on stop()
    // - 1 full chunk of 100 samples for Microphone
    let capture = MockAudioCapture::new()
        .with_batch(AudioSource::System, vec![0.1_f32; 250])
        .with_batch(AudioSource::Microphone, vec![0.2_f32; 100]);

    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 6,
        text: "sys-1".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 6,
        text: "sys-2".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 6,
        text: "mic-1".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 3,
        text: "sys-flush".to_owned(),
    }]));

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    let initial = handle.status().await.expect("status should succeed");
    assert_eq!(initial.state, TranscriptionSessionState::Idle);
    assert_eq!(initial.model_name, MODEL_NAME);
    assert!(!initial.model_ready);

    let started = handle
        .start(AudioSource::Both, Some("en".to_owned()), None)
        .await
        .expect("start should succeed");
    assert_eq!(started.state, TranscriptionSessionState::Running);
    let session_id = started.session_id.expect("session_id should be set");

    // Wait briefly for the worker to process the full 100-sample chunks
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Paginate: limit=2
    let page1 = handle
        .read(&session_id, None, Some(2))
        .await
        .expect("page 1 should succeed");
    assert_eq!(page1.segments.len(), 2);
    assert!(page1.has_more);
    assert_eq!(page1.segments[0].seq, 1);
    assert_eq!(page1.segments[0].text, "sys-1");
    assert_eq!(page1.segments[0].source, AudioSource::System);
    assert_eq!(page1.segments[1].seq, 2);
    assert_eq!(page1.segments[1].text, "sys-2");

    let page2 = handle
        .read(&session_id, Some(page1.next_seq), Some(10))
        .await
        .expect("page 2 should succeed");
    assert_eq!(page2.segments.len(), 1);
    assert!(!page2.has_more);
    assert_eq!(page2.segments[0].seq, 3);
    assert_eq!(page2.segments[0].text, "mic-1");
    assert_eq!(page2.segments[0].source, AudioSource::Microphone);

    // Stop flushes the remaining 50-sample System remainder
    let stopped = handle
        .stop(Some(&session_id))
        .await
        .expect("stop should succeed");
    assert_eq!(stopped.state, TranscriptionSessionState::Idle);
    assert_eq!(stopped.segments_buffered, 4);

    let final_page = handle
        .read(&session_id, Some(page2.next_seq), Some(10))
        .await
        .expect("read after stop should return flushed segment");
    assert_eq!(final_page.state, TranscriptionSessionState::Idle);
    assert_eq!(final_page.segments.len(), 1);
    assert_eq!(final_page.segments[0].seq, 4);
    assert_eq!(final_page.segments[0].text, "sys-flush");
    assert_eq!(final_page.segments[0].source, AudioSource::System);
}

#[tokio::test]
async fn rms_gate_skips_silent_chunks_without_invoking_transcriber() {
    let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.0_f32; 200]);
    let transcriber = MockTranscriber::new().with_fallback_text("should-not-appear");
    let calls = transcriber.call_counter();

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    let started = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start should succeed");
    let session_id = started.session_id.expect("session_id should be set");

    tokio::time::sleep(Duration::from_millis(40)).await;
    let stopped = handle
        .stop(Some(&session_id))
        .await
        .expect("stop should ok");

    assert_eq!(stopped.segments_buffered, 0);
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn bounded_segment_buffer_evicts_oldest_segments() {
    let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.2_f32; 500]);
    let mut transcriber = MockTranscriber::new();
    for i in 1..=5 {
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 0,
            end_ms: 5,
            text: format!("seg-{i}"),
        }]));
    }

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 3),
    )
    .expect("worker should spawn");

    let started = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start should succeed");
    let session_id = started.session_id.expect("session_id");

    tokio::time::sleep(Duration::from_millis(50)).await;
    let stopped = handle
        .stop(Some(&session_id))
        .await
        .expect("stop should ok");
    assert_eq!(stopped.segments_buffered, 3);

    let read = handle
        .read(&session_id, None, Some(10))
        .await
        .expect("read should succeed");
    let texts: Vec<&str> = read.segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, vec!["seg-3", "seg-4", "seg-5"]);
    assert_eq!(read.segments[0].seq, 3);
}

#[tokio::test]
async fn rejects_invalid_session_state_and_read_limits() {
    let capture = MockAudioCapture::new();
    let transcriber = MockTranscriber::new();
    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    // Stop while idle fails
    let stop_idle = handle.stop(None).await;
    assert!(matches!(
        stop_idle,
        Err(BrowserError::InvalidArgument { .. })
    ));

    // Read unknown session fails
    let read_unknown = handle.read("tx-missing", None, None).await;
    assert!(matches!(
        read_unknown,
        Err(BrowserError::InvalidArgument { .. })
    ));

    let started = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start should succeed");
    let session_id = started.session_id.expect("session_id");

    // Second start while running fails
    let second_start = handle.start(AudioSource::Microphone, None, None).await;
    assert!(matches!(
        second_start,
        Err(BrowserError::InvalidArgument { .. })
    ));

    // Invalid limit (0 or > 500) fails
    let zero_limit = handle.read(&session_id, None, Some(0)).await;
    assert!(matches!(
        zero_limit,
        Err(BrowserError::InvalidArgument { .. })
    ));
    let huge_limit = handle.read(&session_id, None, Some(501)).await;
    assert!(matches!(
        huge_limit,
        Err(BrowserError::InvalidArgument { .. })
    ));

    handle
        .stop(Some(&session_id))
        .await
        .expect("stop should ok");
}

#[tokio::test]
async fn start_surfaces_transcriber_prepare_error_without_starting_capture() {
    let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.2_f32; 200]);
    let transcriber = MockTranscriber::new().with_prepare_error(BrowserError::EngineError {
        detail: "model missing".to_owned(),
    });

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    let result = handle.start(AudioSource::System, None, None).await;
    assert!(matches!(
        result,
        Err(BrowserError::EngineError { ref detail }) if detail == "model missing"
    ));

    let status = handle.status().await.expect("status should succeed");
    assert_eq!(status.state, TranscriptionSessionState::Idle);
    assert!(status.session_id.is_none());
}

#[tokio::test]
async fn whisper_transcriber_surfaces_missing_model_error_on_start_without_leaking_path() {
    let secret_dir =
        std::env::temp_dir().join(format!("whisper_missing_dir_secret_{}", std::process::id()));
    let model_path = secret_dir.join(MODEL_FILENAME);
    let capture = MockAudioCapture::new();
    let transcriber = WhisperCppTranscriber::new(model_path);

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    let err = handle
        .start(AudioSource::System, None, None)
        .await
        .expect_err("start should fail when model file is missing");
    match err {
        BrowserError::EngineError { detail } => {
            assert!(
                !detail.contains("whisper_missing_dir_secret_"),
                "error detail leaked filesystem path: {detail}"
            );
        }
        other => panic!("expected EngineError, got {other:?}"),
    }

    let status = handle.status().await.expect("status should succeed");
    assert_eq!(status.state, TranscriptionSessionState::Idle);
    assert!(!status.model_ready);
}
