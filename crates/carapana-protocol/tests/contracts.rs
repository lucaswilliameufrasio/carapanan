use carapana_protocol::*;

#[test]
fn profile_debug_is_redacted_without_changing_wire_contract() {
    let profile = Profile {
        id: "synthetic-id-sensitive".into(),
        name: "synthetic-name-sensitive".into(),
        work: WorkMode::Execute,
        autonomy: Autonomy::Ask,
        provider: "synthetic-provider-sensitive".into(),
        model: "synthetic-model-sensitive".into(),
        variant: "synthetic-variant-sensitive".into(),
    };
    let debug = format!("{profile:?}");
    assert_eq!(debug, "Profile { fields: [redacted] }");
    assert!(!debug.contains("synthetic"));
    let wire = serde_json::to_value(&profile).unwrap();
    assert_eq!(wire["name"], "synthetic-name-sensitive");
    assert_eq!(serde_json::from_value::<Profile>(wire).unwrap(), profile);
}

#[test]
fn selection_debug_is_redacted_without_changing_wire_contract() {
    let selection = Selection {
        profile: "synthetic-profile-sensitive".into(),
        work: WorkMode::Execute,
        autonomy: Autonomy::Ask,
        provider: "synthetic-provider-sensitive".into(),
        model: "synthetic-model-sensitive".into(),
        variant: "synthetic-variant-sensitive".into(),
    };
    let debug = format!("{selection:?}");
    assert_eq!(debug, "Selection { fields: [redacted] }");
    assert!(!debug.contains("synthetic"));
    let wire = serde_json::to_value(&selection).unwrap();
    assert_eq!(wire["model"], "synthetic-model-sensitive");
    assert_eq!(
        serde_json::from_value::<Selection>(wire).unwrap(),
        selection
    );
}

#[test]
fn pause_outcome_feed_has_opt_in_wire_contract() {
    let request = Envelope::new(DaemonRequest::EventsAfterWithPauseOutcomes { after_sequence: 3 });
    let request_json = serde_json::to_value(&request).unwrap();
    assert_eq!(request_json["protocol"], 3);
    assert_eq!(
        request_json["payload"]["type"],
        "events_after_with_pause_outcomes"
    );
    let response = Envelope::new(DaemonResponse::PauseOutcomeEvents {
        batch: Box::new(PauseOutcomeEventBatch {
            events: vec![PauseOutcomeEventRecord {
                sequence: 4,
                occurred_at_ms: 10,
                event: PauseOutcomeEvent::PausedForOutcome {
                    message_id: "synthetic".into(),
                    outcome: Outcome::ValidationIncomplete,
                },
            }],
            next_sequence: 4,
            has_more: false,
        }),
    });
    let json = serde_json::to_value(&response).unwrap();
    let event = &json["payload"]["batch"]["events"][0]["event"];
    assert_eq!(event["type"], "paused_for_outcome");
    assert_eq!(event["message_id"], "synthetic");
    assert_eq!(event["outcome"], "validation_incomplete");
    let decoded: Envelope<DaemonResponse> = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, response);
}

#[test]
fn pause_reason_query_is_opt_in_and_existing_v3_pause_wire_is_unchanged() {
    let old = Envelope::new(DaemonResponse::Events {
        batch: Box::new(SessionEventBatch {
            events: vec![SessionEventRecord {
                sequence: 1,
                occurred_at_ms: 1,
                event: DaemonSessionEvent::Paused,
            }],
            next_sequence: 1,
            has_more: false,
        }),
    });
    let wire = serde_json::to_value(&old).unwrap();
    assert_eq!(wire["protocol"], 3);
    assert_eq!(
        wire["payload"]["batch"]["events"][0]["event"]["type"],
        "paused"
    );
    assert!(
        wire["payload"]["batch"]["events"][0]["event"]
            .get("reason")
            .is_none()
    );
    let response = Envelope::new(DaemonResponse::PauseReason {
        event_sequence: 1,
        reason: None,
    });
    let wire = serde_json::to_value(response).unwrap();
    assert!(wire["payload"].get("reason").is_none());
}

