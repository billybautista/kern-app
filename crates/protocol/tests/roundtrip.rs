#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Every envelope and message: Rust -> JSON equals a fixed expected JSON, and
//! JSON -> Rust gives back the same value.

use std::fmt::Debug;

use protocol::chat::{
    AgentEventInfo, AgentFileChangeKindInfo, AgentRequestKindInfo, ChatAckResult,
    ChatArchiveParams, ChatCreateParams, ChatEventParams, ChatGetParams, ChatGetResult,
    ChatInterruptParams, ChatListParams, ChatListResult, ChatMessage, ChatMessageRole,
    ChatMessageState, ChatPermission, ChatRespondDecision, ChatRespondParams, ChatSendParams,
    ChatSendResult, ChatStatus, ChatSteerDelivery, ChatSteerParams, ChatSteerResult, ChatSummary,
    ChatUpdatedParams,
};
use protocol::envelope::{
    ErrorResponse, JsonRpcVersion, Notification, Request, RequestId, SuccessResponse,
};
use protocol::error::{ErrorCode, RpcError};
use protocol::features::{
    AttachmentKindInfo, Brief, BriefAcceptanceCriterion, BriefAffectedRepo, BriefQuestion,
    BriefUseCase, BriefVersion, FeatureApplyWorkflowParams, FeatureAttachmentInput,
    FeatureBriefApproveParams, FeatureBriefMessageParams, FeatureBriefMessageResult,
    FeatureBriefParams, FeatureBriefVersionsResult, FeatureCancelParams, FeatureCreateParams,
    FeatureDeliveryInfo, FeatureDetail, FeatureDurationsInfo, FeatureEventKind, FeatureEventParams,
    FeatureIdParams, FeatureListParams, FeatureListResult, FeatureStepInfo, FeatureSummary,
    FeatureUpdatedParams, FeatureWorktreeInfo, StepExecutionStatus, VerificationMethod,
    WorktreeStateInfo,
};
use protocol::methods::{
    ClientInfo, EmptyParams, HandshakeParams, HandshakeResult, Method, Pong,
    ProtocolVersionMismatchData, SubscriptionParams, SubscriptionResult, SystemInfoResult,
};
use protocol::notifications::{LogLevel, ServerNotification, SystemLogParams};
use protocol::providers::{
    ProviderAuthState, ProviderCapabilitiesInfo, ProviderInfo, ProviderModelInfo,
    ProviderStatusNoteInfo, ProvidersChangedParams, ProvidersListResult, ProvidersRefreshResult,
};
use protocol::tasks::{
    FeatureStatus, HumanTaskItem, HumanTaskKind, HumanTaskOption, HumanTaskResponse,
    HumanTaskStatus, InboxListParams, InboxListResult, TaskCreatedParams, TaskGetParams,
    TaskResolvedParams, TaskRespondParams, TaskRespondResult,
};
use protocol::topic::{Topic, TopicError};
use protocol::workflows::{
    WorkflowIssue, WorkflowSaveTemplateParams, WorkflowStepKindInfo, WorkflowStepSummary,
    WorkflowSummary, WorkflowTemplateInfo, WorkflowTemplateSource, WorkflowTemplatesParams,
    WorkflowTemplatesResult, WorkflowValidateParams, WorkflowValidateResult,
};
use protocol::workspaces::{
    DetectedRepository, PackageManager, RepoAddParams, RepoCommands, RepoRemoveParams,
    RepoRemoveResult, RepoStack, RepositoryConfig, RepositoryInput, RepositoryUpdate,
    WorkspaceCreateParams, WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult,
    WorkspaceGetParams, WorkspaceListResult, WorkspaceSummary, WorkspaceUpdateParams,
};
use protocol::{PROTOCOL_VERSION, methods, notifications};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn roundtrip<T>(value: &T, expected: Value)
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let json = serde_json::to_value(value).unwrap();
    assert_eq!(json, expected, "Rust -> JSON");
    let back: T = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(&back, value, "JSON -> Rust");
    let text = serde_json::to_string(value).unwrap();
    let from_text: T = serde_json::from_str(&text).unwrap();
    assert_eq!(&from_text, value, "text round trip");
}

fn ids() -> Vec<(RequestId, Value)> {
    vec![
        (RequestId::Number(7), json!(7)),
        (RequestId::Number(0), json!(0)),
        (RequestId::Number(-3), json!(-3)),
        (RequestId::String("abc".into()), json!("abc")),
        (RequestId::String(String::new()), json!("")),
    ]
}

