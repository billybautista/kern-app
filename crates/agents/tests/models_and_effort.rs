#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use agents::{
    AgentProvider, ClaudeProvider, CodexProvider, CursorProvider, SessionRequest, TurnInput,
    build_claude_launch_plan, build_cursor_turn_plan,
};
use kern_core::EnvPolicy;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[tokio::test]
async fn each_cli_replaces_the_fallback_catalog_with_its_own() {
    let claude = ClaudeProvider::with_binary(fixture("fake-claude.sh"));
    let codex = CodexProvider::with_binary(fixture("fake-codex.sh"));
    let cursor = CursorProvider::with_binary(fixture("fake-cursor-agent.sh"));
    let providers: [(&dyn AgentProvider, &str, &[&str]); 3] = [
        (&claude, "fixture", &["low", "high"]),
        (&codex, "gpt-fixture", &["low", "high"]),
        (&cursor, "cursor-fixture", &[]),
    ];
    for (provider, id, efforts) in providers {
        assert!(!provider.models().iter().any(|model| model.id == id));
        provider.refresh_models().await;
        let models = provider.models();
        assert_eq!(models.len(), 1, "{}", provider.id());
        assert_eq!(models[0].id, id);
        assert!(models[0].is_default);
        assert_eq!(models[0].efforts, efforts);
    }
}

#[tokio::test]
async fn a_cli_that_cannot_list_models_keeps_the_fallback() {
    let provider = CodexProvider::with_binary("/nonexistent/codex");
    let before = provider.models();
    provider.refresh_models().await;
    assert_eq!(provider.models(), before);
}

#[test]
fn claude_and_cursor_take_the_effort_as_a_flag() {
    let mut request = SessionRequest::new("chat", "/work");
    let has = |args: &[String], flag: &str| args.windows(2).any(|pair| pair == [flag, "high"]);
    let claude = |request: &SessionRequest| {
        build_claude_launch_plan(request, Path::new("s"), Path::new("m"), None, None).args
    };
    let cursor = |request: &SessionRequest| build_cursor_turn_plan(request, None, "hi").args;
    assert!(!claude(&request).iter().any(|arg| arg == "--effort"));
    assert!(
        !cursor(&request)
            .iter()
            .any(|arg| arg == "--reasoning-effort")
    );

    request.effort = Some("high".to_owned());
    assert!(has(&claude(&request), "--effort"));
    assert!(has(&cursor(&request), "--reasoning-effort"));
}

#[test]
fn claude_opens_the_other_repositories_without_making_them_writable() {
    let mut request = SessionRequest::new("chat", "/work");
    request.readable_roots = vec!["/api".into(), "/web".into()];
    let plan = build_claude_launch_plan(&request, Path::new("s"), Path::new("m"), None, None);
    for root in ["/api", "/web"] {
        assert!(plan.args.windows(2).any(|pair| pair == ["--add-dir", root]));
    }
    let deny = plan.settings["permissions"]["deny"].as_array().unwrap();
    assert!(deny.iter().any(|rule| rule == "Edit"));
}

#[tokio::test]
async fn codex_takes_the_effort_in_every_turn() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    let provider = CodexProvider::with_binary(fixture("fake-codex.sh"));
    let mut request = SessionRequest::new("chat", dir.path());
    request.effort = Some("high".to_owned());
    request.env_policy = EnvPolicy::with_allowed(["FAKE_CODEX_LOG_DIR"]);
    request.env_overrides.insert(
        "FAKE_CODEX_LOG_DIR".to_owned(),
        logs.to_string_lossy().into_owned(),
    );
    let session = provider.open_session(request).await.unwrap();
    provider
        .start_turn(&session, TurnInput::new("hi"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    provider.close(session).await.unwrap();

    let sent = std::fs::read_to_string(logs.join("call_1.rpc")).unwrap();
    let turn = sent
        .lines()
        .find(|line| line.contains("turn/start"))
        .unwrap();
    assert!(turn.contains(r#""effort":"high""#), "{turn}");
}
