#![allow(clippy::unwrap_used, clippy::expect_used)]

use persistence::{
    Db, NewTranscriptionSegment, NewTranscriptionSession, PersistenceError,
    TranscriptionSegmentQuery,
};
use tempfile::tempdir;

#[test]
fn session_lifecycle_persists_across_reopen_and_tracks_max_number() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("brwsr.sqlite");

    {
        let db = Db::open(&db_path).unwrap();
        let repo = db.transcription();

        assert_eq!(repo.max_session_number().unwrap(), 0);
        assert!(repo.list_sessions(10).unwrap().is_empty());

        let s1 = repo
            .create_session(&NewTranscriptionSession {
                session_id: "tx-2".to_owned(),
                state: "running".to_owned(),
                source: "system".to_owned(),
                language: Some("en".to_owned()),
                tab_id: Some("tab-1".to_owned()),
                started_at: 1_000,
            })
            .unwrap();
        assert_eq!(s1.session_id, "tx-2");
        assert_eq!(s1.state, "running");
        assert_eq!(s1.stopped_at, None);
        assert_eq!(s1.dropped_samples, 0);

        let s2 = repo
            .create_session(&NewTranscriptionSession {
                session_id: "tx-10".to_owned(),
                state: "running".to_owned(),
                source: "both".to_owned(),
                language: None,
                tab_id: None,
                started_at: 2_000,
            })
            .unwrap();
        assert_eq!(s2.session_id, "tx-10");

        // Numeric max must be 10, not lexicographical "tx-2" > "tx-10".
        assert_eq!(repo.max_session_number().unwrap(), 10);

        assert!(repo
            .mark_session_state("tx-2", "idle", Some(1_500), Some(42))
            .unwrap());
        assert!(!repo
            .mark_session_state("tx-missing", "idle", Some(1_500), None)
            .unwrap());

        let loaded = repo.get_session("tx-2").unwrap().unwrap();
        assert_eq!(loaded.state, "idle");
        assert_eq!(loaded.stopped_at, Some(1_500));
        assert_eq!(loaded.dropped_samples, 42);
        assert_eq!(loaded.language.as_deref(), Some("en"));
        assert_eq!(loaded.tab_id.as_deref(), Some("tab-1"));
    }

    let reopened = Db::open(&db_path).unwrap();
    let repo = reopened.transcription();
    assert_eq!(repo.max_session_number().unwrap(), 10);

    let sessions = repo.list_sessions(10).unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "tx-10");
    assert_eq!(sessions[1].session_id, "tx-2");

    assert!(repo.delete_session("tx-2").unwrap());
    assert!(!repo.delete_session("tx-2").unwrap());
    assert!(repo.get_session("tx-2").unwrap().is_none());

    let err = repo
        .create_session(&NewTranscriptionSession {
            session_id: "   ".to_owned(),
            state: "running".to_owned(),
            source: "system".to_owned(),
            language: None,
            tab_id: None,
            started_at: 3_000,
        })
        .unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::InvalidTranscription {
            field: "session_id",
            ..
        }
    ));
}

