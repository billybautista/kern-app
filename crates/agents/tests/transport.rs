#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use agents::{
    AgentError, ProcessSupervisor, SpawnSpec, StdioConfig, StdioJsonRpc, StdioJsonlReader,
};
use serde_json::{Value, json};

fn spawn_python_or_sh_script(dir: &std::path::Path, script: &str) -> agents::SupervisedChild {
    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
    let mut spec = SpawnSpec::new("/bin/sh", dir);
    spec.args = vec!["-c".to_owned(), script.to_owned()];
    spec.stdin = StdioConfig::Piped;
    spec.stdout = StdioConfig::Piped;
    spec.stderr = StdioConfig::Piped;
    supervisor.spawn(spec).unwrap()
}

#[tokio::test]
async fn transport_stdio_jsonl_reads_lines_and_rejects_lines_over_limit() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
printf '{"ok":1}\n'
printf '{"big":"%0200d"}\n' 0
"#;
    let mut child = spawn_python_or_sh_script(dir.path(), script);
    let stdout = child.take_stdout().unwrap();
    let mut reader = StdioJsonlReader::new(stdout, 64);

    let first = reader.read_value().await.unwrap().unwrap();
    assert_eq!(first, json!({"ok": 1}));

    let err = reader.read_value().await.unwrap_err();
    match err {
        AgentError::LineTooLong { limit, actual } => {
            assert_eq!(limit, 64);
            assert!(actual > 64, "actual={actual}");
        }
        other => panic!("expected LineTooLong, got {other:?}"),
    }

    child.cancel().await;
}

#[tokio::test]
async fn transport_jsonrpc_supports_concurrent_requests_notifications_and_child_requests() {
    let dir = tempfile::tempdir().unwrap();
    // Pure POSIX sh + awk/sed JSON-RPC mock child process:
    // - On "echo", replies immediately with the params echoed back.
    // - On "ask_host", sends a notification AND a child->host request, waits for host's reply,
    //   and returns the host's decision as the result of "ask_host".
    let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"echo"'*)
      id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"echoed":true,"id":%s}}\n' "$id" "$id"
      ;;
    *'"method":"ask_host"'*)
      id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","method":"progress","params":{"step":"asking"}}\n'
      printf '{"jsonrpc":"2.0","id":"child-req-1","method":"confirm","params":{"action":"write"}}\n'
      IFS= read -r reply
      case "$reply" in
        *'"approved":true'*)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"host_approved":true}}\n' "$id"
          ;;
        *)
          printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"denied"}}\n' "$id"
          ;;
      esac
      ;;
    *'"method":"bye"'*)
      exit 0
      ;;
  esac
done
"#;
    let mut child = spawn_python_or_sh_script(dir.path(), script);
    let (rpc, mut channels) = StdioJsonRpc::from_child(&mut child, 4096).unwrap();

    // Concurrent outgoing requests.
    let (r1, r2) = tokio::join!(
        rpc.request("echo", Some(json!({"n": 1})), Duration::from_secs(5)),
        rpc.request("echo", Some(json!({"n": 2})), Duration::from_secs(5)),
    );
    assert_eq!(r1.unwrap()["echoed"], Value::Bool(true));
    assert_eq!(r2.unwrap()["echoed"], Value::Bool(true));

    // Bidirectional request: host calls ask_host, child notifies & asks host, host responds.
    let rpc_clone = rpc.clone();
    let ask_task = tokio::spawn(async move {
        rpc_clone
            .request("ask_host", Some(json!({})), Duration::from_secs(5))
            .await
    });

    let notif = tokio::time::timeout(Duration::from_secs(5), channels.notifications.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notif.method, "progress");
    assert_eq!(notif.params, Some(json!({"step": "asking"})));

    let child_req = tokio::time::timeout(Duration::from_secs(5), channels.requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(child_req.method, "confirm");
    child_req
        .respond_ok(json!({"approved": true}))
        .await
        .unwrap();

    let ask_result = ask_task.await.unwrap().unwrap();
    assert_eq!(ask_result, json!({"host_approved": true}));

    // Outgoing notification closes the mock child cleanly.
    rpc.notify("bye", None).await.unwrap();
    let status = child
        .wait_with_timeout(Duration::from_secs(5))
        .await
        .unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn transport_jsonrpc_enforces_per_request_timeout() {
    let dir = tempfile::tempdir().unwrap();
    // Child reads stdin forever without responding.
    let script = "while IFS= read -r line; do :; done";
    let mut child = spawn_python_or_sh_script(dir.path(), script);
    let (rpc, _channels) = StdioJsonRpc::from_child(&mut child, 4096).unwrap();

    let err = rpc
        .request("slow", None, Duration::from_millis(120))
        .await
        .unwrap_err();
    assert!(matches!(err, AgentError::Timeout(_)), "unexpected: {err:?}");
    assert_eq!(rpc.pending_count(), 0);

    child.cancel().await;
}

#[tokio::test]
async fn transport_jsonrpc_fails_all_pending_requests_immediately_when_child_dies() {
    let dir = tempfile::tempdir().unwrap();
    // Child reads two requests and immediately exits without replying to either.
    let script = r#"
IFS= read -r _
IFS= read -r _
exit 42
"#;
    let mut child = spawn_python_or_sh_script(dir.path(), script);
    let (rpc, _channels) = StdioJsonRpc::from_child(&mut child, 4096).unwrap();

    let (e1, e2) = tokio::join!(
        rpc.request("req_a", None, Duration::from_secs(10)),
        rpc.request("req_b", None, Duration::from_secs(10)),
    );

    assert!(
        matches!(e1, Err(AgentError::TransportClosed(_))),
        "expected TransportClosed for req_a, got {e1:?}"
    );
    assert!(
        matches!(e2, Err(AgentError::TransportClosed(_))),
        "expected TransportClosed for req_b, got {e2:?}"
    );

    // Subsequent requests also fail immediately without hanging.
    let e3 = rpc
        .request("req_c", None, Duration::from_secs(10))
        .await
        .unwrap_err();
    assert!(
        matches!(e3, AgentError::TransportClosed(_)),
        "expected TransportClosed for req_c, got {e3:?}"
    );

    let status = child
        .wait_with_timeout(Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(status.code(), Some(42));
}

#[tokio::test]
async fn transport_jsonrpc_fails_all_pending_requests_when_line_exceeds_limit() {
    let dir = tempfile::tempdir().unwrap();
    // Child reads two requests, then emits a line larger than max_line_bytes (64).
    let script = r#"
IFS= read -r _
IFS= read -r _
printf '{"jsonrpc":"2.0","id":1,"result":{"blob":"%0200d"}}\n' 0
sleep 10
"#;
    let mut child = spawn_python_or_sh_script(dir.path(), script);
    let (rpc, _channels) = StdioJsonRpc::from_child(&mut child, 64).unwrap();

    let (e1, e2) = tokio::join!(
        rpc.request("first", None, Duration::from_secs(10)),
        rpc.request("second", None, Duration::from_secs(10)),
    );

    assert!(
        matches!(e1, Err(AgentError::LineTooLong { limit: 64, .. })),
        "expected LineTooLong for first, got {e1:?}"
    );
    assert!(
        matches!(e2, Err(AgentError::LineTooLong { limit: 64, .. })),
        "expected LineTooLong for second, got {e2:?}"
    );

    child.cancel().await;
}
