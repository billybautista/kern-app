//! Loopback listeners. Absence of a listener is not an inspection failure.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use nix::errno::Errno;
use nix::unistd::{Pid, getpgid};
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ListenInspect {
    None,
    Pids(Vec<u32>),
    Failed { detail: String, missing_tool: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ownership {
    Owned,
    Foreign { pid: u32 },
    Gone,
    Error(String),
}

pub(crate) async fn inspect_listeners(port: u16) -> ListenInspect {
    inspect_listeners_with(&default_lsof(), port).await
}

pub(crate) async fn inspect_listeners_with(bin: &Path, port: u16) -> ListenInspect {
    let port_arg = format!("-iTCP:{port}");
    let result = Command::new(bin)
        .args(["-nP", &port_arg, "-sTCP:LISTEN", "-Fp"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await;

    let output = match result {
        Ok(output) => output,
        Err(err) => {
            return ListenInspect::Failed {
                detail: err.to_string(),
                missing_tool: err.kind() == io::ErrorKind::NotFound,
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let pids = parse_lsof_pids(&stdout);
    let code = output.status.code();

    if !pids.is_empty() && matches!(code, Some(0 | 1)) {
        return ListenInspect::Pids(pids);
    }
    if code == Some(1) && pids.is_empty() {
        return ListenInspect::None;
    }

    let detail = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "lsof exited with {}",
                code.map(|value| value.to_string())
                    .unwrap_or_else(|| "signal".to_owned())
            )
        });
    ListenInspect::Failed {
        detail,
        missing_tool: false,
    }
}

pub(crate) fn ownership(pids: &[u32], expected_pgid: u32) -> Ownership {
    if pids.is_empty() {
        return Ownership::Gone;
    }
    let mut gone = false;
    for pid in pids {
        match process_pgid(*pid) {
            Ok(pgid) if pgid == expected_pgid => {}
            Ok(_) => return Ownership::Foreign { pid: *pid },
            Err(PgLookup::Gone) => gone = true,
            Err(PgLookup::Other(message)) => return Ownership::Error(message),
        }
    }
    if gone {
        Ownership::Gone
    } else {
        Ownership::Owned
    }
}

enum PgLookup {
    Gone,
    Other(String),
}

fn process_pgid(pid: u32) -> Result<u32, PgLookup> {
    let raw = i32::try_from(pid).map_err(|_| PgLookup::Other("pid out of range".to_owned()))?;
    if raw <= 0 {
        return Err(PgLookup::Other("pid out of range".to_owned()));
    }
    match getpgid(Some(Pid::from_raw(raw))) {
        Ok(pgid) => u32::try_from(pgid.as_raw())
            .map_err(|_| PgLookup::Other("pgid out of range".to_owned())),
        Err(Errno::ESRCH) => Err(PgLookup::Gone),
        Err(err) => Err(PgLookup::Other(err.to_string())),
    }
}

fn default_lsof() -> PathBuf {
    for candidate in ["/usr/sbin/lsof", "/usr/bin/lsof"] {
        if Path::new(candidate).is_file() {
            return PathBuf::from(candidate);
        }
    }
    PathBuf::from("lsof")
}

fn parse_lsof_pids(stdout: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    for line in stdout.lines() {
        let Some(rest) = line.trim().strip_prefix('p') else {
            continue;
        };
        if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if let Ok(pid) = rest.parse::<u32>()
            && !pids.contains(&pid)
        {
            pids.push(pid);
        }
    }
    pids
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn parser_keeps_only_pid_fields() {
        let text = "p4321\nf5\np4321\np99\nnot a pid\n";
        assert_eq!(parse_lsof_pids(text), vec![4321, 99]);
    }

    #[tokio::test]
    async fn fake_lsof_distinguishes_absence_from_inspection_errors() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("lsof");
        std::fs::write(
            &bin,
            "#!/bin/sh\ncase \"$*\" in\n  *TCP:1*) exit 1 ;;\n  *TCP:2*) echo 'lsof: inspection failed' >&2; exit 2 ;;\n  *TCP:3*) printf 'p4321\\nf5\\n'; exit 0 ;;\n  *) exit 2 ;;\nesac\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin, perms).unwrap();

        assert_eq!(inspect_listeners_with(&bin, 1).await, ListenInspect::None);
        match inspect_listeners_with(&bin, 2).await {
            ListenInspect::Failed {
                missing_tool: false,
                detail,
            } => assert!(detail.contains("inspection failed"), "{detail}"),
            other => panic!("expected inspection failure, got {other:?}"),
        }
        assert_eq!(
            inspect_listeners_with(&bin, 3).await,
            ListenInspect::Pids(vec![4321])
        );
    }
}
