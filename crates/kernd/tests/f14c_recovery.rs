//! AC-1 of F-14c with the real `kernd` binary: the daemon is killed while an
//! agent works on the second task of a plan, started again, and the feature
//! goes on without repeating the finished task or leaving the old agent alive.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use agents::{AgentEvent, FakeProvider, ProviderRegistry};
use engine::{EngineConfig, EngineHandle};
use futures::{Sink, SinkExt, Stream, StreamExt};
use git::GitConfig;
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::Pid;
use protocol::{FeatureApplyWorkflowParams, FeatureCreateParams};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio_tungstenite::tungstenite::Message;

const BIN: &str = env!("CARGO_BIN_EXE_kernd");
const TOKEN: &str = "f14c-recovery-token";
const TIMEOUT: Duration = Duration::from_secs(30);

const WORKFLOW: &str = "\
name: Recovery
description: Architect and developer.
repos: setter
agents:
  - id: setter
    name: setter
    provider: claude
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: architect
    name: architect
    provider: claude
    permissions: read
    responsibility: Plan
    deliverable: plan
  - id: developer
    name: developer
    provider: claude
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: architect
    agent: architect
  - id: developer
    agent: developer
";

/// Replies to every prompt like `claude`, except that the second task hangs the
/// first time it runs, after leaving half of its work in the worktree.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
DIR="__DIR__"
if [ "${1:-}" = "--version" ]; then printf '1.2.3 (Claude Code)\n'; exit 0; fi
if [ "${1:-}" = "auth" ] && [ "${2:-}" = "status" ]; then printf 'Logged in as fixture-user\n'; exit 0; fi
plan() {
  printf '{"type":"system","subtype":"init","session_id":"s","model":"m"}\n'
  printf '{"type":"result","subtype":"success","is_error":false,"session_id":"s","result":"%s","structured_output":%s,"usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":0.0}\n' "$(printf '%s' "$1" | sed 's/"/\\"/g')" "$1"
}
reply() {
  printf '{"type":"system","subtype":"init","session_id":"s","model":"m"}\n'
  printf '{"type":"result","subtype":"success","is_error":false,"session_id":"s","result":"%s","usage":{"input_tokens":1,"output_tokens":1},"total_cost_usd":0.0}\n' "$1"
}
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*|*'"type": "user"'*)
      printf '%s\n' "$line" >> "$DIR/prompts.log"
      case "$line" in
        *'Deliverable expected: `plan`'*)
          plan '{"repos":[{"repo":"app","tasks":[{"id":"t1","title":"Primera","criteria":["AC-1"]},{"id":"t2","title":"Segunda","dependsOn":["t1"],"criteria":["AC-1"]}]}]}'
          ;;
        *'Tu task: `t1`'*)
          echo "one" > t1.txt
          reply "t1 hecho"
          ;;
        *'Tu task: `t2`'*)
          if [ ! -e "$DIR/t2.started" ]; then
            : > "$DIR/t2.started"
            echo "half" > t2.txt
            printf '%s\n' "$$" > "$DIR/t2.pid"
            sleep 600
          fi
          echo "two" > t2.txt
          reply "t2 hecho"
          ;;
        *) reply "ok" ;;
      esac
      ;;
  esac
done
"#;

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_temp_repo(dir: &Path, name: &str) -> PathBuf {
    let bare = dir.join(format!("{name}.git"));
    let repo = dir.join(name);
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Kernd Test"]);
    git_ok(&repo, &["config", "user.email", "kernd@kern.local"]);
    std::fs::write(repo.join("README.md"), "# app\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    repo
}

fn install_fake_claude(bin_dir: &Path, state_dir: &Path) {
    std::fs::create_dir_all(bin_dir).unwrap();
    std::fs::create_dir_all(state_dir).unwrap();
    let script = FAKE_CLAUDE.replace("__DIR__", &state_dir.to_string_lossy());
    let path = bin_dir.join("claude");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn brief_turn() -> String {
    let brief = json!({
        "affectedRepos": [{"repo": "app", "reason": "Cambia app", "changes": ["Algo"]}],
        "summary": "Implementa el cambio pedido.",
        "useCases": [
            {"title": "Principal", "description": "Funciona", "edgeCase": false},
            {"title": "Vacío", "description": "Rechaza vacío", "edgeCase": true}
        ],
        "acceptanceCriteria": [{"id": "AC-1", "statement": "Uno", "verification": "manual"}],
        "questions": []
    });
    serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: brief.to_string(),
        structured_output: Some(brief),
    })
    .unwrap()
}

