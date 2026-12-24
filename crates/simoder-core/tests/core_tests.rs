//! Integration tests for `simoder-core` primitives: TGI, FNV-1, SHA-256, runtime PROP table, signature
//! scanner, and logging.

use simoder_core::{
    ConsoleMuteSink, CoreError, DiagnosticLogPipeline, Digest, LogConsoleFilter, LogLevel,
    LogMuteRule, LogPipelineLimits, LogRecord, LogSourceType, ResourceId, RuntimeFloatPatchStatus,
    RuntimePropertyRecord, RuntimeTableStatus, SCALAR_FLOAT_METADATA, Sha256, Signature,
    SignatureByte, Tgi, UniqueSignatureStatus, fnv1_name_hash, hex, parse_tgi, patch_runtime_float,
    read_runtime_float, tgi_key, validate_runtime_property_table,
};

#[test]
fn log_pipeline_limits_are_configurable_with_safety_clamps() {
    use simoder_core::{
        LOG_DRAIN_BATCH_SIZE, MAX_CAPTURED_LOG_BYTES, MAX_CAPTURED_LOG_BYTES_SAFETY,
        MAX_LOG_QUEUE_CAPACITY, MAX_LOG_QUEUE_CAPACITY_SAFETY, MIN_CAPTURED_LOG_BYTES,
        MIN_LOG_QUEUE_CAPACITY,
    };
    let defaults = LogPipelineLimits::from_values(None, None, None);
    assert_eq!(defaults.queue_capacity, MAX_LOG_QUEUE_CAPACITY);
    assert_eq!(defaults.drain_batch_size, LOG_DRAIN_BATCH_SIZE);
    assert_eq!(defaults.max_captured_bytes, MAX_CAPTURED_LOG_BYTES);
    let clamped = LogPipelineLimits::from_values(Some("0"), Some("0"), Some("1"));
    assert_eq!(clamped.queue_capacity, MIN_LOG_QUEUE_CAPACITY);
    assert_eq!(clamped.drain_batch_size, 1);
    assert_eq!(clamped.max_captured_bytes, MIN_CAPTURED_LOG_BYTES);
    let huge = LogPipelineLimits::from_values(Some("999999999"), None, Some("999999999"));
    assert_eq!(huge.queue_capacity, MAX_LOG_QUEUE_CAPACITY_SAFETY);
    assert_eq!(huge.max_captured_bytes, MAX_CAPTURED_LOG_BYTES_SAFETY);

    let pipeline = DiagnosticLogPipeline::with_policy(LogPipelineLimits {
        queue_capacity: 64,
        drain_batch_size: 16,
        max_captured_bytes: 32,
    });
    let long = format!("{}TAIL", "x".repeat(128));
    assert!(pipeline.push(1, LogSourceType::Mod, "m", LogLevel::Info, 1, &long));
    let batch = pipeline.drain_batch(2, LogConsoleFilter::default());
    assert_eq!(batch.file_records.len(), 1);
    assert_eq!(batch.file_records[0].message.len(), 32);
    assert!(!batch.file_records[0].message.contains("TAIL"));
}

#[test]
fn tgi_parses_and_uses_dbpf_resource_id_display() {
    let tgi: Tgi = parse_tgi("0x00B1B104:0x40404000:00000001").unwrap();
    assert_eq!(
        tgi,
        ResourceId {
            type_id: 0x00B1_B104,
            group: 0x4040_4000,
            instance: 1,
        }
    );
    assert_eq!(tgi.to_string(), "00B1B104:40404000:00000001");
    assert_eq!(tgi_key(tgi), (0x00B1_B104, 0x4040_4000, 1));
}

#[test]
fn tgi_rejects_malformed_inputs() {
    assert!(matches!(
        parse_tgi("00B1B104:40404000"),
        Err(CoreError::InvalidTgiFormat(_))
    ));
    assert!(matches!(
        parse_tgi("ZZZZ:40404000:1"),
        Err(CoreError::InvalidHexComponent(_))
    ));
}