#[test]
fn should_redact_ipc_debug_without_changing_the_wire_contract() {
    let marker = "synthetic-private-marker";
    let selection = Selection {
        profile: marker.into(),
        work: WorkMode::Execute,
        autonomy: Autonomy::Ask,
        provider: marker.into(),
        model: marker.into(),
        variant: marker.into(),
    };
    let message = QueuedMessage {
        id: marker.into(),
        text: marker.into(),
        origin: marker.into(),
        selection: selection.clone(),
    };
    let request = Envelope::new(DaemonRequest::EnqueueMessage {
        session_id: marker.into(),
        text: marker.into(),
        selection,
        origin: MessageOrigin::Cli,
    });
    for debug in [format!("{message:?}"), format!("{request:#?}")] {
        assert!(!debug.contains(marker));
        assert!(debug.contains("[redacted]"));
    }
    let wire = serde_json::to_string(&request).unwrap();
    assert!(wire.contains(marker));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&wire).unwrap(),
        request
    );
}

#[test]
fn should_round_trip_captured_messages_without_permissions_or_secret_fields() {
    let selection = Selection {
        profile: "ask".into(),
        work: WorkMode::Execute,
        autonomy: Autonomy::Ask,
        provider: "mock".into(),
        model: "gpt-mock".into(),
        variant: "default".into(),
    };
    let queued = Envelope::new(QueuedMessage {
        id: "message-1".into(),
        text: "hello".into(),
        origin: "tui".into(),
        selection,
    });
    let json = serde_json::to_string(&queued).unwrap();
    assert_eq!(queued.protocol(), PROTOCOL_VERSION);
    assert_eq!(
        serde_json::from_str::<Envelope<QueuedMessage>>(&json).unwrap(),
        queued
    );
    let mut injected: serde_json::Value = serde_json::from_str(&json).unwrap();
    injected["payload"]["selection"]["token"] = "not-a-real-token".into();
    assert!(serde_json::from_value::<Envelope<QueuedMessage>>(injected).is_err());
}

#[test]
fn should_round_trip_profile_defaults_without_permission_fields() {
    let profile = Profile {
        id: "ask-default".into(),
        name: "Perguntar".into(),
        work: WorkMode::Execute,
        autonomy: Autonomy::Ask,
        provider: "mock-provider".into(),
        model: "mock-model".into(),
        variant: "default".into(),
    };
    let json = serde_json::to_string(&Envelope::new(profile.clone())).unwrap();
    assert_eq!(
        serde_json::from_str::<Envelope<Profile>>(&json).unwrap(),
        Envelope::new(profile)
    );
    assert!(!json.contains("permission"));
    assert!(!json.contains("secret"));
    let mut injected: serde_json::Value = serde_json::from_str(&json).unwrap();
    injected["payload"]["permissions"] = serde_json::json!(["all"]);
    assert!(serde_json::from_value::<Envelope<Profile>>(injected).is_err());
}