/// A workspace whose feature has an approved brief, an applied workflow and a
/// plan with two tasks. The daemon has not started it yet.
async fn seed(data_dir: &Path, root: &Path) -> String {
    let repo = init_temp_repo(root, "app");
    let store = Store::open(&data_dir.join("kern.db")).await.unwrap();
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "F14c".to_owned(),
            root_path: Some(root.to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let setter = FakeProvider::from_jsonl_turns(vec![brief_turn()]).with_id("claude");
    setter.share_turns_across_sessions();
    let mut config = EngineConfig::new(
        store.clone(),
        ProviderRegistry::new(vec![Arc::new(setter)]),
        GitConfig::new(root.join("seed-worktrees")),
    );
    config.setter_provider = Some("claude".to_owned());
    config.data_dir = data_dir.to_path_buf();
    let engine = EngineHandle::new(config);
    let feature = engine
        .create_feature(FeatureCreateParams {
            workspace_id: workspace.workspace.id,
            title: "Recuperación".to_owned(),
            description: "Feature de prueba.".to_owned(),
            attachments: None,
        })
        .await
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while store
        .find_pending_task(&feature.id, "brief")
        .await
        .unwrap()
        .is_none()
    {
        assert!(Instant::now() < deadline, "the brief never came");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.brief_approve(&feature.id, 1).await.unwrap();
    engine
        .apply_workflow(FeatureApplyWorkflowParams {
            feature_id: feature.id.clone(),
            yaml: Some(WORKFLOW.to_owned()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    drop(engine);
    feature.id
}

struct Running {
    child: Child,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(data_dir: &Path, bin_dir: &Path) -> Running {
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut child = Command::new(BIN)
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--worktrees-dir")
        .arg(data_dir.join("worktrees"))
        .arg("--token")
        .arg(TOKEN)
        .env("PATH", path)
        .env_remove("KERND_TOKEN")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut reader = BufReader::new(stdout);
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        let mut rest = String::new();
        while reader.read_line(&mut rest).is_ok_and(|n| n > 0) {
            rest.clear();
        }
    });
    let line = rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
        let _ = child.kill();
        panic!("kernd did not print the ready line in time");
    });
    let ready: Value = serde_json::from_str(line.trim()).unwrap();
    let port = u16::try_from(ready["port"].as_u64().unwrap()).unwrap();
    Running { child, port }
}

async fn call<T>(socket: &mut T, id: i64, method: &str, params: Option<Value>) -> Value
where
    T: Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let mut payload = json!({"jsonrpc": "2.0", "id": id, "method": method});
    if let Some(params) = params {
        payload["params"] = params;
    }
    socket
        .send(Message::text(payload.to_string()))
        .await
        .unwrap();
    loop {
        let reply = tokio::time::timeout(TIMEOUT, socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = reply else {
            continue;
        };
        let value: Value = serde_json::from_str(text.as_str()).unwrap();
        if value["id"] == json!(id) {
            return value;
        }
    }
}

async fn connect(
    port: u16,
) -> impl Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
+ Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
+ Unpin {
    let url = format!("ws://127.0.0.1:{port}/ws?token={TOKEN}");
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let handshake = call(
        &mut socket,
        0,
        "handshake",
        Some(json!({"protocolVersion": protocol::PROTOCOL_VERSION})),
    )
    .await;
    assert!(handshake.get("result").is_some(), "{handshake}");
    socket
}

async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn is_alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None).is_ok()
}