#[test]
fn runtime_property_table_validates_and_patches_floats() {
    let source = [
        RuntimePropertyRecord {
            id: 0x0100_0000,
            value_bits: 1.0_f32.to_bits(),
            auxiliary: [0; 3],
            metadata: SCALAR_FLOAT_METADATA,
        },
        RuntimePropertyRecord {
            id: 0x09AE_19D7,
            value_bits: 300.0_f32.to_bits(),
            auxiliary: [0; 3],
            metadata: SCALAR_FLOAT_METADATA,
        },
        RuntimePropertyRecord {
            id: 0x0AFB_9882,
            value_bits: 72.0_f32.to_bits(),
            auxiliary: [0; 3],
            metadata: SCALAR_FLOAT_METADATA,
        },
        RuntimePropertyRecord {
            id: 0x0FD1_6C15,
            value_bits: 200.0_f32.to_bits(),
            auxiliary: [0; 3],
            metadata: SCALAR_FLOAT_METADATA,
        },
    ];

    assert_eq!(
        validate_runtime_property_table(&source, source.len()),
        RuntimeTableStatus::Valid
    );
    assert_eq!(read_runtime_float(&source, 0x09AE_19D7), Some(300.0));

    let mut owned = source;
    assert_eq!(
        patch_runtime_float(&mut owned, source.len(), 0x09AE_19D7, 300.0, 345.0),
        RuntimeFloatPatchStatus::Applied
    );
    assert_eq!(read_runtime_float(&source, 0x09AE_19D7), Some(300.0));
    assert_eq!(read_runtime_float(&owned, 0x09AE_19D7), Some(345.0));
    assert_eq!(
        patch_runtime_float(&mut owned, source.len(), 0x09AE_19D7, 300.0, 345.0),
        RuntimeFloatPatchStatus::AlreadyApplied
    );

    let mut wrong_expected = source;
    assert_eq!(
        patch_runtime_float(&mut wrong_expected, source.len(), 0x09AE_19D7, 301.0, 345.0),
        RuntimeFloatPatchStatus::UnexpectedValue
    );
    assert_eq!(
        validate_runtime_property_table(&source, source.len() + 1),
        RuntimeTableStatus::WrongCount
    );
    assert_eq!(
        patch_runtime_float(&mut wrong_expected, source.len(), 0x1111_1111, 0.0, 1.0),
        RuntimeFloatPatchStatus::PropertyMissing
    );

    let mut wrong_type = source;
    wrong_type[1].metadata = 0x000C_0000;
    assert_eq!(
        patch_runtime_float(&mut wrong_type, source.len(), 0x09AE_19D7, 300.0, 345.0),
        RuntimeFloatPatchStatus::PropertyNotFloat
    );

    let mut unsorted = source;
    unsorted.swap(1, 2);
    assert_eq!(
        validate_runtime_property_table(&unsorted, unsorted.len()),
        RuntimeTableStatus::NotStrictlySorted
    );
}

#[test]
fn signature_scanner_handles_wildcards_ambiguity_and_unique_matches() {
    let sig = Signature::parse("8B ?? 89").unwrap();
    assert_eq!(
        sig.bytes(),
        &[
            SignatureByte::Exact(0x8B),
            SignatureByte::Wildcard,
            SignatureByte::Exact(0x89),
        ]
    );
    let bytes = [0x8B_u8, 0x01, 0x89, 0x90, 0x8B, 0xFF, 0x89];

    assert_eq!(sig.find_all(&bytes), vec![0, 4]);
    let ambiguous = sig.find_unique(&bytes);
    assert_eq!(ambiguous.status, UniqueSignatureStatus::Ambiguous);
    assert_eq!(ambiguous.match_count, 2);

    let absent = Signature::parse("DE AD BE EF").unwrap();
    assert!(absent.find_all(&bytes).is_empty());
    let not_found = absent.find_unique(&bytes);
    assert_eq!(not_found.status, UniqueSignatureStatus::NotFound);
    assert_eq!(not_found.match_count, 0);

    let unique = sig.find_unique(&bytes[..3]);
    assert_eq!(unique.status, UniqueSignatureStatus::Matched);
    assert_eq!(unique.offset, 0);
    assert_eq!(unique.match_count, 1);

    assert!(matches!(
        Signature::parse(""),
        Err(CoreError::InvalidSignature(_))
    ));
    assert!(matches!(
        Signature::parse("8B Z"),
        Err(CoreError::InvalidSignature(_))
    ));
}

