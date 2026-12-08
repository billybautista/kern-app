#![allow(dead_code)]

//! Shared fixture helpers for the verification integration tests.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tokio::sync::MutexGuard;
use verify::{
    FunctionalSpec, Redactor, RedactorBuilder, RepoSpec, RunContext, ServiceSpec, TestVar,
};

const SERVER_PY: &str = r#"import sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port = int(sys.argv[1])
delay = float(sys.argv[2])
final = int(sys.argv[3])
log_path = sys.argv[4]
started = time.time()

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path == "/health":
            code = 503 if (time.time() - started) < delay else final
            body = b"ok" if 200 <= code < 300 else b"no"
            content_type = "text/plain"
        elif path == "/":
            code = 200
            body = b"<h1>ready</h1>"
            content_type = "text/html"
        else:
            code = 404
            body = b""
            content_type = "text/plain"
        with open(log_path, "a", encoding="utf-8") as handle:
            handle.write("%s %s\n" % (path, code))
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Content-Type", content_type)
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, fmt, *args):
        return

class Server(ThreadingHTTPServer):
    allow_reuse_address = True

Server(("127.0.0.1", port), Handler).serve_forever()
"#;

pub async fn lock_ports() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

pub fn context(root: &Path, redactor: Redactor) -> RunContext {
    let mut ctx = RunContext::new(root.join("evidence"), redactor);
    ctx.command_timeout = Duration::from_secs(8);
    ctx.health_timeout = Duration::from_secs(3);
    ctx.health_poll = Duration::from_millis(40);
    ctx.probe_timeout = Duration::from_millis(400);
    ctx.cancel_grace = Duration::from_millis(200);
    ctx
}

pub fn redactor_with(secrets: &[&str]) -> Redactor {
    let mut builder = RedactorBuilder::new();
    for secret in secrets {
        builder.add_secret(secret);
    }
    builder.build()
}

pub fn host_with_unlisted(secret: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for key in [
        "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "TMPDIR",
        "TZ",
    ] {
        if let Ok(value) = std::env::var(key) {
            map.insert(key.to_owned(), value);
        }
    }
    map.insert("UNLISTED_HOST_SECRET".to_owned(), secret.to_owned());
    map
}

pub fn repo(id: &str, worktree: &Path) -> RepoSpec {
    RepoSpec {
        id: id.to_owned(),
        worktree: worktree.to_path_buf(),
        lint: None,
        typecheck: None,
        test: None,
        build: None,
        e2e: None,
        env: BTreeMap::new(),
    }
}

pub fn service(id: &str, worktree: &Path, start: &str, port: u16) -> ServiceSpec {
    ServiceSpec {
        id: id.to_owned(),
        worktree: worktree.to_path_buf(),
        start: start.to_owned(),
        port,
        health_path: "/health".to_owned(),
        env: BTreeMap::new(),
    }
}

pub fn functional(repo_id: &str, worktree: &Path) -> FunctionalSpec {
    FunctionalSpec {
        repo_id: repo_id.to_owned(),
        worktree: worktree.to_path_buf(),
        e2e: None,
        env: BTreeMap::new(),
        base_service: None,
        api_service: None,
        test_users: Vec::new(),
        services: Vec::new(),
    }
}

pub fn user(name: &str, value: &str) -> TestVar {
    TestVar {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

pub fn python3() -> PathBuf {
    for candidate in [
        "/usr/bin/python3",
        "/opt/homebrew/bin/python3",
        "/Library/Frameworks/Python.framework/Versions/3.13/bin/python3",
    ] {
        if Path::new(candidate).is_file() {
            return PathBuf::from(candidate);
        }
    }
    PathBuf::from("python3")
}

pub fn write_server(dir: &Path) -> PathBuf {
    let path = dir.join("server.py");
    std::fs::write(&path, SERVER_PY).unwrap();
    path
}

pub fn server_command(
    python: &Path,
    script: &Path,
    port: u16,
    delay_seconds: &str,
    code: u16,
    request_log: &Path,
    pidfile: &Path,
) -> String {
    format!(
        "echo $$ > '{}'; exec '{}' '{}' {} {} {} '{}'",
        pidfile.display(),
        python.display(),
        script.display(),
        port,
        delay_seconds,
        code,
        request_log.display()
    )
}

pub fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

pub fn listening(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

pub async fn assert_port_free(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while listening(port) {
        assert!(Instant::now() < deadline, "port {port} is still listening");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

pub fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub async fn assert_dead(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while alive(pid) {
        assert!(Instant::now() < deadline, "pid {pid} is still alive");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Waits until `path` holds a complete pid. A shell creates the file when it
/// opens the redirection, before `echo` writes it, so existence alone is racy.
pub async fn wait_for_pid_file(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let parsed = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        if parsed.is_some() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub fn read_pid(path: &Path) -> u32 {
    std::fs::read_to_string(path)
        .unwrap_or_else(|_| panic!("missing pid file {}", path.display()))
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("pid file {} is not a pid", path.display()))
}

pub async fn occupy_ok(port: u16) {
    std::thread::spawn(move || {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let body = b"ok";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !listening(port) {
        assert!(
            Instant::now() < deadline,
            "foreign listener did not bind {port}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub fn http_status(port: u16) -> Option<u16> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(400)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(400)))
        .ok()?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut buf = [0u8; 80];
    let n = stream.read(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf[..n]);
    let code = text.split_whitespace().nth(1)?;
    code.parse().ok()
}

pub fn executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}