#[test]
fn segments_support_cap_cascade_and_filtered_queries() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.transcription();

    repo.create_session(&NewTranscriptionSession {
        session_id: "tx-1".to_owned(),
        state: "running".to_owned(),
        source: "both".to_owned(),
        language: None,
        tab_id: None,
        started_at: 100,
    })
    .unwrap();

    // Insert 4 segments with a cap of 3 -> oldest (seq 1) is evicted.
    let samples = [
        (1, 0, 1_000, "system", "Welcome to the standup"),
        (2, 1_000, 3_000, "microphone", "Budget review is next"),
        (3, 3_000, 5_000, "system", "Action item: ship BUDGET report"),
        (4, 5_000, 7_000, "microphone", "Sounds good, thanks"),
    ];
    for (seq, start_ms, end_ms, source, text) in samples {
        repo.insert_segment(
            &NewTranscriptionSegment {
                session_id: "tx-1".to_owned(),
                seq,
                start_ms,
                end_ms,
                source: source.to_owned(),
                text: text.to_owned(),
            },
            Some(3),
        )
        .unwrap();
    }

    assert_eq!(repo.count_segments("tx-1").unwrap(), 3);

    // Full query with pagination (limit 2 -> has_more = true).
    let page1 = repo
        .query_segments(&TranscriptionSegmentQuery {
            session_id: "tx-1".to_owned(),
            since_seq: None,
            start_ms: None,
            end_ms: None,
            query: None,
            limit: 2,
        })
        .unwrap();
    assert!(page1.has_more);
    assert_eq!(page1.segments.len(), 2);
    assert_eq!(page1.segments[0].seq, 2);
    assert_eq!(page1.segments[1].seq, 3);

    // Incremental since_seq query.
    let page2 = repo
        .query_segments(&TranscriptionSegmentQuery {
            session_id: "tx-1".to_owned(),
            since_seq: Some(2),
            start_ms: None,
            end_ms: None,
            query: None,
            limit: 10,
        })
        .unwrap();
    assert!(!page2.has_more);
    assert_eq!(page2.segments.len(), 2);
    assert_eq!(page2.segments[0].seq, 3);
    assert_eq!(page2.segments[1].seq, 4);

    // Time-range overlap filter [2_500, 4_000] hits seq 2 (1000..3000) and seq 3 (3000..5000).
    let ranged = repo
        .query_segments(&TranscriptionSegmentQuery {
            session_id: "tx-1".to_owned(),
            since_seq: None,
            start_ms: Some(2_500),
            end_ms: Some(4_000),
            query: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(
        ranged.segments.iter().map(|s| s.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );

    // Case-insensitive keyword search.
    let matched = repo
        .query_segments(&TranscriptionSegmentQuery {
            session_id: "tx-1".to_owned(),
            since_seq: None,
            start_ms: None,
            end_ms: None,
            query: Some("budget".to_owned()),
            limit: 10,
        })
        .unwrap();
    assert_eq!(
        matched.segments.iter().map(|s| s.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );

    // Deleting the session cascades to all segments.
    assert!(repo.delete_session("tx-1").unwrap());
    assert_eq!(repo.count_segments("tx-1").unwrap(), 0);
}

#[test]
fn prune_sessions_respects_age_count_and_never_deletes_active_sessions() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.transcription();

    // Create 5 sessions:
    // - tx-1: idle, stopped_at = 100 (expired for max_age=50 at now=200)
    // - tx-2: running, started_at = 50 (old, but active -> must survive!)
    // - tx-3: idle, stopped_at = 150 (exactly at cutoff 200 - 50 = 150 -> must survive age, pruned by count)
    // - tx-4: idle, stopped_at = 180 (newest idle -> must survive)
    // - tx-5: stopping, started_at = 190 (active -> must survive)
    let specs = [
        ("tx-1", "idle", 90, Some(100)),
        ("tx-2", "running", 50, None),
        ("tx-3", "idle", 140, Some(150)),
        ("tx-4", "idle", 170, Some(180)),
        ("tx-5", "stopping", 190, None),
    ];
    for (id, state, started_at, stopped_at) in specs {
        repo.create_session(&NewTranscriptionSession {
            session_id: id.to_owned(),
            state: "running".to_owned(),
            source: "system".to_owned(),
            language: None,
            tab_id: None,
            started_at,
        })
        .unwrap();
        if state != "running" {
            repo.mark_session_state(id, state, stopped_at, None)
                .unwrap();
        }
        repo.insert_segment(
            &NewTranscriptionSegment {
                session_id: id.to_owned(),
                seq: 1,
                start_ms: 0,
                end_ms: 500,
                source: "system".to_owned(),
                text: format!("segment for {id}"),
            },
            None,
        )
        .unwrap();
    }

    // max_sessions = 3, max_age_secs = 50, now = 200:
    // - Age pass deletes tx-1 (100 < 150), leaves 4 sessions (2 active: tx-2, tx-5; 2 idle: tx-3, tx-4).
    // - Count pass keeps max 3 total -> 2 active + 1 newest idle (tx-4), deletes tx-3.
    let deleted = repo.prune_sessions(Some(3), Some(50), 200).unwrap();
    assert_eq!(deleted, 2);

    assert!(repo.get_session("tx-1").unwrap().is_none());
    assert_eq!(repo.count_segments("tx-1").unwrap(), 0);
    assert!(repo.get_session("tx-3").unwrap().is_none());
    assert_eq!(repo.count_segments("tx-3").unwrap(), 0);

    assert!(repo.get_session("tx-2").unwrap().is_some());
    assert!(repo.get_session("tx-4").unwrap().is_some());
    assert!(repo.get_session("tx-5").unwrap().is_some());
}