/// Kills the hanging agent of a failed run, so the test never leaves it behind.
struct AgentGuard(PathBuf);

impl Drop for AgentGuard {
    fn drop(&mut self) {
        if let Ok(text) = std::fs::read_to_string(&self.0)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }
}

async fn feature_status(
    socket: &mut (
             impl Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
             + Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
             + Unpin
         ),
    id: &str,
) -> String {
    let reply = call(socket, 7, "feature.get", Some(json!({"featureId": id}))).await;
    reply["result"]["status"].as_str().unwrap_or("?").to_owned()
}

#[tokio::test]
async fn a_kernd_killed_mid_task_continues_with_that_task_and_leaves_no_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let bin_dir = dir.path().join("bin");
    let state_dir = dir.path().join("agent-state");
    install_fake_claude(&bin_dir, &state_dir);
    let feature_id = seed(&data_dir, dir.path()).await;
    let _guard = AgentGuard(state_dir.join("t2.pid"));

    let first = start(&data_dir, &bin_dir);
    let mut socket = connect(first.port).await;
    let started = call(
        &mut socket,
        1,
        "feature.start",
        Some(json!({"featureId": feature_id})),
    )
    .await;
    assert!(started.get("result").is_some(), "{started}");
    let deadline = Instant::now() + TIMEOUT;
    while !state_dir.join("t2.pid").exists() {
        if Instant::now() > deadline {
            let detail = call(
                &mut socket,
                9,
                "feature.get",
                Some(json!({"featureId": feature_id})),
            )
            .await;
            let prompts =
                std::fs::read_to_string(state_dir.join("prompts.log")).unwrap_or_default();
            panic!(
                "the second task never started: {detail}\n{}",
                prompts.chars().take(3000).collect::<String>()
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let agent_pid: i32 = std::fs::read_to_string(state_dir.join("t2.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(is_alive(agent_pid));

    // Only the daemon this test launched is killed.
    let mut first = first;
    kill(
        Pid::from_raw(i32::try_from(first.child.id()).unwrap()),
        Signal::SIGKILL,
    )
    .unwrap();
    first.child.wait().unwrap();
    drop(socket);
    assert!(is_alive(agent_pid), "the agent outlives its daemon");

    let second = start(&data_dir, &bin_dir);
    let mut socket = connect(second.port).await;
    let mut status = String::new();
    let deadline = Instant::now() + TIMEOUT;
    while status != "completed" {
        assert!(
            Instant::now() < deadline,
            "the feature never completed; last status {status}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        status = feature_status(&mut socket, &feature_id).await;
    }

    wait_for("the orphan agent to be stopped", || !is_alive(agent_pid)).await;
    let prompts = std::fs::read_to_string(state_dir.join("prompts.log")).unwrap();
    let count = |needle: &str| prompts.lines().filter(|line| line.contains(needle)).count();
    assert_eq!(count("Tu task: `t1`"), 1, "a finished task is not repeated");
    assert_eq!(count("Tu task: `t2`"), 2, "the interrupted task runs again");
    let retry = prompts
        .lines()
        .filter(|line| line.contains("Tu task: `t2`"))
        .nth(1)
        .unwrap();
    assert!(retry.contains("interrumpió") && retry.contains("git diff"));

    let store = Store::open(&data_dir.join("kern.db")).await.unwrap();
    let worktrees = store.list_feature_worktrees(&feature_id).await.unwrap();
    let worktree = PathBuf::from(&worktrees[0].path);
    assert_eq!(
        std::fs::read_to_string(worktree.join("t1.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("t2.txt")).unwrap(),
        "two\n"
    );
    let log = git_ok(&worktree, &["log", "--format=%s", "main..HEAD"]);
    assert_eq!(
        log.lines().count(),
        0,
        "the workflow has no commit step, so the retry commits nothing: {log}"
    );
    drop(second);
}