#[test]
fn protocol_version_starts_at_one() {
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[test]
fn jsonrpc_version_is_exactly_2_0() {
    roundtrip(&JsonRpcVersion::V2, json!("2.0"));
    for bad in [json!("1.0"), json!(2.0), json!("2"), Value::Null] {
        assert!(serde_json::from_value::<JsonRpcVersion>(bad).is_err());
    }
}

#[test]
fn request_ids_are_integers_or_strings_only() {
    for (id, json) in ids() {
        roundtrip(&id, json);
    }
    for bad in [
        json!(1.5),
        json!(1.0),
        json!(true),
        json!({}),
        json!([1]),
        Value::Null,
    ] {
        assert!(
            serde_json::from_value::<RequestId>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn request_with_every_kind_of_id() {
    for (id, id_json) in ids() {
        roundtrip(
            &Request {
                jsonrpc: JsonRpcVersion::V2,
                id,
                method: "ping".into(),
                params: None,
            },
            json!({"jsonrpc":"2.0","id":id_json,"method":"ping"}),
        );
    }
    roundtrip(
        &Request {
            jsonrpc: JsonRpcVersion::V2,
            id: RequestId::Number(1),
            method: "subscribe".into(),
            params: Some(json!({"topic":"system"})),
        },
        json!({"jsonrpc":"2.0","id":1,"method":"subscribe","params":{"topic":"system"}}),
    );
}

#[test]
fn success_response_with_every_kind_of_id() {
    for (id, id_json) in ids() {
        roundtrip(
            &SuccessResponse::new(id, Pong::Pong),
            json!({"jsonrpc":"2.0","id":id_json,"result":"pong"}),
        );
    }
}

#[test]
fn error_response_never_carries_result() {
    let mut cases: Vec<(Option<RequestId>, Value)> = ids()
        .into_iter()
        .map(|(id, json)| (Some(id), json))
        .collect();
    cases.push((None, Value::Null));
    for (id, id_json) in cases {
        let plain = ErrorResponse::new(id.clone(), RpcError::method_not_found("nope"));
        roundtrip(
            &plain,
            json!({
                "jsonrpc":"2.0",
                "id":id_json,
                "error":{"code":-32601,"message":"unknown method: nope"}
            }),
        );
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("result")
                .is_none()
        );

        let with_data = ErrorResponse::new(
            id,
            RpcError::new(ErrorCode::InvalidParams, "bad").with_data(json!({"field":"topic"})),
        );
        roundtrip(
            &with_data,
            json!({
                "jsonrpc":"2.0",
                "id":id_json,
                "error":{"code":-32602,"message":"bad","data":{"field":"topic"}}
            }),
        );
    }
}

#[test]
fn error_codes_have_their_integer() {
    let expected = [
        (ErrorCode::ParseError, -32700),
        (ErrorCode::InvalidRequest, -32600),
        (ErrorCode::MethodNotFound, -32601),
        (ErrorCode::InvalidParams, -32602),
        (ErrorCode::InternalError, -32603),
        (ErrorCode::HandshakeRequired, -32000),
        (ErrorCode::ProtocolVersionMismatch, -32001),
        (ErrorCode::HandshakeAlreadyCompleted, -32002),
        (ErrorCode::NotFound, -32003),
        (ErrorCode::AlreadyExists, -32004),
        (ErrorCode::InvalidPath, -32005),
        (ErrorCode::InvalidState, -32006),
        (ErrorCode::ChatBusy, -32007),
        (ErrorCode::WorkflowInvalid, -32008),
        (ErrorCode::FeatureNotReady, -32009),
        (ErrorCode::BriefVersionStale, -32010),
    ];
    assert_eq!(expected.len(), ErrorCode::ALL.len());
    for (code, number) in expected {
        assert_eq!(code.code(), number);
        assert_eq!(ErrorCode::from_code(number), Some(code));
        assert!(ErrorCode::ALL.contains(&code));
        let error = RpcError::new(code, "m");
        roundtrip(&error, json!({"code":number,"message":"m"}));
    }
    assert_eq!(ErrorCode::from_code(1), None);
    for code in ErrorCode::ALL {
        let own = (-32099..=-32000).contains(&code.code());
        let standard = [-32700, -32600, -32601, -32602, -32603].contains(&code.code());
        assert!(own || standard);
    }
}

#[test]
fn error_constructors_use_the_right_codes() {
    assert_eq!(RpcError::parse_error("x").code, -32700);
    assert_eq!(RpcError::invalid_request("x").code, -32600);
    assert_eq!(RpcError::method_not_found("x").code, -32601);
    assert_eq!(RpcError::invalid_params("x").code, -32602);
    assert_eq!(RpcError::internal_error("x").code, -32603);
    assert_eq!(RpcError::handshake_required().code, -32000);
    assert_eq!(RpcError::handshake_already_completed().code, -32002);
    assert_eq!(RpcError::not_found("x").code, -32003);
    assert_eq!(RpcError::already_exists("x").code, -32004);
    assert_eq!(RpcError::invalid_path("x").code, -32005);
    assert_eq!(RpcError::invalid_state("x").code, -32006);
    assert_eq!(RpcError::chat_busy("x").code, -32007);
    assert_eq!(RpcError::workflow_invalid("x").code, -32008);
    assert_eq!(RpcError::feature_not_ready("x").code, -32009);
    assert_eq!(RpcError::brief_version_stale("x").code, -32010);
    let mismatch = RpcError::protocol_version_mismatch(9);
    assert_eq!(mismatch.code, -32001);
    assert_eq!(
        mismatch.data,
        Some(json!({"supportedVersion":PROTOCOL_VERSION,"receivedVersion":9}))
    );
}

#[test]
fn version_mismatch_data() {
    roundtrip(
        &ProtocolVersionMismatchData {
            supported_version: 1,
            received_version: 2,
        },
        json!({"supportedVersion":1,"receivedVersion":2}),
    );
}

#[test]
fn handshake_messages() {
    roundtrip(
        &HandshakeParams {
            protocol_version: 1,
            client: None,
        },
        json!({"protocolVersion":1}),
    );
    roundtrip(
        &HandshakeParams {
            protocol_version: 1,
            client: Some(ClientInfo {
                name: "kern-app".into(),
                version: "0.1.0".into(),
            }),
        },
        json!({"protocolVersion":1,"client":{"name":"kern-app","version":"0.1.0"}}),
    );
    roundtrip(
        &HandshakeResult {
            protocol_version: 1,
            server_version: "0.1.0".into(),
        },
        json!({"protocolVersion":1,"serverVersion":"0.1.0"}),
    );
    for bad in [
        json!({}),
        json!({"protocolVersion":"1"}),
        json!({"protocolVersion":1.5}),
        json!({"protocolVersion":-1}),
        json!(null),
    ] {
        assert!(
            serde_json::from_value::<HandshakeParams>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let envelope = SuccessResponse::new(
        RequestId::Number(0),
        HandshakeResult {
            protocol_version: 1,
            server_version: "0.1.0".into(),
        },
    );
    roundtrip(
        &envelope,
        json!({"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"serverVersion":"0.1.0"}}),
    );
}

#[test]
fn ping_messages() {
    roundtrip(&EmptyParams {}, json!({}));
    for accepted in [json!({}), Value::Null] {
        assert_eq!(
            serde_json::from_value::<EmptyParams>(accepted).unwrap(),
            EmptyParams {}
        );
    }
    for rejected in [json!({"a":1}), json!([]), json!(1), json!("x")] {
        assert!(
            serde_json::from_value::<EmptyParams>(rejected.clone()).is_err(),
            "{rejected}"
        );
    }
    roundtrip(&Pong::Pong, json!("pong"));
    assert!(serde_json::from_value::<Pong>(json!("ping")).is_err());
}

#[test]
fn system_info_messages() {
    for data_dir in ["/tmp/kern", "/Users/x/Library/Application Support/Kérn"] {
        roundtrip(
            &SystemInfoResult {
                version: "0.1.0".into(),
                protocol_version: 1,
                data_dir: data_dir.into(),
                logs_dir: format!("{data_dir}/logs"),
            },
            json!({
                "version":"0.1.0",
                "protocolVersion":1,
                "dataDir":data_dir,
                "logsDir":format!("{data_dir}/logs")
            }),
        );
    }
}

#[test]
fn subscription_messages() {
    roundtrip(
        &SubscriptionParams {
            topic: Topic::System,
        },
        json!({"topic":"system"}),
    );
    roundtrip(
        &SubscriptionParams {
            topic: Topic::Feature("abc".into()),
        },
        json!({"topic":"feature:abc"}),
    );
    roundtrip(
        &SubscriptionParams {
            topic: Topic::Chat("c1".into()),
        },
        json!({"topic":"chat:c1"}),
    );
    roundtrip(
        &SubscriptionResult {
            topics: vec![
                Topic::System,
                Topic::Feature("abc".into()),
                Topic::Chat("c1".into()),
            ],
        },
        json!({"topics":["system","feature:abc","chat:c1"]}),
    );
    for bad in ["", "feature:", "chat:", "otro", "System", "feature", "chat"] {
        assert!(
            serde_json::from_value::<SubscriptionParams>(json!({"topic":bad})).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn topics_parse_and_display() {
    assert_eq!("system".parse::<Topic>(), Ok(Topic::System));
    assert_eq!(
        "feature:abc".parse::<Topic>(),
        Ok(Topic::Feature("abc".into()))
    );
    assert_eq!(
        "feature:a:b".parse::<Topic>(),
        Ok(Topic::Feature("a:b".into()))
    );
    assert_eq!("chat:c1".parse::<Topic>(), Ok(Topic::Chat("c1".into())));
    assert_eq!("".parse::<Topic>(), Err(TopicError::Empty));
    assert_eq!("feature:".parse::<Topic>(), Err(TopicError::EmptyFeatureId));
    assert_eq!("chat:".parse::<Topic>(), Err(TopicError::EmptyChatId));
    assert_eq!("otro".parse::<Topic>(), Err(TopicError::Unknown));
    assert_eq!(Topic::System.to_string(), "system");
    assert_eq!(Topic::Feature("x".into()).to_string(), "feature:x");
    assert_eq!(Topic::Chat("c1".into()).to_string(), "chat:c1");
}

#[test]
fn system_log_notification_with_every_level() {
    for (level, name) in [
        (LogLevel::Trace, "trace"),
        (LogLevel::Debug, "debug"),
        (LogLevel::Info, "info"),
        (LogLevel::Warn, "warn"),
        (LogLevel::Error, "error"),
    ] {
        let params = SystemLogParams {
            level,
            message: "hello".into(),
            target: "kernd::server".into(),
            timestamp: "2026-12-02T16:38:00Z".into(),
        };
        let params_json = json!({
            "level":name,
            "message":"hello",
            "target":"kernd::server",
            "timestamp":"2026-12-02T16:38:00Z"
        });
        roundtrip(&params, params_json.clone());
        roundtrip(
            &ServerNotification::SystemLog(params.clone()),
            json!({"method":"system.log","params":params_json}),
        );
        roundtrip(
            &Notification {
                jsonrpc: JsonRpcVersion::V2,
                method: notifications::SYSTEM_LOG.into(),
                params: params.clone(),
            },
            json!({"jsonrpc":"2.0","method":"system.log","params":params_json}),
        );
        let envelope = ServerNotification::SystemLog(params)
            .into_envelope()
            .unwrap();
        assert_eq!(
            serde_json::to_value(envelope).unwrap(),
            json!({"jsonrpc":"2.0","method":"system.log","params":params_json})
        );
    }
}

#[test]
fn notification_has_no_id() {
    let value = serde_json::to_value(Notification {
        jsonrpc: JsonRpcVersion::V2,
        method: "system.log".into(),
        params: json!({}),
    })
    .unwrap();
    assert!(value.get("id").is_none());
}

#[test]
fn method_names_are_lowercase_with_dots() {
    assert_eq!(methods::Handshake::NAME, "handshake");
    assert_eq!(methods::Ping::NAME, "ping");
    assert_eq!(methods::SystemInfo::NAME, "system.info");
    assert_eq!(methods::Subscribe::NAME, "subscribe");
    assert_eq!(methods::Unsubscribe::NAME, "unsubscribe");
    assert_eq!(methods::WorkspaceDetect::NAME, "workspace.detect");
    assert_eq!(methods::WorkspaceCreate::NAME, "workspace.create");
    assert_eq!(methods::WorkspaceList::NAME, "workspace.list");
    assert_eq!(methods::WorkspaceGet::NAME, "workspace.get");
    assert_eq!(methods::WorkspaceUpdate::NAME, "workspace.update");
    assert_eq!(methods::RepoAdd::NAME, "repo.add");
    assert_eq!(methods::RepoRemove::NAME, "repo.remove");
    assert_eq!(methods::InboxList::NAME, "inbox.list");
    assert_eq!(methods::TaskGet::NAME, "task.get");
    assert_eq!(methods::TaskRespond::NAME, "task.respond");
    assert_eq!(methods::ProvidersList::NAME, "providers.list");
    assert_eq!(methods::ProvidersRefresh::NAME, "providers.refresh");
    assert_eq!(methods::ChatCreate::NAME, "chat.create");
    assert_eq!(methods::ChatSend::NAME, "chat.send");
    assert_eq!(methods::ChatSteer::NAME, "chat.steer");
    assert_eq!(methods::ChatInterrupt::NAME, "chat.interrupt");
    assert_eq!(methods::ChatRespond::NAME, "chat.respond");
    assert_eq!(methods::ChatList::NAME, "chat.list");
    assert_eq!(methods::ChatGet::NAME, "chat.get");
    assert_eq!(methods::ChatArchive::NAME, "chat.archive");
    assert_eq!(methods::WorkflowTemplates::NAME, "workflow.templates");
    assert_eq!(methods::WorkflowValidate::NAME, "workflow.validate");
    assert_eq!(
        methods::WorkflowSaveTemplate::NAME,
        "workflow.save_template"
    );
    assert_eq!(methods::FeatureCreate::NAME, "feature.create");
    assert_eq!(
        methods::FeatureApplyWorkflow::NAME,
        "feature.apply_workflow"
    );
    assert_eq!(methods::FeatureStart::NAME, "feature.start");
    assert_eq!(methods::FeaturePause::NAME, "feature.pause");
    assert_eq!(methods::FeatureResume::NAME, "feature.resume");
    assert_eq!(methods::FeatureCancel::NAME, "feature.cancel");
    assert_eq!(methods::FeatureGet::NAME, "feature.get");
    assert_eq!(methods::FeatureList::NAME, "feature.list");
    assert_eq!(methods::FeatureBrief::NAME, "feature.brief");
    assert_eq!(
        methods::FeatureBriefVersions::NAME,
        "feature.brief_versions"
    );
    assert_eq!(methods::FeatureBriefMessage::NAME, "feature.brief_message");
    assert_eq!(methods::FeatureBriefApprove::NAME, "feature.brief_approve");
    assert_eq!(methods::TerminalOpen::NAME, "terminal.open");
    assert_eq!(methods::TerminalList::NAME, "terminal.list");
    assert_eq!(methods::TerminalRead::NAME, "terminal.read");
    assert_eq!(methods::TerminalWrite::NAME, "terminal.write");
    assert_eq!(methods::TerminalResize::NAME, "terminal.resize");
    assert_eq!(methods::TerminalClose::NAME, "terminal.close");
    assert_eq!(methods::GitDiff::NAME, "git.diff");
    assert_eq!(methods::FilesTree::NAME, "files.tree");
    assert_eq!(methods::FilesRead::NAME, "files.read");
    assert_eq!(methods::SystemActivity::NAME, "system.activity");
    assert_eq!(methods::SettingsGet::NAME, "settings.get");
    assert_eq!(methods::SettingsUpdate::NAME, "settings.update");
    assert_eq!(methods::ALL.len(), 116);
    assert_eq!(methods::FeatureSetSize::NAME, "feature.set_size");
    assert_eq!(methods::ProjectCreate::NAME, "project.create");
    assert_eq!(methods::ProjectList::NAME, "project.list");
    assert_eq!(methods::ProjectUpdate::NAME, "project.update");
    assert_eq!(methods::ProjectDelete::NAME, "project.delete");
    assert_eq!(methods::ThreadCreate::NAME, "thread.create");
    assert_eq!(methods::ThreadList::NAME, "thread.list");
    assert_eq!(methods::ThreadDelete::NAME, "thread.delete");
    assert_eq!(methods::ThreadBoard::NAME, "thread.board");
    assert_eq!(methods::ThreadBacklog::NAME, "thread.backlog");
    assert_eq!(methods::ThreadBacklogSave::NAME, "thread.backlog_save");
    assert_eq!(methods::ThreadPlanClassify::NAME, "thread.plan_classify");
    assert_eq!(methods::ThreadPlanAdvise::NAME, "thread.plan_advise");
    assert_eq!(methods::ThreadPlanRules::NAME, "thread.plan_rules");
    assert_eq!(
        methods::ThreadPlanSaveWorkflow::NAME,
        "thread.plan_save_workflow"
    );
    assert_eq!(methods::ThreadWaves::NAME, "thread.waves");
    assert_eq!(methods::ThreadDeliveryGet::NAME, "thread.delivery_get");
    assert_eq!(
        methods::ThreadDeliveryVerify::NAME,
        "thread.delivery_verify"
    );
    assert_eq!(
        methods::ThreadDeliveryApprove::NAME,
        "thread.delivery_approve"
    );
    assert_eq!(
        methods::ThreadDeliveryReject::NAME,
        "thread.delivery_reject"
    );
    assert_eq!(
        methods::ThreadBacklogMessage::NAME,
        "thread.backlog_message"
    );
    assert_eq!(
        methods::ThreadBacklogVersions::NAME,
        "thread.backlog_versions"
    );
    assert_eq!(
        methods::ThreadBacklogApprove::NAME,
        "thread.backlog_approve"
    );
    assert_eq!(methods::ThreadMove::NAME, "thread.move");
    assert_eq!(methods::ThreadCreateTask::NAME, "thread.create_task");

    assert_eq!(methods::DiagnosticsGet::NAME, "diagnostics.get");
    assert_eq!(methods::DiagnosticsExport::NAME, "diagnostics.export");
    assert_eq!(methods::FeatureSetTaskModel::NAME, "feature.set_task_model");
    assert_eq!(methods::FeaturePlannedTasks::NAME, "feature.planned_tasks");
    assert_eq!(
        methods::SettingsQueueLimitsGet::NAME,
        "settings.queue_limits.get"
    );
    assert_eq!(
        methods::SettingsQueueLimitsSet::NAME,
        "settings.queue_limits.set"
    );
    assert_eq!(notifications::SYSTEM_LOG, "system.log");
    assert_eq!(notifications::TASK_CREATED, "task.created");
    assert_eq!(notifications::TASK_RESOLVED, "task.resolved");
    assert_eq!(notifications::PROVIDERS_CHANGED, "providers.changed");
    assert_eq!(notifications::CHAT_EVENT, "chat.event");
    assert_eq!(notifications::CHAT_UPDATED, "chat.updated");
    assert_eq!(notifications::FEATURE_EVENT, "feature.event");
    assert_eq!(notifications::FEATURE_UPDATED, "feature.updated");
    assert_eq!(
        notifications::SYSTEM_ACTIVITY_CHANGED,
        "system.activity_changed"
    );
    assert_eq!(
        notifications::SYSTEM_FEATURE_FINISHED,
        "system.feature_finished"
    );
    assert_eq!(notifications::TURN_ACTIVITY, "turn.activity");
    assert_eq!(notifications::TURN_IDLE, "turn.idle");
    assert_eq!(notifications::ALL.len(), 12);
}

#[test]
fn live_turn_messages() {
    roundtrip(
        &ServerNotification::TurnActivity(protocol::TurnActivityParams {
            turn_id: "t1".into(),
            chat_id: Some("c1".into()),
            feature_id: None,
            step_id: None,
            started_at: "2026-12-09T10:00:00Z".into(),
            last_event_at: "2026-12-09T10:00:05Z".into(),
            elapsed_seconds: 7,
            idle_seconds: 2,
            state: protocol::TurnLiveState::Running,
        }),
        json!({
            "method": "turn.activity",
            "params": {
                "turnId": "t1",
                "chatId": "c1",
                "startedAt": "2026-12-09T10:00:00Z",
                "lastEventAt": "2026-12-09T10:00:05Z",
                "elapsedSeconds": 7,
                "idleSeconds": 2,
                "state": "running"
            }
        }),
    );
    roundtrip(
        &ServerNotification::TurnIdle(protocol::TurnIdleParams {
            turn_id: "t1".into(),
            chat_id: None,
            feature_id: Some("f1".into()),
            step_id: Some("dev".into()),
            started_at: "2026-12-09T10:00:00Z".into(),
            last_event_at: "2026-12-09T10:00:05Z".into(),
            elapsed_seconds: 125,
            idle_seconds: 120,
        }),
        json!({
            "method": "turn.idle",
            "params": {
                "turnId": "t1",
                "featureId": "f1",
                "stepId": "dev",
                "startedAt": "2026-12-09T10:00:00Z",
                "lastEventAt": "2026-12-09T10:00:05Z",
                "elapsedSeconds": 125,
                "idleSeconds": 120
            }
        }),
    );
    roundtrip(
        &AgentEventInfo::CommandOutputDelta {
            call_id: "cmd".into(),
            text: "one".into(),
        },
        json!({"type": "command_output_delta", "callId": "cmd", "text": "one"}),
    );
    roundtrip(
        &AgentEventInfo::PlanUpdated {
            entries: vec![protocol::PlanEntryInfo {
                text: "Read".into(),
                status: protocol::PlanStatusInfo::InProgress,
            }],
        },
        json!({"type": "plan_updated", "entries": [{"text": "Read", "status": "in_progress"}]}),
    );
}

#[test]
fn workspace_and_repo_messages() {
    let commands = RepoCommands {
        install: Some("pnpm install".into()),
        lint: Some("pnpm lint".into()),
        typecheck: Some("pnpm typecheck".into()),
        test: Some("pnpm test".into()),
        build: Some("pnpm build".into()),
        start: Some("pnpm dev".into()),
        e2e: None,
    };
    let commands_json = json!({
        "install":"pnpm install",
        "lint":"pnpm lint",
        "typecheck":"pnpm typecheck",
        "test":"pnpm test",
        "build":"pnpm build",
        "start":"pnpm dev"
    });
    roundtrip(&commands, commands_json.clone());
    roundtrip(&RepoCommands::default(), json!({}));

    for (stack, name) in [
        (RepoStack::Node, "node"),
        (RepoStack::Rust, "rust"),
        (RepoStack::Python, "python"),
        (RepoStack::Go, "go"),
        (RepoStack::Expo, "expo"),
        (RepoStack::Other, "other"),
    ] {
        roundtrip(&stack, json!(name));
    }

    for (pm, name) in [
        (PackageManager::Pnpm, "pnpm"),
        (PackageManager::Npm, "npm"),
        (PackageManager::Yarn, "yarn"),
        (PackageManager::Bun, "bun"),
        (PackageManager::Cargo, "cargo"),
        (PackageManager::Uv, "uv"),
        (PackageManager::Poetry, "poetry"),
        (PackageManager::Pipenv, "pipenv"),
        (PackageManager::Pip, "pip"),
        (PackageManager::Go, "go"),
    ] {
        roundtrip(&pm, json!(name));
    }

    let detected = DetectedRepository {
        name: "web".into(),
        path: "/work/web".into(),
        stack: RepoStack::Node,
        package_manager: Some(PackageManager::Pnpm),
        commands: commands.clone(),
        port: Some(3000),
        env_files: vec![".env".into(), ".env.local".into()],
    };
    let detected_json = json!({
        "name":"web",
        "path":"/work/web",
        "stack":"node",
        "packageManager":"pnpm",
        "commands":commands_json,
        "port":3000,
        "envFiles":[".env",".env.local"]
    });
    roundtrip(
        &WorkspaceDetectParams {
            root_path: "/work".into(),
        },
        json!({"rootPath":"/work"}),
    );
    roundtrip(
        &WorkspaceDetectResult {
            root_path: "/work".into(),
            repositories: vec![detected],
        },
        json!({"rootPath":"/work","repositories":[detected_json.clone()]}),
    );

    roundtrip(
        &WorkspaceCreateParams {
            name: "Main".into(),
            root_path: Some("/work".into()),
            repositories: Some(vec![RepositoryInput {
                name: "web".into(),
                path: "/work/web".into(),
                stack: RepoStack::Node,
                package_manager: Some(PackageManager::Pnpm),
                commands: commands.clone(),
                port: Some(3000),
                env_files: vec![".env".into(), ".env.local".into()],
            }]),
        },
        json!({
            "name":"Main",
            "rootPath":"/work",
            "repositories":[detected_json]
        }),
    );

    let repo_cfg = RepositoryConfig {
        id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
        workspace_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
        name: "web".into(),
        path: "/work/web".into(),
        stack: RepoStack::Node,
        package_manager: Some(PackageManager::Pnpm),
        commands: commands.clone(),
        port: Some(3000),
        env_files: vec![".env".into()],
        created_at: "2026-12-02T16:38:00Z".into(),
        updated_at: "2026-12-02T16:38:00Z".into(),
    };
    let repo_cfg_json = json!({
        "id":"01ARZ3NDEKTSV4RRFFQ69G5FAV",
        "workspaceId":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
        "name":"web",
        "path":"/work/web",
        "stack":"node",
        "packageManager":"pnpm",
        "commands":commands_json,
        "port":3000,
        "envFiles":[".env"],
        "createdAt":"2026-12-02T16:38:00Z",
        "updatedAt":"2026-12-02T16:38:00Z"
    });
    roundtrip(&repo_cfg, repo_cfg_json.clone());

    roundtrip(
        &WorkspaceListResult {
            workspaces: vec![WorkspaceSummary {
                id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
                name: "Main".into(),
                root_path: Some("/work".into()),
                repository_count: 1,
                created_at: "2026-12-02T16:38:00Z".into(),
                updated_at: "2026-12-02T16:38:00Z".into(),
            }],
        },
        json!({
            "workspaces":[{
                "id":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
                "name":"Main",
                "rootPath":"/work",
                "repositoryCount":1,
                "createdAt":"2026-12-02T16:38:00Z",
                "updatedAt":"2026-12-02T16:38:00Z"
            }]
        }),
    );

    roundtrip(
        &WorkspaceGetParams {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
        },
        json!({"id":"01ARZ3NDEKTSV4RRFFQ69G5FAW"}),
    );

    roundtrip(
        &WorkspaceDetail {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            name: "Main".into(),
            root_path: Some("/work".into()),
            repositories: vec![repo_cfg],
            agent_idle_timeout_seconds: 600,
            created_at: "2026-12-02T16:38:00Z".into(),
            updated_at: "2026-12-02T16:38:00Z".into(),
        },
        json!({
            "id":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "name":"Main",
            "rootPath":"/work",
            "repositories":[repo_cfg_json],
            "agentIdleTimeoutSeconds":600,
            "createdAt":"2026-12-02T16:38:00Z",
            "updatedAt":"2026-12-02T16:38:00Z"
        }),
    );

    roundtrip(
        &WorkspaceUpdateParams {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            name: Some("Renamed".into()),
            root_path: None,
            repositories: Some(vec![RepositoryUpdate {
                id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
                name: Some("frontend".into()),
                stack: Some(RepoStack::Expo),
                package_manager: Some(PackageManager::Yarn),
                commands: Some(commands),
                port: Some(8081),
                env_files: Some(vec![".env".into()]),
            }]),
            agent_idle_timeout_seconds: Some(900),
        },
        json!({
            "id":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "agentIdleTimeoutSeconds":900,
            "name":"Renamed",
            "repositories":[{
                "id":"01ARZ3NDEKTSV4RRFFQ69G5FAV",
                "name":"frontend",
                "stack":"expo",
                "packageManager":"yarn",
                "commands":commands_json,
                "port":8081,
                "envFiles":[".env"]
            }]
        }),
    );

    roundtrip(
        &RepoAddParams {
            workspace_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            project_id: None,
            path: "/work/api".into(),
            name: Some("api".into()),
            stack: Some(RepoStack::Rust),
            package_manager: Some(PackageManager::Cargo),
            commands: None,
            port: Some(8080),
            env_files: None,
        },
        json!({
            "workspaceId":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "path":"/work/api",
            "name":"api",
            "stack":"rust",
            "packageManager":"cargo",
            "port":8080
        }),
    );

    roundtrip(
        &RepoRemoveParams {
            workspace_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            repo_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
        },
        json!({
            "workspaceId":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "repoId":"01ARZ3NDEKTSV4RRFFQ69G5FAV"
        }),
    );

    roundtrip(
        &RepoRemoveResult {
            workspace_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            repo_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            removed: true,
        },
        json!({
            "workspaceId":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "repoId":"01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "removed":true
        }),
    );
}

#[test]
fn human_task_messages_and_notifications() {
    for (status, name) in [
        (FeatureStatus::Running, "running"),
        (FeatureStatus::WaitingForUser, "waiting_for_user"),
        (FeatureStatus::Paused, "paused"),
        (FeatureStatus::Blocked, "blocked"),
        (FeatureStatus::Interrupted, "interrupted"),
        (FeatureStatus::Completed, "completed"),
        (FeatureStatus::Failed, "failed"),
        (FeatureStatus::Cancelled, "cancelled"),
    ] {
        roundtrip(&status, json!(name));
    }

    for (kind, name) in [
        (HumanTaskKind::Question, "question"),
        (HumanTaskKind::Approval, "approval"),
        (HumanTaskKind::Permission, "permission"),
        (HumanTaskKind::MissingSetup, "missing_setup"),
        (HumanTaskKind::ManualVerification, "manual_verification"),
        (HumanTaskKind::DeliveryApproval, "delivery_approval"),
        (HumanTaskKind::TechnicalBlock, "technical_block"),
    ] {
        roundtrip(&kind, json!(name));
    }

    for (status, name) in [
        (HumanTaskStatus::Pending, "pending"),
        (HumanTaskStatus::Resolved, "resolved"),
        (HumanTaskStatus::Cancelled, "cancelled"),
    ] {
        roundtrip(&status, json!(name));
    }

    // InboxListParams accepts null, {}, and optional filters.
    assert_eq!(
        serde_json::from_value::<InboxListParams>(Value::Null).unwrap(),
        InboxListParams::default()
    );
    roundtrip(&InboxListParams::default(), json!({}));
    roundtrip(
        &InboxListParams {
            workspace_id: Some("ws1".into()),
            feature_id: Some("f1".into()),
        },
        json!({"workspaceId":"ws1","featureId":"f1"}),
    );
    for bad in [json!([]), json!(1), json!({"unknown":true})] {
        assert!(serde_json::from_value::<InboxListParams>(bad).is_err());
    }

    let pending_item = HumanTaskItem {
        id: "t1".into(),
        feature_id: "f1".into(),
        step: "plan_approval".into(),
        kind: HumanTaskKind::Approval,
        title: "Approve plan".into(),
        instructions_md: "Review **plan**".into(),
        options: vec![HumanTaskOption {
            id: "approve".into(),
            label: "Approve".into(),
            description: Some("Proceed to implementation".into()),
        }],
        expected_response: "Choose an option".into(),
        status: HumanTaskStatus::Pending,
        response: None,
        created_at: "2026-12-02T16:38:00.000Z".into(),
        resolved_at: None,
    };
    let pending_json = json!({
        "id":"t1",
        "featureId":"f1",
        "step":"plan_approval",
        "kind":"approval",
        "title":"Approve plan",
        "instructionsMd":"Review **plan**",
        "options":[{
            "id":"approve",
            "label":"Approve",
            "description":"Proceed to implementation"
        }],
        "expectedResponse":"Choose an option",
        "status":"pending",
        "createdAt":"2026-12-02T16:38:00.000Z"
    });
    roundtrip(&pending_item, pending_json.clone());

    roundtrip(
        &InboxListResult {
            tasks: vec![pending_item.clone()],
        },
        json!({"tasks":[pending_json.clone()]}),
    );

    roundtrip(&TaskGetParams { id: "t1".into() }, json!({"id":"t1"}));

    roundtrip(
        &TaskRespondParams {
            id: "t1".into(),
            selected_option: Some("approve".into()),
            text: Some("Looks great".into()),
            data: Some(json!({"checked":true})),
        },
        json!({
            "id":"t1",
            "selectedOption":"approve",
            "text":"Looks great",
            "data":{"checked":true}
        }),
    );

    let resolved_item = HumanTaskItem {
        status: HumanTaskStatus::Resolved,
        response: Some(HumanTaskResponse {
            selected_option: Some("approve".into()),
            text: Some("Looks great".into()),
            data: Some(json!({"checked":true})),
        }),
        resolved_at: Some("2026-12-02T16:39:00.000Z".into()),
        ..pending_item.clone()
    };
    let resolved_json = json!({
        "id":"t1",
        "featureId":"f1",
        "step":"plan_approval",
        "kind":"approval",
        "title":"Approve plan",
        "instructionsMd":"Review **plan**",
        "options":[{
            "id":"approve",
            "label":"Approve",
            "description":"Proceed to implementation"
        }],
        "expectedResponse":"Choose an option",
        "status":"resolved",
        "response":{
            "selectedOption":"approve",
            "text":"Looks great",
            "data":{"checked":true}
        },
        "createdAt":"2026-12-02T16:38:00.000Z",
        "resolvedAt":"2026-12-02T16:39:00.000Z"
    });
    roundtrip(&resolved_item, resolved_json.clone());

    let respond_result = TaskRespondResult {
        task: resolved_item.clone(),
        feature_status: FeatureStatus::Running,
        remaining_pending_tasks: 0,
    };
    let respond_result_json = json!({
        "task":resolved_json.clone(),
        "featureStatus":"running",
        "remainingPendingTasks":0
    });
    roundtrip(&respond_result, respond_result_json);

    let created_params = TaskCreatedParams { task: pending_item };
    let created_json = json!({"task":pending_json});
    roundtrip(&created_params, created_json.clone());
    roundtrip(
        &ServerNotification::TaskCreated(created_params.clone()),
        json!({"method":"task.created","params":created_json.clone()}),
    );
    let created_env = ServerNotification::TaskCreated(created_params)
        .into_envelope()
        .unwrap();
    assert_eq!(
        serde_json::to_value(created_env).unwrap(),
        json!({"jsonrpc":"2.0","method":"task.created","params":created_json})
    );

    let resolved_params = TaskResolvedParams {
        task: resolved_item,
        feature_status: FeatureStatus::Running,
        remaining_pending_tasks: 0,
    };
    let resolved_params_json = json!({
        "task":resolved_json,
        "featureStatus":"running",
        "remainingPendingTasks":0
    });
    roundtrip(&resolved_params, resolved_params_json.clone());
    roundtrip(
        &ServerNotification::TaskResolved(resolved_params.clone()),
        json!({"method":"task.resolved","params":resolved_params_json.clone()}),
    );
    let resolved_env = ServerNotification::TaskResolved(resolved_params)
        .into_envelope()
        .unwrap();
    assert_eq!(
        serde_json::to_value(resolved_env).unwrap(),
        json!({"jsonrpc":"2.0","method":"task.resolved","params":resolved_params_json})
    );
}

#[test]
fn provider_messages_and_notifications() {
    for (auth, name) in [
        (ProviderAuthState::Authenticated, "authenticated"),
        (ProviderAuthState::Unauthenticated, "unauthenticated"),
        (ProviderAuthState::Unknown, "unknown"),
    ] {
        roundtrip(&auth, json!(name));
    }

    for (note, name) in [
        (ProviderStatusNoteInfo::BinaryNotFound, "binary_not_found"),
        (
            ProviderStatusNoteInfo::VersionCheckFailed,
            "version_check_failed",
        ),
        (ProviderStatusNoteInfo::AuthCheckFailed, "auth_check_failed"),
        (
            ProviderStatusNoteInfo::AuthCheckTimedOut,
            "auth_check_timed_out",
        ),
    ] {
        roundtrip(&note, json!(name));
    }

    let caps = ProviderCapabilitiesInfo {
        live_session: true,
        resume: true,
        structured_output: true,
        steer: true,
        interrupt: true,
        interactive_permissions: true,
        token_usage: true,
        cost: true,
    };
    let caps_json = json!({
        "liveSession": true,
        "resume": true,
        "structuredOutput": true,
        "steer": true,
        "interrupt": true,
        "interactivePermissions": true,
        "tokenUsage": true,
        "cost": true
    });
    roundtrip(&caps, caps_json.clone());

    let model = ProviderModelInfo {
        id: "claude-sonnet-4-5".into(),
        name: "Claude Sonnet 4.5".into(),
        is_default: true,
        efforts: vec!["low".into(), "high".into()],
    };
    let model_json = json!({
        "id": "claude-sonnet-4-5",
        "name": "Claude Sonnet 4.5",
        "isDefault": true,
        "efforts": ["low", "high"]
    });
    roundtrip(&model, model_json.clone());

    let provider = ProviderInfo {
        id: "claude".into(),
        name: "Claude Code".into(),
        installed: true,
        version: Some("1.2.3".into()),
        authenticated: ProviderAuthState::Authenticated,
        status_note: None,
        capabilities: caps,
        models: vec![model],
        checked_at: "2026-12-02T16:38:00.000Z".into(),
    };
    let provider_json = json!({
        "id": "claude",
        "name": "Claude Code",
        "installed": true,
        "version": "1.2.3",
        "authenticated": "authenticated",
        "capabilities": caps_json,
        "models": [model_json],
        "checkedAt": "2026-12-02T16:38:00.000Z"
    });
    roundtrip(&provider, provider_json.clone());

    // ProviderInfo must never expose free-form details or local binary paths.
    let serialized_obj = serde_json::to_value(&provider).unwrap();
    let map = serialized_obj.as_object().unwrap();
    assert!(!map.contains_key("details"));
    assert!(!map.contains_key("binaryPath"));
    assert!(!map.contains_key("binary_path"));

    let missing_provider = ProviderInfo {
        id: "codex".into(),
        name: "Codex".into(),
        installed: false,
        version: None,
        authenticated: ProviderAuthState::Unknown,
        status_note: Some(ProviderStatusNoteInfo::BinaryNotFound),
        capabilities: ProviderCapabilitiesInfo {
            live_session: true,
            resume: true,
            structured_output: true,
            steer: true,
            interrupt: true,
            interactive_permissions: true,
            token_usage: true,
            cost: false,
        },
        models: vec![],
        checked_at: "2026-12-02T16:38:00.000Z".into(),
    };
    let missing_json = json!({
        "id": "codex",
        "name": "Codex",
        "installed": false,
        "authenticated": "unknown",
        "statusNote": "binary_not_found",
        "capabilities": {
            "liveSession": true,
            "resume": true,
            "structuredOutput": true,
            "steer": true,
            "interrupt": true,
            "interactivePermissions": true,
            "tokenUsage": true,
            "cost": false
        },
        "models": [],
        "checkedAt": "2026-12-02T16:38:00.000Z"
    });
    roundtrip(&missing_provider, missing_json.clone());

    roundtrip(
        &ProvidersListResult {
            providers: vec![provider.clone(), missing_provider],
            cached: true,
            checked_at: "2026-12-02T16:38:00.000Z".into(),
            expires_at: "2026-12-02T16:39:00.000Z".into(),
        },
        json!({
            "providers": [provider_json.clone(), missing_json],
            "cached": true,
            "checkedAt": "2026-12-02T16:38:00.000Z",
            "expiresAt": "2026-12-02T16:39:00.000Z"
        }),
    );

    roundtrip(
        &ProvidersRefreshResult {
            providers: vec![provider.clone()],
            changed: true,
            checked_at: "2026-12-02T16:39:01.000Z".into(),
            expires_at: "2026-12-02T16:40:01.000Z".into(),
        },
        json!({
            "providers": [provider_json.clone()],
            "changed": true,
            "checkedAt": "2026-12-02T16:39:01.000Z",
            "expiresAt": "2026-12-02T16:40:01.000Z"
        }),
    );

    let changed_params = ProvidersChangedParams {
        providers: vec![provider],
        checked_at: "2026-12-02T16:39:01.000Z".into(),
    };
    let changed_json = json!({
        "providers": [provider_json],
        "checkedAt": "2026-12-02T16:39:01.000Z"
    });
    roundtrip(&changed_params, changed_json.clone());
    roundtrip(
        &ServerNotification::ProvidersChanged(changed_params.clone()),
        json!({"method": "providers.changed", "params": changed_json.clone()}),
    );
    let changed_env = ServerNotification::ProvidersChanged(changed_params)
        .into_envelope()
        .unwrap();
    assert_eq!(
        serde_json::to_value(changed_env).unwrap(),
        json!({"jsonrpc": "2.0", "method": "providers.changed", "params": changed_json})
    );
}

#[test]
fn chat_workflow_and_feature_messages_roundtrip() {
    let summary = ChatSummary {
        id: "c1".into(),
        workspace_id: Some("ws1".into()),
        repo_id: Some("r1".into()),
        provider: "fake".into(),
        model: Some("fake-default".into()),
        effort: None,
        permission: ChatPermission::ReadOnly,
        status: ChatStatus::Idle,
        title: "Debug chat".into(),
        working_dir: "/work/api".into(),
        created_at: "2026-12-03T10:00:00.000Z".into(),
        updated_at: "2026-12-03T10:00:00.000Z".into(),
    };
    roundtrip(
        &ChatCreateParams {
            workspace_id: Some("ws1".into()),
            repo_id: Some("r1".into()),
            provider: "fake".into(),
            model: Some("fake-default".into()),
            effort: Some("high".into()),
            permission: ChatPermission::WriteWorktree,
            title: Some("Debug chat".into()),
        },
        json!({
            "workspaceId": "ws1",
            "repoId": "r1",
            "provider": "fake",
            "model": "fake-default",
            "effort": "high",
            "permission": "write_worktree",
            "title": "Debug chat"
        }),
    );
    roundtrip(
        &ChatSendParams {
            chat_id: "c1".into(),
            text: "hi".into(),
            provider: None,
            model: None,
            effort: None,
        },
        json!({"chatId": "c1", "text": "hi"}),
    );
    roundtrip(
        &ChatSendParams {
            chat_id: "c1".into(),
            text: "hi".into(),
            provider: Some("codex".into()),
            model: Some("gpt-5".into()),
            effort: None,
        },
        json!({"chatId": "c1", "text": "hi", "provider": "codex", "model": "gpt-5"}),
    );
    roundtrip(
        &ChatSendResult {
            message_id: "m1".into(),
            turn_id: "t1".into(),
        },
        json!({"messageId": "m1", "turnId": "t1"}),
    );
    roundtrip(
        &ChatSteerParams {
            chat_id: "c1".into(),
            text: "adjust".into(),
        },
        json!({"chatId": "c1", "text": "adjust"}),
    );
    roundtrip(
        &ChatSteerResult {
            message_id: "m2".into(),
            delivery: ChatSteerDelivery::Queued,
        },
        json!({"messageId": "m2", "delivery": "queued"}),
    );
    roundtrip(
        &ChatInterruptParams {
            chat_id: "c1".into(),
        },
        json!({"chatId": "c1"}),
    );
    roundtrip(&ChatAckResult {}, json!({}));
    roundtrip(
        &ChatRespondParams {
            chat_id: "c1".into(),
            request_id: "req1".into(),
            decision: ChatRespondDecision::Allow,
            text: None,
        },
        json!({"chatId": "c1", "requestId": "req1", "decision": "allow"}),
    );
    roundtrip(
        &ChatListParams {
            workspace_id: None,
            include_archived: Some(false),
        },
        json!({"includeArchived": false}),
    );
    roundtrip(
        &ChatListResult {
            chats: vec![summary.clone()],
        },
        json!({"chats": [serde_json::to_value(&summary).unwrap()]}),
    );
    roundtrip(
        &ChatGetParams {
            chat_id: "c1".into(),
            before_seq: Some(10),
            limit: Some(50),
        },
        json!({"chatId": "c1", "beforeSeq": 10, "limit": 50}),
    );
    roundtrip(
        &ChatGetResult {
            chat: summary.clone(),
            messages: vec![ChatMessage {
                id: "m1".into(),
                seq: 1,
                role: ChatMessageRole::User,
                text: "hi".into(),
                state: ChatMessageState::Final,
                created_at: "2026-12-03T10:00:00.000Z".into(),
            }],
            next_before_seq: None,
        },
        json!({
            "chat": serde_json::to_value(&summary).unwrap(),
            "messages": [{
                "id": "m1",
                "seq": 1,
                "role": "user",
                "text": "hi",
                "state": "final",
                "createdAt": "2026-12-03T10:00:00.000Z"
            }]
        }),
    );
    roundtrip(
        &ChatArchiveParams {
            chat_id: "c1".into(),
        },
        json!({"chatId": "c1"}),
    );

    let chat_ev = ChatEventParams {
        chat_id: "c1".into(),
        seq: Some(1),
        turn_id: None,
        event: AgentEventInfo::Request {
            request_id: "r1".into(),
            kind: AgentRequestKindInfo::Permission,
            title: "Run tests".into(),
            details: Some("cargo test".into()),
            payload: json!({"cmd": "cargo test"}),
        },
    };
    roundtrip(
        &ServerNotification::ChatEvent(chat_ev),
        json!({
            "method": "chat.event",
            "params": {
                "chatId": "c1",
                "seq": 1,
                "event": {
                    "type": "request",
                    "requestId": "r1",
                    "kind": "permission",
                    "title": "Run tests",
                    "details": "cargo test",
                    "payload": {"cmd": "cargo test"}
                }
            }
        }),
    );
    roundtrip(
        &AgentEventInfo::FileChanged {
            path: "a.rs".into(),
            kind: AgentFileChangeKindInfo::Modified,
        },
        json!({"type": "file_changed", "path": "a.rs", "kind": "modified"}),
    );
    roundtrip(
        &ServerNotification::ChatUpdated(ChatUpdatedParams {
            chat: summary.clone(),
        }),
        json!({"method": "chat.updated", "params": {"chat": serde_json::to_value(&summary).unwrap()}}),
    );

    // Workflows
    let wf_summary = WorkflowSummary {
        name: "Completo".into(),
        description: "Full".into(),
        steps: vec![WorkflowStepSummary {
            id: "setter".into(),
            kind: WorkflowStepKindInfo::Agent,
            label: "Setter".into(),
        }],
    };
    roundtrip(
        &WorkflowTemplatesParams {
            repo_id: Some("r1".into()),
        },
        json!({"repoId": "r1"}),
    );
    roundtrip(
        &WorkflowTemplatesResult {
            templates: vec![WorkflowTemplateInfo {
                id: "completo".into(),
                name: "Completo".into(),
                description: "Full".into(),
                source: WorkflowTemplateSource::Builtin,
                repo_id: None,
                yaml: "name: Completo".into(),
            }],
        },
        json!({
            "templates": [{
                "id": "completo",
                "name": "Completo",
                "description": "Full",
                "source": "builtin",
                "yaml": "name: Completo"
            }]
        }),
    );
    roundtrip(
        &WorkflowValidateParams {
            yaml: "name: Test".into(),
            workspace_id: Some("ws1".into()),
        },
        json!({"yaml": "name: Test", "workspaceId": "ws1"}),
    );
    roundtrip(
        &WorkflowValidateResult {
            valid: false,
            errors: vec![WorkflowIssue {
                code: "guarantee_locked".into(),
                field: "worktree".into(),
                line: 2,
                column: 1,
                message: "No se puede desactivar el aislamiento".into(),
            }],
            summary: Some(wf_summary.clone()),
        },
        json!({
            "valid": false,
            "errors": [{
                "code": "guarantee_locked",
                "field": "worktree",
                "line": 2,
                "column": 1,
                "message": "No se puede desactivar el aislamiento"
            }],
            "summary": serde_json::to_value(&wf_summary).unwrap()
        }),
    );
    roundtrip(
        &WorkflowSaveTemplateParams {
            repo_id: "r1".into(),
            name: "custom".into(),
            yaml: "name: Custom".into(),
            overwrite: Some(true),
        },
        json!({"repoId": "r1", "name": "custom", "yaml": "name: Custom", "overwrite": true}),
    );

    // Features & briefs
    roundtrip(
        &FeatureCreateParams {
            workspace_id: "ws1".into(),
            title: "F".into(),
            description: "Desc".into(),
            attachments: Some(vec![FeatureAttachmentInput {
                kind: AttachmentKindInfo::File,
                name: "a.md".into(),
                location: "/tmp/a.md".into(),
            }]),
        },
        json!({
            "workspaceId": "ws1",
            "title": "F",
            "description": "Desc",
            "attachments": [{"kind": "file", "name": "a.md", "location": "/tmp/a.md"}]
        }),
    );
    roundtrip(
        &FeatureApplyWorkflowParams {
            feature_id: "f1".into(),
            yaml: None,
            template_id: Some("completo".into()),
            draft_revision: None,
        },
        json!({"featureId": "f1", "templateId": "completo"}),
    );
    roundtrip(
        &FeatureIdParams {
            feature_id: "f1".into(),
        },
        json!({"featureId": "f1"}),
    );
    roundtrip(
        &FeatureCancelParams {
            feature_id: "f1".into(),
            reason: Some("nope".into()),
        },
        json!({"featureId": "f1", "reason": "nope"}),
    );
    roundtrip(
        &FeatureListParams {
            workspace_id: "ws1".into(),
        },
        json!({"workspaceId": "ws1"}),
    );

    let f_summary = FeatureSummary {
        id: "f1".into(),
        workspace_id: "ws1".into(),
        readable_id: "FEAT-001".into(),
        title: "F".into(),
        status: FeatureStatus::Running,
        current_step: Some("setter".into()),
        created_at: "2026-12-03T10:00:00.000Z".into(),
        updated_at: "2026-12-03T10:00:00.000Z".into(),
    };
    roundtrip(
        &FeatureListResult {
            features: vec![f_summary.clone()],
        },
        json!({"features": [serde_json::to_value(&f_summary).unwrap()]}),
    );
    roundtrip(
        &FeatureDetail {
            id: "f1".into(),
            workspace_id: "ws1".into(),
            readable_id: "FEAT-001".into(),
            title: "F".into(),
            status: FeatureStatus::Running,
            current_step: Some("setter".into()),
            created_at: "2026-12-03T10:00:00.000Z".into(),
            updated_at: "2026-12-03T10:00:00.000Z".into(),
            description: "Desc".into(),
            attachments: vec![],
            workflow: Some(wf_summary.clone()),
            steps: vec![FeatureStepInfo {
                id: "setter".into(),
                kind: WorkflowStepKindInfo::Agent,
                label: "Setter".into(),
                status: StepExecutionStatus::Done,
                cycle: 1,
            }],
            worktrees: vec![FeatureWorktreeInfo {
                repo_id: "r1".into(),
                path: "/tmp/wt".into(),
                branch: "kern/feat-001-f".into(),
                state: WorktreeStateInfo::Active,
            }],
            deliveries: vec![FeatureDeliveryInfo {
                repo_id: "r1".into(),
                commit_sha: Some("abc".into()),
                pr_url: Some("https://github.com/o/r/pull/1".into()),
            }],
            durations: FeatureDurationsInfo {
                execution_ms: 100,
                elapsed_ms: 200,
                total_ms: 300,
            },
            brief_version: Some(1),
            brief_approved_version: Some(1),
            delivery_revision: None,
            tasks: vec![],
            waiting_for: None,
            limit_wait: None,
            fallback: None,
            size: None,
            plan_queue: None,
        },
        json!({
            "id": "f1",
            "workspaceId": "ws1",
            "readableId": "FEAT-001",
            "title": "F",
            "status": "running",
            "currentStep": "setter",
            "createdAt": "2026-12-03T10:00:00.000Z",
            "updatedAt": "2026-12-03T10:00:00.000Z",
            "description": "Desc",
            "attachments": [],
            "workflow": serde_json::to_value(&wf_summary).unwrap(),
            "steps": [{"id": "setter", "kind": "agent", "label": "Setter", "status": "done", "cycle": 1}],
            "worktrees": [{"repoId": "r1", "path": "/tmp/wt", "branch": "kern/feat-001-f", "state": "active"}],
            "deliveries": [{"repoId": "r1", "commitSha": "abc", "prUrl": "https://github.com/o/r/pull/1"}],
            "durations": {"executionMs": 100, "elapsedMs": 200, "totalMs": 300},
            "briefVersion": 1,
            "briefApprovedVersion": 1
        }),
    );

    let brief_ver = BriefVersion {
        version: 1,
        brief: Brief {
            affected_repos: vec![BriefAffectedRepo {
                repo: "api".into(),
                reason: "needs endpoint".into(),
                changes: vec!["add route".into()],
            }],
            summary: "Adds endpoint".into(),
            use_cases: vec![BriefUseCase {
                title: "Happy path".into(),
                description: "Returns 200".into(),
                edge_case: false,
            }],
            acceptance_criteria: vec![BriefAcceptanceCriterion {
                id: "AC-1".into(),
                statement: "Returns 200".into(),
                verification: VerificationMethod::Integration,
            }],
            questions: vec![BriefQuestion {
                id: "q1".into(),
                question: "Auth?".into(),
                why: "Security".into(),
                options: Some(vec!["JWT".into()]),
            }],
            suggested_template: Some("solo-back".into()),
            suggested_size: None,
            size_reason: None,
            scope_risks: None,
            features_plan: None,
            developer_plan: Vec::new(),
        },
        created_at: "2026-12-03T10:00:00.000Z".into(),
        approved_at: None,
    };
    roundtrip(
        &FeatureBriefParams {
            feature_id: "f1".into(),
            version: Some(1),
        },
        json!({"featureId": "f1", "version": 1}),
    );
    roundtrip(
        &FeatureBriefVersionsResult {
            versions: vec![brief_ver.clone()],
        },
        json!({"versions": [serde_json::to_value(&brief_ver).unwrap()]}),
    );
    roundtrip(
        &FeatureBriefMessageParams {
            feature_id: "f1".into(),
            text: "Add edge case".into(),
        },
        json!({"featureId": "f1", "text": "Add edge case"}),
    );
    roundtrip(
        &FeatureBriefMessageResult { accepted: true },
        json!({"accepted": true}),
    );
    roundtrip(
        &FeatureBriefApproveParams {
            feature_id: "f1".into(),
            version: 1,
        },
        json!({"featureId": "f1", "version": 1}),
    );
    roundtrip(
        &ServerNotification::FeatureEvent(FeatureEventParams {
            feature_id: "f1".into(),
            seq: Some(2),
            kind: FeatureEventKind::StepStarted,
            turn_id: None,
            payload: json!({"stepId": "dev"}),
        }),
        json!({
            "method": "feature.event",
            "params": {
                "featureId": "f1",
                "seq": 2,
                "kind": "step_started",
                "payload": {"stepId": "dev"}
            }
        }),
    );
    roundtrip(
        &ServerNotification::FeatureUpdated(FeatureUpdatedParams {
            feature: f_summary.clone(),
        }),
        json!({"method": "feature.updated", "params": {"feature": serde_json::to_value(&f_summary).unwrap()}}),
    );
}

#[test]
fn feature_detail_carries_tasks_and_the_queue_wait_and_old_payloads_still_parse() {
    use protocol::features::{FeatureTaskInfo, TaskSizeInfo, TaskStatusInfo, WorkSlotInfo};

    let mut base = json!({
        "id": "f1", "workspaceId": "ws1", "readableId": "FEAT-001", "title": "F",
        "status": "running", "createdAt": "t", "updatedAt": "t", "description": "d",
        "attachments": [], "steps": [], "worktrees": [], "deliveries": [],
        "durations": {"executionMs": 0, "elapsedMs": 0, "totalMs": 0}
    });
    let old: FeatureDetail = serde_json::from_value(base.clone()).unwrap();
    assert!(old.tasks.is_empty() && old.waiting_for.is_none());
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("tasks") && !text.contains("waitingFor"));

    base["tasks"] = json!([{
        "stepId": "developer", "id": "t1", "repoId": "r1", "title": "Base", "size": "delicate", "status": "running"
    }]);
    base["waitingFor"] = json!("heavy");
    let detail: FeatureDetail = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(
        detail.tasks,
        vec![FeatureTaskInfo {
            step_id: "developer".to_owned(),
            id: "t1".into(),
            repo_id: "r1".into(),
            title: "Base".into(),
            size: TaskSizeInfo::Delicate,
            status: TaskStatusInfo::Running,
            provider: String::new(),
            model: None,
            model_chosen: false,
            attempts: 0,
            escalated: false,
        }]
    );
    assert_eq!(detail.waiting_for, Some(WorkSlotInfo::Heavy));
    assert!(detail.limit_wait.is_none());
    // F-12e fields are always written, so the app does not guess them.
    let written = serde_json::to_value(&detail).unwrap();
    assert_eq!(
        written["tasks"][0],
        json!({
            "stepId": "developer", "id": "t1", "repoId": "r1", "title": "Base",
            "size": "delicate", "status": "running", "provider": "",
            "modelChosen": false, "attempts": 0, "escalated": false
        })
    );
}

#[test]
fn f12e_task_models_limit_wait_and_queue_limits_round_trip() {
    use protocol::{
        FeatureSetTaskModelParams, LimitWaitInfo, QueueLimitValues, QueueLimitsResult,
        QueueLimitsSetParams,
    };

    let wait: LimitWaitInfo =
        serde_json::from_value(json!({"provider": "claude", "resetAt": "2026-12-03T06:00:00Z"}))
            .unwrap();
    assert_eq!(wait.provider, "claude");

    let clear: FeatureSetTaskModelParams =
        serde_json::from_value(json!({"featureId": "f", "repoId": "r", "taskId": "t"})).unwrap();
    assert!(clear.provider.is_none() && clear.model.is_none());
    assert!(!serde_json::to_string(&clear).unwrap().contains("provider"));

    let set: QueueLimitsSetParams = serde_json::from_value(json!({"agents": 3})).unwrap();
    assert_eq!((set.agents, set.heavy, set.reset), (Some(3), None, None));
    let values = QueueLimitValues {
        agents: 2,
        heavy: 1,
    };
    let result = QueueLimitsResult {
        current: values,
        recommended: values,
        customized: false,
        max: QueueLimitValues {
            agents: 8,
            heavy: 4,
        },
    };
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "current": {"agents": 2, "heavy": 1},
            "recommended": {"agents": 2, "heavy": 1},
            "customized": false,
            "max": {"agents": 8, "heavy": 4}
        })
    );
}

#[test]
fn a_board_card_carries_its_column_its_wait_and_the_agents_at_work() {
    use protocol::{BoardAgentInfo, BoardCard, BoardColumnInfo, BoardWaitInfo};
    let feature = FeatureSummary {
        id: "f1".into(),
        workspace_id: "ws1".into(),
        readable_id: "FEAT-001".into(),
        title: "Eventos".into(),
        status: FeatureStatus::Running,
        current_step: Some("developer".into()),
        created_at: "2026-12-09T10:00:00.000Z".into(),
        updated_at: "2026-12-09T10:00:00.000Z".into(),
    };
    let feature_json = serde_json::to_value(&feature).unwrap();
    roundtrip(
        &BoardCard {
            thread_id: "t1".into(),
            feature: feature.clone(),
            column: BoardColumnInfo::InProgress,
            waiting_for: None,
            step_label: Some("Developer".into()),
            agents: vec![
                BoardAgentInfo {
                    role: "Developer".into(),
                    provider: "claude".into(),
                    model: Some("opus".into()),
                    task: Some("API".into()),
                },
                BoardAgentInfo {
                    role: "Developer".into(),
                    provider: "codex".into(),
                    model: None,
                    task: None,
                },
            ],
            activity: Some("Bash: pnpm test".into()),
            repo_ids: vec!["r1".into()],
            subtasks_done: 1,
            subtasks_total: 2,
            pr_urls: Vec::new(),
        },
        json!({
            "threadId": "t1",
            "feature": feature_json,
            "column": "in_progress",
            "stepLabel": "Developer",
            "agents": [
                {"role": "Developer", "provider": "claude", "model": "opus", "task": "API"},
                {"role": "Developer", "provider": "codex"}
            ],
            "activity": "Bash: pnpm test",
            "repoIds": ["r1"],
            "subtasksDone": 1,
            "subtasksTotal": 2
        }),
    );
    // A task that waits for others has no agent and stays in the backlog.
    roundtrip(
        &BoardCard {
            thread_id: "t1".into(),
            feature,
            column: BoardColumnInfo::Backlog,
            waiting_for: Some(BoardWaitInfo::Dependencies),
            step_label: None,
            agents: Vec::new(),
            activity: None,
            repo_ids: Vec::new(),
            subtasks_done: 0,
            subtasks_total: 0,
            pr_urls: Vec::new(),
        },
        json!({
            "threadId": "t1",
            "feature": feature_json,
            "column": "backlog",
            "waitingFor": "dependencies",
            "repoIds": [],
            "subtasksDone": 0,
            "subtasksTotal": 0
        }),
    );
}