#[test]
fn should_reject_missing_unsupported_versions_unknown_fields_and_unknown_variants() {
    for json in [
        r#"{"protocol":1,"payload":"value"}"#,
        r#"{"protocol":2,"payload":"value"}"#,
        r#"{"payload":"value"}"#,
        r#"{"protocol":3,"payload":"value","extra":true}"#,
    ] {
        assert!(serde_json::from_str::<Envelope<String>>(json).is_err());
    }
    assert!(serde_json::from_str::<Outcome>(r#""unknown""#).is_err());
    assert!(serde_json::from_str::<Autonomy>(r#""unrestricted""#).is_err());
}

#[test]
fn should_preserve_headless_exit_codes_and_typed_event_error_round_trips() {
    for (outcome, code) in [
        (Outcome::Success, 0),
        (Outcome::Failure, 2),
        (Outcome::ValidationIncomplete, 3),
        (Outcome::ApprovalPending, 4),
    ] {
        assert_eq!(outcome.exit_code(), code);
        let event = Envelope::new(SessionEvent::Completed {
            message_id: "m1".into(),
            outcome,
        });
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(
            serde_json::from_str::<Envelope<SessionEvent>>(&json).unwrap(),
            event
        );
    }
    let error = ContractError {
        code: ErrorCode::AlreadyResolved,
        message_id: None,
    };
    assert_eq!(
        serde_json::to_string(&error).unwrap(),
        r#"{"code":"already_resolved","message_id":null}"#
    );
    assert_eq!(
        serde_json::to_string(&ContractError {
            code: ErrorCode::DuplicateMessageId,
            message_id: Some("message-7".into()),
        })
        .unwrap(),
        r#"{"code":"duplicate_message_id","message_id":"message-7"}"#
    );
}

#[test]
fn should_round_trip_the_resumed_session_event() {
    let event = Envelope::new(SessionEvent::Resumed {
        message_id: "m1".into(),
    });
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(
        json,
        r#"{"protocol":3,"payload":{"type":"resumed","message_id":"m1"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<SessionEvent>>(&json).unwrap(),
        event
    );
}

#[test]
fn should_version_read_only_daemon_session_listing_and_reject_unknown_fields() {
    let request = Envelope::new(DaemonRequest::ListSessions {});
    let request_json = serde_json::to_string(&request).unwrap();
    assert_eq!(
        request_json,
        r#"{"protocol":3,"payload":{"type":"list_sessions"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&request_json).unwrap(),
        request
    );

    let response = Envelope::new(DaemonResponse::Sessions {
        sessions: vec![SessionSummary {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_count: 2,
            has_active_message: true,
            recovery_needs_revalidation: true,
            active_work_uncertain: true,
            attached_clients: 0,
            updated_at_ms: 42,
        }],
    });
    let response_json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(&response_json).unwrap(),
        response
    );
    assert!(!response_json.contains("text"));
    assert!(!response_json.contains("selection"));
    assert!(!response_json.contains("secret"));

    for invalid in [
        r#"{"protocol":1,"payload":{"type":"list_sessions"}}"#,
        r#"{"protocol":2,"payload":{"type":"list_sessions"}}"#,
        r#"{"protocol":3,"payload":{"type":"list_sessions","execute":true}}"#,
        r#"{"protocol":3,"payload":{"type":"run_command"}}"#,
    ] {
        assert!(
            serde_json::from_str::<Envelope<DaemonRequest>>(invalid).is_err(),
            "accepted invalid request: {invalid}"
        );
    }
    assert!(serde_json::from_str::<SessionSummary>(
        r#"{"session_id":"s","status":"paused","queued_count":0,"has_active_message":false,"recovery_needs_revalidation":false,"active_work_uncertain":false,"attached_clients":0,"updated_at_ms":0,"prompt":"not allowed"}"#
    )
    .is_err());
}

#[test]
fn should_contract_explicit_paused_session_creation_and_inert_message_enqueue() {
    let create = Envelope::new(DaemonRequest::CreateSession {
        workspace_path: "/private/workspace".into(),
    });
    let create_json = serde_json::to_string(&create).unwrap();
    assert_eq!(
        create_json,
        r#"{"protocol":3,"payload":{"type":"create_session","workspace_path":"/private/workspace"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&create_json).unwrap(),
        create
    );

    let selection = Selection {
        profile: "operator-choice".into(),
        work: WorkMode::Plan,
        autonomy: Autonomy::Ask,
        provider: "operator-choice".into(),
        model: "operator-choice".into(),
        variant: "default".into(),
    };
    let enqueue = Envelope::new(DaemonRequest::EnqueueMessage {
        session_id: "session-1".into(),
        text: "private prompt".into(),
        selection,
        origin: MessageOrigin::Cli,
    });
    let enqueue_json = serde_json::to_string(&enqueue).unwrap();
    assert!(enqueue_json.contains(r#""origin":"cli""#));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&enqueue_json).unwrap(),
        enqueue
    );

    let created = Envelope::new(DaemonResponse::SessionCreated {
        session_id: "session-1".into(),
    });
    let created_json = serde_json::to_string(&created).unwrap();
    assert!(!created_json.contains("/private/workspace"));

    let queued = Envelope::new(DaemonResponse::MessageQueued {
        session_id: "session-1".into(),
        message_id: "message-1".into(),
    });
    let queued_json = serde_json::to_string(&queued).unwrap();
    assert!(!queued_json.contains("private prompt"));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(&queued_json).unwrap(),
        queued
    );
}

#[test]
fn should_contract_explicit_hibernation_and_wake_as_state_only_requests() {
    let hibernate = Envelope::new(DaemonRequest::HibernateSession {
        session_id: "session-1".into(),
    });
    let hibernate_json = serde_json::to_string(&hibernate).unwrap();
    assert_eq!(
        hibernate_json,
        r#"{"protocol":3,"payload":{"type":"hibernate_session","session_id":"session-1"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&hibernate_json).unwrap(),
        hibernate
    );

    let wake = Envelope::new(DaemonRequest::WakeSession {
        session_id: "session-1".into(),
    });
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&serde_json::to_string(&wake).unwrap())
            .unwrap(),
        wake
    );

    for response in [
        DaemonResponse::SessionHibernated {
            session_id: "session-1".into(),
        },
        DaemonResponse::SessionWoken {
            session_id: "session-1".into(),
        },
    ] {
        let json = serde_json::to_string(&Envelope::new(response.clone())).unwrap();
        assert_eq!(
            serde_json::from_str::<Envelope<DaemonResponse>>(&json).unwrap(),
            Envelope::new(response)
        );
    }
}

#[test]
fn should_model_connection_scoped_attach_with_a_full_reconnect_snapshot() {
    let attach = Envelope::new(DaemonRequest::Attach {
        session_id: "session-1".into(),
    });
    let attach_json = serde_json::to_string(&attach).unwrap();
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&attach_json).unwrap(),
        attach
    );
    assert!(
        serde_json::from_str::<Envelope<DaemonRequest>>(
            r#"{"protocol":3,"payload":{"type":"detach","session_id":"spoofed"}}"#
        )
        .is_err()
    );

    let response = Envelope::new(DaemonResponse::Attached {
        snapshot: Box::new(SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![QueuedMessage {
                id: "queued-1".into(),
                text: "preserve this queued message".into(),
                origin: "tui".into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Plan,
                    autonomy: Autonomy::Ask,
                    provider: "mock".into(),
                    model: "mock-model".into(),
                    variant: "default".into(),
                },
            }],
            active_message: None,
            recovery_needs_revalidation: false,
            active_work_uncertain: false,
            attached_clients: 1,
            created_at_ms: 10,
            updated_at_ms: 11,
            event_sequence: 2,
        }),
    });
    let json = serde_json::to_string(&response).unwrap();
    assert!(json.contains("preserve this queued message"));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(&json).unwrap(),
        response
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(
            r#"{"protocol":3,"payload":{"type":"detach"}}"#
        )
        .unwrap()
        .payload,
        DaemonRequest::Detach {}
    );
}

