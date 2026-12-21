#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::Ordering;
use std::time::Duration;

use browser_domain::BrowserError;
use transcription::{
    AudioSource, MockAudioCapture, MockTranscriber, TranscribedChunk, TranscriptFormat,
    TranscriptionReadQuery, TranscriptionSessionState, TranscriptionWorker, WhisperCppTranscriber,
    WorkerConfig, MODEL_FILENAME, MODEL_NAME,
};

fn test_config(chunk_samples: usize, max_segments: usize) -> WorkerConfig {
    WorkerConfig {
        chunk_samples,
        ring_capacity_per_source: 16_000 * 10,
        max_segments: Some(max_segments),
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

#[tokio::test]
async fn persists_sessions_across_worker_restart_and_avoids_id_collision() {
    let dir = std::env::temp_dir().join(format!(
        "transcription_restart_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("brwsr.db");

    {
        let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.2_f32; 100]);
        let mut transcriber = MockTranscriber::new();
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 0,
            end_ms: 100,
            text: "persisted segment".to_owned(),
        }]));
        let config = WorkerConfig {
            db_path: Some(db_path.clone()),
            ..test_config(100, 2_000)
        };
        let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)
            .expect("worker 1 should spawn");

        let started = handle
            .start(AudioSource::System, Some("en".to_owned()), None)
            .await
            .expect("start should succeed");
        assert_eq!(started.session_id.as_deref(), Some("tx-1"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        handle
            .stop(Some("tx-1"))
            .await
            .expect("stop should succeed");
    }

    // Worker 2 restarts against the same SQLite database.
    let capture2 = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.2_f32; 100]);
    let mut transcriber2 = MockTranscriber::new();
    transcriber2.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 100,
        text: "second run segment".to_owned(),
    }]));
    let config2 = WorkerConfig {
        db_path: Some(db_path.clone()),
        ..test_config(100, 2_000)
    };
    let handle2 = TranscriptionWorker::spawn(Box::new(capture2), Box::new(transcriber2), config2)
        .expect("worker 2 should spawn");

    let status2 = handle2.status().await.expect("status should succeed");
    assert_eq!(status2.recent_sessions.len(), 1);
    assert_eq!(status2.recent_sessions[0].session_id, "tx-1");
    assert_eq!(
        status2.recent_sessions[0].state,
        TranscriptionSessionState::Idle
    );

    // Reading tx-1 from worker 2 returns the persisted segment.
    let prior = handle2
        .read("tx-1", None, None)
        .await
        .expect("reading prior session should succeed");
    assert_eq!(prior.segments.len(), 1);
    assert_eq!(prior.segments[0].text, "persisted segment");

    // Starting a new session on worker 2 produces tx-2 (no tx-1 collision).
    let started2 = handle2
        .start(AudioSource::System, None, None)
        .await
        .expect("start 2 should succeed");
    assert_eq!(started2.session_id.as_deref(), Some("tx-2"));
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle2
        .stop(Some("tx-2"))
        .await
        .expect("stop 2 should succeed");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn read_filtered_supports_time_range_keyword_and_text_format() {
    // 300 samples at 16 kHz, chunk_samples = 16000? No, let's use chunk_samples = 16_000 (1s per chunk)
    // so chunk 1 has offset 0ms, chunk 2 has offset 1000ms, chunk 3 has offset 2000ms.
    let capture = MockAudioCapture::new()
        .with_batch(AudioSource::System, vec![0.2_f32; 16_000 * 2])
        .with_batch(AudioSource::Microphone, vec![0.2_f32; 16_000]);
    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "Opening remarks".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "Budget review with Alice".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 500,
        end_ms: 900,
        text: "alice confirmed timeline".to_owned(),
    }]));

    let config = WorkerConfig {
        chunk_samples: 16_000,
        ring_capacity_per_source: 16_000 * 10,
        max_segments: None,
        poll_interval: Duration::from_millis(10),
        ..WorkerConfig::default()
    };
    let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)
        .expect("worker should spawn");

    let started = handle
        .start(AudioSource::Both, None, None)
        .await
        .expect("start should succeed");
    let session_id = started.session_id.expect("session_id");

    tokio::time::sleep(Duration::from_millis(60)).await;
    handle.stop(Some(&session_id)).await.expect("stop");

    // Time-range filter: [1000, 1600] matches chunk 2 (1000..1500) only.
    let ranged = handle
        .read_filtered(TranscriptionReadQuery {
            session_id: session_id.clone(),
            start_ms: Some(1_000),
            end_ms: Some(1_600),
            ..TranscriptionReadQuery::new(&session_id)
        })
        .await
        .expect("ranged read should succeed");
    assert_eq!(ranged.segments.len(), 1);
    assert_eq!(ranged.segments[0].text, "Budget review with Alice");

    // Case-insensitive keyword search
    let searched = handle
        .read_filtered(TranscriptionReadQuery {
            query: Some("ALICE".to_owned()),
            ..TranscriptionReadQuery::new(&session_id)
        })
        .await
        .expect("keyword read should succeed");
    assert_eq!(searched.segments.len(), 2);
    assert_eq!(searched.segments[0].text, "Budget review with Alice");
    assert_eq!(searched.segments[1].text, "alice confirmed timeline");

    // Compact text format
    let text_res = handle
        .read_filtered(TranscriptionReadQuery {
            format: TranscriptFormat::Text,
            ..TranscriptionReadQuery::new(&session_id)
        })
        .await
        .expect("text format read should succeed");
    assert_eq!(text_res.format, TranscriptFormat::Text);
    assert!(text_res.segments.is_empty());
    assert_eq!(text_res.next_seq, 3);
    assert_eq!(
        text_res.text.as_deref(),
        Some(
            "[00:00:00] (system) Opening remarks\n\
             [00:00:01] (system) Budget review with Alice\n\
             [00:00:00] (microphone) alice confirmed timeline"
        )
    );

    // Invalid start_ms > end_ms
    let bad_range = handle
        .read_filtered(TranscriptionReadQuery {
            start_ms: Some(2_000),
            end_ms: Some(1_000),
            ..TranscriptionReadQuery::new(&session_id)
        })
        .await;
    assert!(matches!(
        bad_range,
        Err(BrowserError::InvalidArgument { .. })
    ));

    // Empty query
    let empty_query = handle
        .read_filtered(TranscriptionReadQuery {
            query: Some("   ".to_owned()),
            ..TranscriptionReadQuery::new(&session_id)
        })
        .await;
    assert!(matches!(
        empty_query,
        Err(BrowserError::InvalidArgument { .. })
    ));
}

