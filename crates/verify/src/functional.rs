//! Optional e2e command, started only after the referenced services are healthy.

use std::collections::BTreeMap;

use crate::VerifyError;
use crate::evidence::{relative_inside, safe_component};
use crate::process::{SpawnRequest, SupervisedProcess, WaitEnd};
use crate::services::{ServiceSession, resolve_service, worktree_ready};
use crate::types::{
    FunctionalReport, FunctionalSpec, OutcomeStatus, RunContext, TestVar, present_command,
    valid_env_name,
};

/// Runs the suite on services started only for it.
pub async fn run_functional_tests(
    spec: &FunctionalSpec,
    ctx: &RunContext,
) -> Result<FunctionalReport, VerifyError> {
    ctx.prepare_evidence()?;
    if let Some(report) = functional_preflight(spec, ctx) {
        return Ok(report);
    }
    let mut session = match ServiceSession::start(&spec.services, ctx).await {
        Ok(session) => session,
        Err(failure) => {
            return Ok(report(
                spec,
                failure.status,
                None,
                failure.log,
                Some(failure.diagnosis),
            ));
        }
    };
    let outcome = run_functional_suite(spec, &mut session, ctx).await;
    session.close().await;
    outcome
}

/// The result when the suite cannot or need not run, before any service starts.
pub fn functional_preflight(spec: &FunctionalSpec, ctx: &RunContext) -> Option<FunctionalReport> {
    if present_command(&spec.e2e).is_none() {
        return Some(report(spec, OutcomeStatus::NotRun, None, None, None));
    }
    validate_suite(spec, ctx)
}

/// Runs the suite on services that are already up and leaves them up.
pub async fn run_functional_suite(
    spec: &FunctionalSpec,
    session: &mut ServiceSession,
    ctx: &RunContext,
) -> Result<FunctionalReport, VerifyError> {
    ctx.prepare_evidence()?;
    Ok(run_e2e(spec, session, ctx).await)
}

async fn run_e2e(
    spec: &FunctionalSpec,
    session: &mut ServiceSession,
    ctx: &RunContext,
) -> FunctionalReport {
    if let Err(failure) = session.recheck(ctx).await {
        return report(
            spec,
            failure.status,
            None,
            failure.log,
            Some(failure.diagnosis),
        );
    }

    let Some(command) = present_command(&spec.e2e) else {
        return report(spec, OutcomeStatus::NotRun, None, None, None);
    };

    let env = match suite_env(spec, session, ctx) {
        Ok(env) => env,
        Err(diagnosis) => {
            return report(spec, OutcomeStatus::Failed, None, None, Some(diagnosis));
        }
    };

    let log_path = ctx
        .evidence_dir
        .join("functional")
        .join(format!("{}.log", safe_component(&spec.repo_id)));
    let host = ctx.host();
    let args = vec!["-c".to_owned(), command.to_owned()];
    let spawned = SupervisedProcess::spawn(SpawnRequest {
        program: "/bin/sh",
        args: &args,
        cwd: &spec.worktree,
        env: &env,
        host_env: &host,
        redactor: &ctx.redactor,
        log_path: &log_path,
        capture_stdout: false,
        tracker: ctx.processes.as_ref(),
        sandbox_profile: ctx.sandbox_profile.as_deref(),
    })
    .await;

    let mut process = match spawned {
        Ok(process) => process,
        Err(err) => {
            let line = ctx.redact(&err.to_string());
            let _ = std::fs::write(&log_path, &line);
            let status = if matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) {
                OutcomeStatus::Blocked
            } else {
                OutcomeStatus::Failed
            };
            return report(
                spec,
                status,
                None,
                relative_inside(&ctx.evidence_dir, &log_path),
                Some(line),
            );
        }
    };

    let end = process
        .wait(ctx.command_timeout, &ctx.cancel, ctx.cancel_grace)
        .await;
    let log = relative_inside(&ctx.evidence_dir, &log_path);
    match end {
        WaitEnd::Exited { code: Some(0) } => {
            report(spec, OutcomeStatus::Passed, Some(0), log, None)
        }
        WaitEnd::Exited { code } => report(spec, OutcomeStatus::Failed, code, log, None),
        WaitEnd::TimedOut { code } => report(
            spec,
            OutcomeStatus::Failed,
            code,
            log,
            Some(ctx.redact("el comando e2e superó el plazo")),
        ),
        WaitEnd::Cancelled { code } => report(
            spec,
            OutcomeStatus::Failed,
            code,
            log,
            Some(ctx.redact("operación cancelada")),
        ),
    }
}

fn validate_suite(spec: &FunctionalSpec, ctx: &RunContext) -> Option<FunctionalReport> {
    if !worktree_ready(&spec.worktree) {
        return Some(report(
            spec,
            OutcomeStatus::Failed,
            None,
            None,
            Some(ctx.redact("el worktree de la suite funcional no existe")),
        ));
    }
    for id in [spec.base_service.as_deref(), spec.api_service.as_deref()]
        .into_iter()
        .flatten()
    {
        if resolve_service(&spec.services, id).is_none() {
            return Some(report(
                spec,
                OutcomeStatus::Failed,
                None,
                None,
                Some(ctx.redact(&format!(
                    "la suite nombra el servicio {id} pero no está entre los servicios de la corrida"
                ))),
            ));
        }
    }
    for user in &spec.test_users {
        if !valid_env_name(&user.name) {
            return Some(report(
                spec,
                OutcomeStatus::Failed,
                None,
                None,
                Some(ctx.redact("el usuario de prueba tiene un nombre de variable inválido")),
            ));
        }
    }
    None
}

fn suite_env(
    spec: &FunctionalSpec,
    session: &ServiceSession,
    ctx: &RunContext,
) -> Result<BTreeMap<String, String>, String> {
    let mut env = spec.env.clone();
    inject_users(&mut env, &spec.test_users)?;
    if let Some(id) = &spec.base_service {
        let port = session.port_of(id).ok_or_else(|| {
            ctx.redact(&format!(
                "no se pudo resolver BASE_URL para el servicio {id}"
            ))
        })?;
        env.insert("BASE_URL".to_owned(), origin(port));
    }
    if let Some(id) = &spec.api_service {
        let port = session.port_of(id).ok_or_else(|| {
            ctx.redact(&format!(
                "no se pudo resolver API_URL para el servicio {id}"
            ))
        })?;
        env.insert("API_URL".to_owned(), origin(port));
    }
    Ok(env)
}

pub(crate) fn inject_users(
    env: &mut BTreeMap<String, String>,
    users: &[TestVar],
) -> Result<(), String> {
    for user in users {
        if !valid_env_name(&user.name) {
            return Err("el usuario de prueba tiene un nombre de variable inválido".to_owned());
        }
        env.insert(user.name.clone(), user.value.clone());
    }
    Ok(())
}

pub(crate) fn origin(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn report(
    spec: &FunctionalSpec,
    status: OutcomeStatus,
    exit_code: Option<i32>,
    log: Option<String>,
    diagnosis: Option<String>,
) -> FunctionalReport {
    FunctionalReport {
        repo_id: spec.repo_id.clone(),
        status,
        exit_code,
        log,
        diagnosis,
    }
}