#[test]
fn should_round_trip_derived_recovery_attention_without_free_form_details() {
    let request = Envelope::new(DaemonRequest::ListAttention {});
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&serde_json::to_string(&request).unwrap())
            .unwrap(),
        request
    );

    let response = Envelope::new(DaemonResponse::Attention {
        items: vec![AttentionItem {
            session_id: "session-1".into(),
            reason: AttentionReason::RecoveryReview,
            active_work_uncertain: true,
            updated_at_ms: 20,
            event_sequence: 4,
        }],
    });
    let json = serde_json::to_string(&response).unwrap();
    assert!(!json.contains("secret"));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(&json).unwrap(),
        response
    );
}

#[test]
fn should_expose_only_relative_paths_and_statuses_in_workspace_review_contract() {
    let request = Envelope::new(DaemonRequest::ReviewWorkspace {
        session_id: "session-1".into(),
    });
    let request_json = serde_json::to_string(&request).unwrap();
    assert_eq!(
        request_json,
        r#"{"protocol":3,"payload":{"type":"review_workspace","session_id":"session-1"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&request_json).unwrap(),
        request
    );

    let response = Envelope::new(DaemonResponse::WorkspaceReview {
        review: WorkspaceFileReview {
            files: vec![WorkspaceFileReviewItem {
                path: "src/main.rs".into(),
                status: WorkspaceFileReviewStatus::Changed,
            }],
        },
    });
    let response_json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        response_json,
        r#"{"protocol":3,"payload":{"type":"workspace_review","review":{"files":[{"path":"src/main.rs","status":"changed"}]}}}"#
    );
    assert!(!response_json.contains("digest"));
    assert!(!response_json.contains("metadata"));
    assert!(!response_json.contains("contents"));
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(&response_json).unwrap(),
        response
    );
    assert!(
        serde_json::from_str::<WorkspaceFileReviewItem>(
            r#"{"path":"src/main.rs","status":"changed","content_sha256":"not-allowed"}"#
        )
        .is_err()
    );
}