#[test]
fn logging_labels_colors_and_thresholds_match_contract() {
    assert_eq!(LogSourceType::Game.as_str(), "GAME");
    assert_eq!(LogSourceType::Loader.as_str(), "LOADER");
    assert_eq!(LogSourceType::Mod.as_str(), "MOD");

    assert_eq!(LogLevel::parse("debug"), Some(LogLevel::Debug));
    assert_eq!(LogLevel::parse("Debug"), Some(LogLevel::Debug));
    assert_eq!(LogLevel::parse("warn"), Some(LogLevel::Warning));
    assert_eq!(LogLevel::parse("WARN"), Some(LogLevel::Warning));
    assert_eq!(LogLevel::parse("Warning"), Some(LogLevel::Warning));
    assert_eq!(LogLevel::parse("patch"), None);
    assert_eq!(LogLevel::parse("verbose"), None);
    assert!(LogLevel::Warning.passes_minimum(LogLevel::Info));
    assert!(LogLevel::Patch.passes_minimum(LogLevel::Info));
    assert!(!LogLevel::Trace.passes_minimum(LogLevel::Info));

    assert_eq!(
        LogLevel::Error.colored_label(),
        "\x1b[1m\x1b[31mERROR\x1b[0m"
    );
    assert_eq!(
        LogLevel::Warning.colored_label(),
        "\x1b[1m\x1b[33mWARN\x1b[0m"
    );
    assert_eq!(LogLevel::Info.colored_label(), "\x1b[32mINFO\x1b[0m");
    assert_eq!(LogLevel::Debug.colored_label(), "\x1b[36mDEBUG\x1b[0m");
    assert_eq!(LogLevel::Patch.colored_label(), "\x1b[35mPATCH\x1b[0m");
    assert_eq!(LogLevel::Trace.colored_label(), "\x1b[37mTRACE\x1b[0m");

    assert_eq!(
        LogLevel::Error.format_event(LogSourceType::Loader, "boom", false),
        "[LOADER][ERROR] boom"
    );
    assert_eq!(
        LogLevel::Error.format_event(LogSourceType::Loader, "boom", true),
        "[LOADER][\x1b[1m\x1b[31mERROR\x1b[0m] boom"
    );
}

#[test]
fn fnv1_matches_verified_openscp_table_id() {
    assert_eq!(fnv1_name_hash("openscp/strings"), 0xBF82_F7CE);
    assert_eq!(fnv1_name_hash("OpenSCP/Strings"), 0xBF82_F7CE);
}

