//! `lint`, `typecheck`, `test` and `build` for each worktree.

use std::io;
use std::path::PathBuf;

use crate::VerifyError;
use crate::classify::blocked_prerequisite_line;
use crate::evidence::{relative_inside, safe_component};
use crate::process::{SpawnRequest, SupervisedProcess, WaitEnd};
use crate::types::{
    CheckEntry, CheckKind, CheckReport, OutcomeStatus, RepoCheckReport, RepoSpec, RunContext,
};

pub async fn run_checks(repos: &[RepoSpec], ctx: &RunContext) -> Result<CheckReport, VerifyError> {
    ctx.prepare_evidence()?;
    let host = ctx.host();
    let mut reports = Vec::with_capacity(repos.len());
    let mut run_diagnosis = None;

    for repo in repos {
        let mut checks = Vec::with_capacity(CheckKind::ALL.len());
        for kind in CheckKind::ALL {
            if run_diagnosis.is_some() {
                checks.push(skipped_check(kind, repo.command(kind).is_some()));
                continue;
            }
            if ctx.cancel.is_cancelled() {
                run_diagnosis = Some(ctx.redact("operación cancelada"));
                checks.push(skipped_check(kind, repo.command(kind).is_some()));
                continue;
            }
            checks.push(run_one(repo, kind, ctx, &host).await);
            if ctx.cancel.is_cancelled() && run_diagnosis.is_none() {
                run_diagnosis = Some(ctx.redact("operación cancelada"));
            }
        }
        reports.push(RepoCheckReport {
            repo_id: repo.id.clone(),
            checks,
        });
    }

    Ok(CheckReport {
        repos: reports,
        diagnosis: run_diagnosis,
    })
}

async fn run_one(
    repo: &RepoSpec,
    kind: CheckKind,
    ctx: &RunContext,
    host: &std::collections::BTreeMap<String, String>,
) -> CheckEntry {
    let Some(command) = repo.command(kind) else {
        return CheckEntry {
            kind,
            status: OutcomeStatus::NotRun,
            exit_code: None,
            log: None,
            diagnosis: None,
        };
    };

    let log_path = ctx
        .evidence_dir
        .join("checks")
        .join(safe_component(&repo.id))
        .join(format!("{}.log", kind.as_str()));
    let args = vec!["-c".to_owned(), command.to_owned()];
    let spawned = SupervisedProcess::spawn(SpawnRequest {
        program: "/bin/sh",
        args: &args,
        cwd: &repo.worktree,
        env: &repo.env,
        host_env: host,
        redactor: &ctx.redactor,
        log_path: &log_path,
        capture_stdout: false,
        tracker: ctx.processes.as_ref(),
        sandbox_profile: ctx.sandbox_profile.as_deref(),
    })
    .await;

    let mut process = match spawned {
        Ok(process) => process,
        Err(err) => return spawn_failure(kind, ctx, &log_path, &err),
    };

    let end = process
        .wait(ctx.command_timeout, &ctx.cancel, ctx.cancel_grace)
        .await;
    let log_text = std::fs::read_to_string(&log_path).unwrap_or_default();
    let log = relative_inside(&ctx.evidence_dir, &log_path);
    classify_wait(kind, end, &log_text, log)
}

fn classify_wait(kind: CheckKind, end: WaitEnd, log_text: &str, log: Option<String>) -> CheckEntry {
    match end {
        WaitEnd::Exited { code: Some(0) } => CheckEntry {
            kind,
            status: OutcomeStatus::Passed,
            exit_code: Some(0),
            log,
            diagnosis: None,
        },
        WaitEnd::Exited { code } => match blocked_prerequisite_line(log_text) {
            Some(line) => CheckEntry {
                kind,
                status: OutcomeStatus::Blocked,
                exit_code: code,
                log,
                diagnosis: Some(line.to_owned()),
            },
            None => CheckEntry {
                kind,
                status: OutcomeStatus::Failed,
                exit_code: code,
                log,
                diagnosis: None,
            },
        },
        WaitEnd::TimedOut { code } => CheckEntry {
            kind,
            status: OutcomeStatus::Failed,
            exit_code: code,
            log,
            diagnosis: Some("el comando superó el plazo".to_owned()),
        },
        WaitEnd::Cancelled { code } => CheckEntry {
            kind,
            status: OutcomeStatus::Failed,
            exit_code: code,
            log,
            diagnosis: Some("operación cancelada".to_owned()),
        },
    }
}

fn spawn_failure(
    kind: CheckKind,
    ctx: &RunContext,
    log_path: &PathBuf,
    err: &io::Error,
) -> CheckEntry {
    let line = ctx.redact(&err.to_string());
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(log_path, &line);
    let blocked = matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    );
    CheckEntry {
        kind,
        status: if blocked {
            OutcomeStatus::Blocked
        } else {
            OutcomeStatus::Failed
        },
        exit_code: None,
        log: relative_inside(&ctx.evidence_dir, log_path),
        diagnosis: Some(line),
    }
}

fn skipped_check(kind: CheckKind, had_command: bool) -> CheckEntry {
    CheckEntry {
        kind,
        status: OutcomeStatus::NotRun,
        exit_code: None,
        log: None,
        diagnosis: had_command.then(|| "operación cancelada".to_owned()),
    }
}