#[test]
fn should_keep_recovery_acknowledgment_and_resume_contracts_explicit_and_content_free() {
    let acknowledge = Envelope::new(DaemonRequest::AcknowledgeRecoveryPath {
        session_id: "session-1".into(),
        path: "src/main.rs".into(),
    });
    let acknowledge_json = serde_json::to_string(&acknowledge).unwrap();
    assert_eq!(
        acknowledge_json,
        r#"{"protocol":3,"payload":{"type":"acknowledge_recovery_path","session_id":"session-1","path":"src/main.rs"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&acknowledge_json).unwrap(),
        acknowledge
    );

    let resume = Envelope::new(DaemonRequest::ResumeRecovered {
        session_id: "session-1".into(),
    });
    let resume_json = serde_json::to_string(&resume).unwrap();
    assert_eq!(
        resume_json,
        r#"{"protocol":3,"payload":{"type":"resume_recovered","session_id":"session-1"}}"#
    );
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonRequest>>(&resume_json).unwrap(),
        resume
    );

    let response = Envelope::new(DaemonResponse::RecoveryPathAcknowledged {
        path: "src/main.rs".into(),
        status: WorkspaceFileReviewStatus::Changed,
    });
    let response_json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        response_json,
        r#"{"protocol":3,"payload":{"type":"recovery_path_acknowledged","path":"src/main.rs","status":"changed"}}"#
    );
    assert!(!response_json.contains("digest"));
    assert!(!response_json.contains("metadata"));
    assert!(!response_json.contains("contents"));

    assert_eq!(
        serde_json::to_string(&DaemonSessionEvent::RecoveryPathAcknowledged {
            path: "src/main.rs".into(),
            status: WorkspaceFileReviewStatus::Changed,
        })
        .unwrap(),
        r#"{"type":"recovery_path_acknowledged","path":"src/main.rs","status":"changed"}"#
    );
    assert_eq!(
        serde_json::to_string(&DaemonSessionEvent::RecoveryResumed {
            active_message_id: Some("message-1".into()),
        })
        .unwrap(),
        r#"{"type":"recovery_resumed","active_message_id":"message-1"}"#
    );
}

#[test]
fn should_round_trip_bounded_incremental_session_event_batches() {
    let batch = SessionEventBatch {
        events: vec![SessionEventRecord {
            sequence: 3,
            occurred_at_ms: 42,
            event: DaemonSessionEvent::MessageQueued {
                message: QueuedMessage {
                    id: "queued-3".into(),
                    text: "new message".into(),
                    origin: "tui".into(),
                    selection: Selection {
                        profile: "ask".into(),
                        work: WorkMode::Plan,
                        autonomy: Autonomy::Ask,
                        provider: "mock".into(),
                        model: "mock-model".into(),
                        variant: "default".into(),
                    },
                },
            },
        }],
        next_sequence: 3,
        has_more: true,
    };
    let request = Envelope::new(DaemonRequest::EventsAfter { after_sequence: 2 });
    let response = Envelope::new(DaemonResponse::Events {
        batch: Box::new(batch),
    });
    for json in [
        serde_json::to_string(&request).unwrap(),
        serde_json::to_string(&response).unwrap(),
    ] {
        assert!(json.len() < 64 * 1024);
    }
    assert_eq!(
        serde_json::from_str::<Envelope<DaemonResponse>>(
            &serde_json::to_string(&response).unwrap()
        )
        .unwrap(),
        response
    );
}
