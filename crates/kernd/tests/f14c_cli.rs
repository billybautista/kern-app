//! F-14c: the real `kern` binary against the real `kernd` binary, both on temp
//! dirs. `kern` launches `kernd` itself, as a user's shell would.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Once;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use kern_core::{HumanTaskKind, HumanTaskOption};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use protocol::{ENDPOINT_FILE_NAME, EndpointFile};
use serde_json::{Value, json};
use store::{NewHumanTask, NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio_tungstenite::tungstenite::Message;

const KERND: &str = env!("CARGO_BIN_EXE_kernd");
const TIMEOUT: Duration = Duration::from_secs(30);

fn kern_binary() -> PathBuf {
    static BUILD: Once = Once::new();
    let path = Path::new(KERND).with_file_name("kern");
    BUILD.call_once(|| {
        if !path.exists() {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
            let status = Command::new(cargo)
                .args(["build", "-p", "cli"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(status.success(), "could not build kern");
        }
    });
    assert!(path.exists(), "kern binary not found at {}", path.display());
    path
}

/// Stops the `kernd` that `kern` launched in this test, by the pid it published.
struct Environment {
    _root: tempfile::TempDir,
    data_dir: PathBuf,
    worktrees_dir: PathBuf,
    bin_dir: PathBuf,
}

impl Environment {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("data");
        let worktrees_dir = root.path().join("worktrees");
        let bin_dir = root.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        // A `claude` that never works: the setter of a created feature must not
        // reach any real agent.
        let claude = bin_dir.join("claude");
        std::fs::write(&claude, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _root: root,
            data_dir,
            worktrees_dir,
            bin_dir,
        }
    }

    fn kern(&self, args: &[&str]) -> Command {
        let mut command = Command::new(kern_binary());
        let path = format!(
            "{}:{}",
            self.bin_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        command
            .arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--worktrees-dir")
            .arg(&self.worktrees_dir)
            .args(args)
            .env("PATH", path)
            .env("KERN_KERND_PATH", KERND)
            .env_remove("KERND_TOKEN")
            .env_remove("RUST_LOG")
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.kern(args).output().unwrap()
    }

    fn endpoint(&self) -> EndpointFile {
        serde_json::from_slice(&std::fs::read(self.data_dir.join(ENDPOINT_FILE_NAME)).unwrap())
            .unwrap()
    }

    async fn seed(&self, tasks: Vec<NewHumanTaskSpec>) -> String {
        std::fs::create_dir_all(&self.data_dir).unwrap();
        let repo = self.data_dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store = Store::open(&self.data_dir.join("kern.db")).await.unwrap();
        let workspace = store
            .create_workspace(NewWorkspace {
                name: "Pruebas".to_owned(),
                root_path: None,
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
            .unwrap()
            .workspace;
        let (feature, _) = store
            .create_running_feature_at(
                &workspace.id,
                "Con tareas",
                "",
                "implement",
                1_700_000_000_000,
            )
            .await
            .unwrap();
        for spec in tasks {
            store
                .create_human_task(
                    NewHumanTask {
                        feature_id: feature.id.clone(),
                        step: spec.step.to_owned(),
                        kind: spec.kind,
                        title: spec.title.to_owned(),
                        instructions_md: String::new(),
                        options: spec
                            .options
                            .iter()
                            .map(|id| HumanTaskOption {
                                id: (*id).to_owned(),
                                label: (*id).to_owned(),
                                description: None,
                            })
                            .collect(),
                        expected_response: String::new(),
                    },
                    None,
                )
                .await
                .unwrap();
        }
        store.close().await;
        feature.id
    }
}

struct NewHumanTaskSpec {
    step: &'static str,
    kind: HumanTaskKind,
    title: &'static str,
    options: &'static [&'static str],
}

impl Drop for Environment {
    fn drop(&mut self) {
        let Ok(bytes) = std::fs::read(self.data_dir.join(ENDPOINT_FILE_NAME)) else {
            return;
        };
        let Ok(endpoint) = serde_json::from_slice::<EndpointFile>(&bytes) else {
            return;
        };
        let pid = Pid::from_raw(endpoint.pid as i32);
        let _ = kill(pid, Signal::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(10);
        while kill(pid, None).is_ok() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = kill(pid, Signal::SIGKILL);
    }
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "kern failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn rpc_feature_list(endpoint: &EndpointFile, workspace_id: &str) -> Value {
    let url = format!(
        "ws://127.0.0.1:{}/ws?token={}",
        endpoint.port, endpoint.token
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut call = async |id: i64, method: &str, params: Value| {
        let payload = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        socket
            .send(Message::text(payload.to_string()))
            .await
            .unwrap();
        loop {
            let Message::Text(text) = tokio::time::timeout(TIMEOUT, socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
            else {
                continue;
            };
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            if value["id"] == json!(id) {
                return value;
            }
        }
    };
    call(
        0,
        "handshake",
        json!({"protocolVersion": protocol::PROTOCOL_VERSION}),
    )
    .await;
    call(1, "feature.list", json!({"workspaceId": workspace_id})).await
}

#[tokio::test]
async fn feature_new_creates_a_feature_that_feature_list_returns() {
    let env = Environment::new();
    env.seed(vec![]).await;

    let created = stdout_json(&env.run(&[
        "feature",
        "new",
        "Agregar login con Google\ncon detalle",
        "--json",
    ]));
    assert_eq!(created["title"], json!("Agregar login con Google"));
    let id = created["id"].as_str().unwrap().to_owned();

    // The kernd that `kern` launched is the one running now.
    let endpoint = env.endpoint();
    let listed = rpc_feature_list(&endpoint, created["workspaceId"].as_str().unwrap()).await;
    let features = listed["result"]["features"].as_array().unwrap();
    assert!(
        features.iter().any(|feature| feature["id"] == json!(id)),
        "{listed}"
    );

    let by_cli = stdout_json(&env.run(&["feature", "list", "--json"]));
    let readable = created["readableId"].as_str().unwrap();
    assert!(
        by_cli["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature["readableId"] == json!(readable))
    );

    let text = env.run(&["feature", "list"]);
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(
        text.contains(readable) && text.contains("Agregar login con Google"),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'));

    let status = stdout_json(&env.run(&["status", "--json"]));
    assert_eq!(status["kernd"]["pid"], json!(endpoint.pid));
}

#[tokio::test]
async fn two_clis_started_together_end_up_on_one_kernd() {
    let env = Environment::new();
    env.seed(vec![]).await;
    let children: Vec<_> = (0..4)
        .map(|_| {
            env.kern(&["status", "--json"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut pids = Vec::new();
    for child in children {
        let output = child.wait_with_output().unwrap();
        let status = stdout_json(&output);
        pids.push(status["kernd"]["pid"].as_u64().unwrap());
    }
    pids.dedup();
    assert_eq!(
        pids.len(),
        1,
        "every CLI must report the same kernd: {pids:?}"
    );
    assert_eq!(pids[0], u64::from(env.endpoint().pid));

    // And nobody else holds the data dir.
    let second = Command::new(KERND)
        .arg("--data-dir")
        .arg(&env.data_dir)
        .arg("--worktrees-dir")
        .arg(&env.worktrees_dir)
        .env("KERND_TOKEN", "another-token")
        .output()
        .unwrap();
    assert_eq!(
        second.status.code(),
        Some(i32::from(protocol::EXIT_ALREADY_RUNNING))
    );
}

#[tokio::test]
async fn approve_refuses_a_permission_and_says_the_app_answers_it() {
    let env = Environment::new();
    env.seed(vec![NewHumanTaskSpec {
        step: "implement",
        kind: HumanTaskKind::Permission,
        title: "Permitir escribir en disco",
        options: &["approve", "deny"],
    }])
    .await;

    let features = stdout_json(&env.run(&["feature", "list", "--json"]));
    let readable = features["features"][0]["readableId"]
        .as_str()
        .unwrap()
        .to_owned();

    let output = env.run(&["feature", "approve", &readable]);
    assert_eq!(output.status.code(), Some(5));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("permiso"), "{text}");
    assert!(text.contains("Permitir escribir en disco"), "{text}");
    assert!(text.contains("en la app"), "{text}");

    // Nothing was answered.
    let inbox = stdout_json(&env.run(&["inbox", "--json"]));
    assert_eq!(inbox["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["tasks"][0]["kind"], json!("permission"));
}

#[tokio::test]
async fn approve_answers_a_plan_approval_and_names_it() {
    let env = Environment::new();
    env.seed(vec![
        NewHumanTaskSpec {
            step: "plan_approval",
            kind: HumanTaskKind::Approval,
            title: "Aprobar plan técnico",
            options: &["approve", "reject"],
        },
        NewHumanTaskSpec {
            step: "implement",
            kind: HumanTaskKind::Question,
            title: "¿Qué base de datos?",
            options: &[],
        },
    ])
    .await;
    let features = stdout_json(&env.run(&["feature", "list", "--json"]));
    let readable = features["features"][0]["readableId"]
        .as_str()
        .unwrap()
        .to_owned();

    let output = env.run(&["feature", "approve", &readable.to_lowercase()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Aprobé el plan"), "{text}");
    assert!(text.contains("¿Qué base de datos?"), "{text}");

    let inbox = stdout_json(&env.run(&["inbox", "--json"]));
    let kinds: Vec<&str> = inbox["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["question"]);
}

#[tokio::test]
async fn an_unknown_feature_and_a_missing_kernd_have_their_own_exit_codes() {
    let env = Environment::new();
    env.seed(vec![]).await;
    let output = env.run(&["feature", "report", "FEAT-404"]);
    assert_eq!(output.status.code(), Some(4));

    let broken = Environment::new();
    let output = broken
        .kern(&["status", "--start-timeout-secs", "2"])
        .env("KERN_KERND_PATH", broken.data_dir.join("does-not-exist"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("KERN_KERND_PATH"));
}