#[tokio::test]
async fn delete_session_removes_stopped_session_and_rejects_active_or_unknown() {
    let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.2_f32; 100]);
    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 100,
        text: "first".to_owned(),
    }]));

    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        test_config(100, 2_000),
    )
    .expect("worker should spawn");

    let s1 = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start 1");
    let id1 = s1.session_id.expect("id1");
    tokio::time::sleep(Duration::from_millis(40)).await;
    handle.stop(Some(&id1)).await.expect("stop 1");

    let s2 = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start 2");
    let id2 = s2.session_id.expect("id2");

    // Cannot delete active session
    let del_active = handle.delete_session(&id2).await;
    assert!(matches!(
        del_active,
        Err(BrowserError::InvalidArgument { .. })
    ));

    // Cannot delete unknown session
    let del_unknown = handle.delete_session("tx-999").await;
    assert!(matches!(
        del_unknown,
        Err(BrowserError::InvalidArgument { .. })
    ));

    // Can delete stopped session
    handle
        .delete_session(&id1)
        .await
        .expect("delete stopped session");

    let read_deleted = handle.read(&id1, None, None).await;
    assert!(matches!(
        read_deleted,
        Err(BrowserError::InvalidArgument { .. })
    ));

    let status = handle.status().await.expect("status");
    let ids: Vec<&str> = status
        .recent_sessions
        .iter()
        .map(|s| s.session_id.as_str())
        .collect();
    assert_eq!(ids, vec![id2.as_str()]);

    handle.stop(Some(&id2)).await.expect("stop 2");
}

