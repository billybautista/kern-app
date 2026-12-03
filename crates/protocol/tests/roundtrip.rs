#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Every envelope and message: Rust -> JSON equals a fixed expected JSON, and
//! JSON -> Rust gives back the same value.

use std::fmt::Debug;

use protocol::envelope::{
    ErrorResponse, JsonRpcVersion, Notification, Request, RequestId, SuccessResponse,
};
use protocol::error::{ErrorCode, RpcError};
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
        &SubscriptionResult {
            topics: vec![Topic::System, Topic::Feature("abc".into())],
        },
        json!({"topics":["system","feature:abc"]}),
    );
    for bad in ["", "feature:", "otro", "System", "feature"] {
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
    assert_eq!("".parse::<Topic>(), Err(TopicError::Empty));
    assert_eq!("feature:".parse::<Topic>(), Err(TopicError::EmptyFeatureId));
    assert_eq!("otro".parse::<Topic>(), Err(TopicError::Unknown));
    assert_eq!(Topic::System.to_string(), "system");
    assert_eq!(Topic::Feature("x".into()).to_string(), "feature:x");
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
    assert_eq!(methods::ALL.len(), 17);
    assert_eq!(notifications::SYSTEM_LOG, "system.log");
    assert_eq!(notifications::TASK_CREATED, "task.created");
    assert_eq!(notifications::TASK_RESOLVED, "task.resolved");
    assert_eq!(notifications::PROVIDERS_CHANGED, "providers.changed");
    assert_eq!(notifications::ALL.len(), 4);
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
            created_at: "2026-12-02T16:38:00Z".into(),
            updated_at: "2026-12-02T16:38:00Z".into(),
        },
        json!({
            "id":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
            "name":"Main",
            "rootPath":"/work",
            "repositories":[repo_cfg_json],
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
        },
        json!({
            "id":"01ARZ3NDEKTSV4RRFFQ69G5FAW",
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
    };
    let model_json = json!({
        "id": "claude-sonnet-4-5",
        "name": "Claude Sonnet 4.5",
        "isDefault": true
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