#[test]
fn sha256_reexport_matches_standard_vector() {
    let digest_hex = hex::encode(Sha256::digest(b""));
    assert_eq!(
        digest_hex,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn try_recent_tail_returns_bounded_redacted_lines() {
    let pipe = simoder_core::DiagnosticLogPipeline::new();
    pipe.push(
        1,
        LogSourceType::Loader,
        "simoder-d3d9",
        LogLevel::Info,
        1,
        r"loaded C:\Users\alice\secret.txt",
    );
    pipe.push(
        2,
        LogSourceType::Mod,
        "simoder.ui",
        LogLevel::Warning,
        1,
        "second line",
    );
    let tail = pipe.try_recent_tail(1).unwrap();
    assert_eq!(tail.len(), 1);
    assert!(tail[0].contains("second line"));
    let all = pipe.try_recent_tail(10).unwrap();
    assert_eq!(all.len(), 2);
    assert!(!all[0].contains("alice"));
}

fn eawebkit_game_event(level: LogLevel, message: &str) -> LogRecord {
    LogRecord {
        timestamp_ms: 1,
        source_type: LogSourceType::Game,
        source_name: "EAWebKit::GameEvent".to_string(),
        level,
        thread_id: 31860,
        message: message.to_string(),
    }
}

fn eawebkit_mute_rule() -> LogMuteRule {
    LogMuteRule {
        source: Some(LogSourceType::Game),
        module: Some("EAWebKit::GameEvent".to_string()),
        text_prefix: Some("ReceiveGameEventFromClient(".to_string()),
        levels: None,
    }
}

#[test]
fn console_mute_matches_exact_source_module_prefix_and_never_warn_or_error() {
    let mut sink = ConsoleMuteSink::new(vec![eawebkit_mute_rule()], false);

    assert!(sink.mutes(&eawebkit_game_event(
        LogLevel::Debug,
        "ReceiveGameEventFromClient(237557144 null)",
    )));

    // Wrong module/source, a prefix that is not at the message start, and non-debug levels never match.
    let wrong_module = LogRecord {
        source_name: "EAWebKit::DebugLog".to_string(),
        ..eawebkit_game_event(LogLevel::Debug, "ReceiveGameEventFromClient(1 null)")
    };
    assert!(!sink.mutes(&wrong_module));
    let wrong_source = LogRecord {
        source_type: LogSourceType::Mod,
        ..eawebkit_game_event(LogLevel::Debug, "ReceiveGameEventFromClient(1 null)")
    };
    assert!(!sink.mutes(&wrong_source));
    assert!(!sink.mutes(&eawebkit_game_event(
        LogLevel::Debug,
        "before ReceiveGameEventFromClient(1 null)",
    )));
    assert!(!sink.mutes(&eawebkit_game_event(
        LogLevel::Warning,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert!(!sink.mutes(&eawebkit_game_event(
        LogLevel::Error,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert!(!sink.mutes(&eawebkit_game_event(
        LogLevel::Info,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert_eq!(sink.matched(0), 1);
    assert_eq!(sink.total_matched(), 1);

    // An explicit `info` level mutes INFO and still never mutes WARN/ERROR.
    let mut info_sink = ConsoleMuteSink::new(
        vec![LogMuteRule {
            levels: Some(vec![LogLevel::Info]),
            ..eawebkit_mute_rule()
        }],
        false,
    );
    assert!(info_sink.mutes(&eawebkit_game_event(
        LogLevel::Info,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert!(!info_sink.mutes(&eawebkit_game_event(
        LogLevel::Debug,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert!(!info_sink.mutes(&eawebkit_game_event(
        LogLevel::Warning,
        "ReceiveGameEventFromClient(1 null)",
    )));
}

#[test]
fn console_mute_filters_console_only_and_reports_one_bounded_summary() {
    let pipeline = DiagnosticLogPipeline::new();
    pipeline.push(
        1,
        LogSourceType::Game,
        "EAWebKit::GameEvent",
        LogLevel::Debug,
        31860,
        "ReceiveGameEventFromClient(237557144 null)",
    );
    pipeline.push(
        2,
        LogSourceType::Game,
        "EAWebKit::GameEvent",
        LogLevel::Debug,
        31860,
        "SendGameEventToClient(237557144)",
    );
    pipeline.push(
        3,
        LogSourceType::Game,
        "EAWebKit::GameEvent",
        LogLevel::Warning,
        31860,
        "ReceiveGameEventFromClient(237557144 null)",
    );
    let filter = LogConsoleFilter {
        enabled: true,
        capture_game_logs: true,
        capture_loader_logs: true,
        capture_mod_logs: true,
        level: LogLevel::Debug,
    };
    let mut sink = ConsoleMuteSink::new(vec![eawebkit_mute_rule()], false);
    let batch = pipeline.drain_batch_muted(10, filter, &mut sink);

    // The file sink keeps the muted DEBUG record and the WARN record; the console drops only the muted one.
    assert_eq!(batch.file_records.len(), 3);
    assert_eq!(batch.console_records.len(), 2);
    // Only the muted DEBUG record is dropped; the WARN record with the same text stays visible.
    assert_eq!(
        batch
            .console_records
            .iter()
            .filter(|record| record.level == LogLevel::Debug)
            .count(),
        1
    );
    assert!(
        batch
            .console_records
            .iter()
            .any(|record| record.level == LogLevel::Warning)
    );
    assert_eq!(sink.matched(0), 1);
    assert_eq!(sink.total_matched(), 1);

    // With `muteInFile`, matching records leave the file sink too.
    let pipeline = DiagnosticLogPipeline::new();
    pipeline.push(
        1,
        LogSourceType::Game,
        "EAWebKit::GameEvent",
        LogLevel::Debug,
        1,
        "ReceiveGameEventFromClient(1 null)",
    );
    pipeline.push(
        2,
        LogSourceType::Game,
        "EAWebKit::GameEvent",
        LogLevel::Debug,
        1,
        "SendGameEventToClient(1)",
    );
    let mut file_sink = ConsoleMuteSink::new(vec![eawebkit_mute_rule()], true);
    let batch = pipeline.drain_batch_muted(11, filter, &mut file_sink);
    assert_eq!(batch.file_records.len(), 1);
    assert_eq!(batch.file_records[0].message, "SendGameEventToClient(1)");
    assert_eq!(batch.console_records.len(), 1);
    assert_eq!(batch.console_records[0].message, "SendGameEventToClient(1)");
}

#[test]
fn console_mute_without_rules_leaves_every_record_and_emits_no_summary() {
    let filter = LogConsoleFilter {
        enabled: true,
        capture_game_logs: true,
        capture_loader_logs: true,
        capture_mod_logs: true,
        level: LogLevel::Debug,
    };

    // No `mute` list (or an explicit empty one): nothing is muted, counted or summarised, and
    // `muteInFile` cannot hide records when no rule matches.
    for mute_in_file in [false, true] {
        let pipeline = DiagnosticLogPipeline::new();
        pipeline.push(
            1,
            LogSourceType::Game,
            "EAWebKit::GameEvent",
            LogLevel::Debug,
            1,
            "ReceiveGameEventFromClient(1 null)",
        );
        pipeline.push(
            2,
            LogSourceType::Loader,
            "simoder.logger",
            LogLevel::Warning,
            2,
            "unrelated warning",
        );
        let mut sink = ConsoleMuteSink::new(Vec::new(), mute_in_file);
        assert!(!sink.is_active());
        let batch = pipeline.drain_batch_muted(1, filter, &mut sink);
        assert_eq!(batch.file_records.len(), 2);
        assert_eq!(batch.console_records.len(), 2);
        assert_eq!(sink.total_matched(), 0);
        assert_eq!(sink.matched(0), 0);
        assert!(!sink.summary_due());
        assert_eq!(sink.take_summary(), None);
    }
}

#[test]
fn console_mute_summary_is_emitted_every_1000_matches_and_once_at_shutdown() {
    let mut sink = ConsoleMuteSink::new(vec![eawebkit_mute_rule()], false);
    assert!(!sink.summary_due());
    assert_eq!(sink.take_summary(), None);

    for _ in 0..999 {
        assert!(sink.mutes(&eawebkit_game_event(
            LogLevel::Debug,
            "ReceiveGameEventFromClient(1 null)",
        )));
    }
    assert!(!sink.summary_due());

    assert!(sink.mutes(&eawebkit_game_event(
        LogLevel::Debug,
        "ReceiveGameEventFromClient(1 null)",
    )));
    assert!(sink.summary_due());
    let summary = sink.take_summary().expect("summary due at 1000 matches");
    assert!(summary.starts_with("console-mute rule=0 matched=1000"));
    assert!(summary.contains("module=EAWebKit::GameEvent"));
    assert!(summary.len() <= simoder_core::MAX_CONSOLE_MUTE_SUMMARY_BYTES);
    assert!(!sink.summary_due());

    // Shutdown always offers one final bounded line for the remaining matches.
    for _ in 0..5 {
        sink.mutes(&eawebkit_game_event(
            LogLevel::Debug,
            "ReceiveGameEventFromClient(1 null)",
        ));
    }
    let final_summary = sink.take_summary().expect("final shutdown summary");
    assert!(final_summary.contains("matched=1005"));
}

#[test]
fn pipeline_full_hint_tracks_capacity_and_clears_after_drain() {
    let pipeline = DiagnosticLogPipeline::with_limits(2, 1);
    let filter = LogConsoleFilter::default();
    assert!(!pipeline.is_full());
    assert!(pipeline.push(1, LogSourceType::Game, "test", LogLevel::Info, 1, "a"));
    assert!(!pipeline.is_full());
    assert!(pipeline.push(2, LogSourceType::Game, "test", LogLevel::Info, 1, "b"));
    assert!(pipeline.is_full());

    // The full hint is advisory: push still drops and counts an over-capacity event.
    assert!(!pipeline.push(3, LogSourceType::Game, "test", LogLevel::Info, 1, "c"));
    assert_eq!(pipeline.total_dropped(), 1);

    let batch = pipeline.drain_batch(10, filter);
    assert_eq!(batch.dropped_before_batch, 1);
    // The overflow warning record is prepended to the one drained event record.
    assert_eq!(batch.file_records.len(), 2);
    assert!(!pipeline.is_full());
    let batch = pipeline.drain_batch(11, filter);
    assert_eq!(batch.file_records.len(), 1);
    assert!(!pipeline.is_full());
}