#[tokio::test]
async fn retention_prunes_oldest_idle_sessions_on_start_and_startup() {
    let dir = std::env::temp_dir().join(format!(
        "transcription_retention_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("retention.db");

    // 1. Prune on start_session when retention_max_sessions = Some(2).
    {
        let capture = MockAudioCapture::new();
        let transcriber = MockTranscriber::new();
        let config = WorkerConfig {
            db_path: Some(db_path.clone()),
            retention_max_sessions: Some(2),
            ..test_config(100, 2_000)
        };
        let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)
            .expect("worker should spawn");

        for _ in 0..3 {
            let s = handle
                .start(AudioSource::System, None, None)
                .await
                .expect("start");
            let id = s.session_id.expect("id");
            handle.stop(Some(&id)).await.expect("stop");
        }

        let status = handle.status().await.expect("status");
        assert_eq!(status.recent_sessions.len(), 2);
        let ids: Vec<&str> = status
            .recent_sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["tx-3", "tx-2"]);
        assert!(matches!(
            handle.read("tx-1", None, None).await,
            Err(BrowserError::InvalidArgument { .. })
        ));
    }

    // 2. Prune on worker startup when reopening an existing DB with a tighter cap.
    {
        let capture = MockAudioCapture::new();
        let transcriber = MockTranscriber::new();
        let config = WorkerConfig {
            db_path: Some(db_path.clone()),
            retention_max_sessions: Some(1),
            ..test_config(100, 2_000)
        };
        let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)
            .expect("worker 2 should spawn");

        let status = handle.status().await.expect("status 2");
        assert_eq!(status.recent_sessions.len(), 1);
        assert_eq!(status.recent_sessions[0].session_id, "tx-3");
        assert!(matches!(
            handle.read("tx-2", None, None).await,
            Err(BrowserError::InvalidArgument { .. })
        ));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reconciles_orphaned_non_idle_sessions_on_startup() {
    let dir = std::env::temp_dir().join(format!(
        "transcription_reconcile_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("reconcile.db");

    // Simulate a crashed previous run that left tx-1 in 'running' state.
    {
        let db = persistence::Db::open(&db_path).expect("open db");
        db.transcription()
            .create_session(&persistence::NewTranscriptionSession {
                session_id: "tx-1".to_owned(),
                state: "running".to_owned(),
                source: "system".to_owned(),
                language: None,
                tab_id: None,
                started_at: 1_000,
            })
            .expect("create orphaned session");
    }

    let capture = MockAudioCapture::new();
    let transcriber = MockTranscriber::new();
    let config = WorkerConfig {
        db_path: Some(db_path.clone()),
        retention_max_sessions: Some(1),
        ..test_config(100, 2_000)
    };
    let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)
        .expect("worker should spawn");

    let status = handle.status().await.expect("status");
    assert_eq!(status.recent_sessions.len(), 1);
    assert_eq!(status.recent_sessions[0].session_id, "tx-1");
    assert_eq!(
        status.recent_sessions[0].state,
        TranscriptionSessionState::Idle
    );

    // Starting tx-2 should prune the reconciled tx-1 since retention_max_sessions = 1.
    let s2 = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("start tx-2");
    assert_eq!(s2.session_id.as_deref(), Some("tx-2"));
    assert_eq!(s2.recent_sessions.len(), 1);
    assert_eq!(s2.recent_sessions[0].session_id, "tx-2");

    handle.stop(Some("tx-2")).await.expect("stop tx-2");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spawn_surfaces_db_open_error_synchronously() {
    let dir =
        std::env::temp_dir().join(format!("transcription_db_err_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let capture = MockAudioCapture::new();
    let transcriber = MockTranscriber::new();
    let config = WorkerConfig {
        db_path: Some(dir.clone()), // directory, not a file
        ..test_config(100, 2_000)
    };
    let res = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config);
    assert!(matches!(res, Err(BrowserError::EngineError { .. })));

    let _ = std::fs::remove_dir_all(&dir);
}
