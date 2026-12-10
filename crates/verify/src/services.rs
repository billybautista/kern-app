//! Service session: port preflight, owned health checks and group shutdown.
//!
//! A session outlives one suite: the caller keeps it and runs several suites on it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::evidence::{relative_inside, safe_component};
use crate::health::{is_success, probe_status, valid_health_path};
use crate::listeners::{ListenInspect, Ownership, inspect_listeners};
use crate::process::SupervisedProcess;
use crate::types::{OutcomeStatus, RunContext, ServiceSpec};

/// How long a stopped service may take to let its port go.
const PORT_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// Why the services are not ready for a suite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFailure {
    /// The service that failed, when the failure belongs to one.
    pub service: Option<String>,
    pub status: OutcomeStatus,
    pub diagnosis: String,
    pub log: Option<String>,
}

struct RunningService {
    id: String,
    port: u16,
    health_path: String,
    log_path: PathBuf,
    process: SupervisedProcess,
}

/// Healthy services in their own process groups. Dropping it stops them too, but
/// without giving them time to close: prefer [`ServiceSession::close`].
pub struct ServiceSession {
    services: Vec<RunningService>,
    grace: Duration,
}

impl std::fmt::Debug for ServiceSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_list()
            .entries(
                self.services
                    .iter()
                    .map(|service| (&service.id, service.port)),
            )
            .finish()
    }
}

impl ServiceSession {
    /// Starts every service in order, each one after the previous is healthy. On a
    /// failure nothing stays running.
    pub async fn start(specs: &[ServiceSpec], ctx: &RunContext) -> Result<Self, SessionFailure> {
        if let Err(err) = ctx.prepare_evidence() {
            return Err(failure(ctx, OutcomeStatus::Failed, err.to_string(), None));
        }
        if let Some(failure) = validate_specs(specs, ctx) {
            return Err(failure);
        }
        if let Some(failure) = inspect_ports(specs, ctx).await {
            return Err(failure);
        }

        let host = ctx.host();
        let mut services = Vec::new();
        for (index, spec) in specs.iter().enumerate() {
            if ctx.cancel.is_cancelled() {
                close_all(&mut services, ctx.cancel_grace).await;
                return Err(failure(
                    ctx,
                    OutcomeStatus::Failed,
                    format!(
                        "operación cancelada durante el arranque del servicio {}",
                        spec.id
                    ),
                    Some(&spec.id),
                ));
            }
            let log_path = ctx.evidence_dir.join("services").join(format!(
                "{}-{}.log",
                index,
                safe_component(&spec.id)
            ));
            let args = vec!["-c".to_owned(), spec.start.clone()];
            let spawned = SupervisedProcess::spawn(crate::process::SpawnRequest {
                program: "/bin/sh",
                args: &args,
                cwd: &spec.worktree,
                env: &spec.env,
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
                    close_all(&mut services, ctx.cancel_grace).await;
                    let line = ctx.redact(&err.to_string());
                    let _ = std::fs::write(&log_path, &line);
                    let status = if err.kind() == std::io::ErrorKind::NotFound
                        || err.kind() == std::io::ErrorKind::PermissionDenied
                    {
                        OutcomeStatus::Blocked
                    } else {
                        OutcomeStatus::Failed
                    };
                    return Err(SessionFailure {
                        service: Some(spec.id.clone()),
                        status,
                        diagnosis: line,
                        log: relative_inside(&ctx.evidence_dir, &log_path),
                    });
                }
            };
            let healthy = wait_healthy(&mut process, spec, ctx).await;
            let log = relative_inside(&ctx.evidence_dir, &log_path);
            services.push(RunningService {
                id: spec.id.clone(),
                port: spec.port,
                health_path: spec.health_path.clone(),
                log_path,
                process,
            });
            if let Err(failure) = healthy {
                close_all(&mut services, ctx.cancel_grace).await;
                return Err(SessionFailure { log, ..failure });
            }
        }
        Ok(Self {
            services,
            grace: ctx.cancel_grace,
        })
    }

    /// Every service is still the one this session started and answers HTTP 2xx.
    pub async fn recheck(&mut self, ctx: &RunContext) -> Result<(), SessionFailure> {
        for service in &mut self.services {
            if let Err(diagnosis) = recheck_service(service, ctx).await {
                return Err(SessionFailure {
                    log: relative_inside(&ctx.evidence_dir, &service.log_path),
                    ..failure(ctx, OutcomeStatus::Failed, diagnosis, Some(&service.id))
                });
            }
        }
        Ok(())
    }

    pub(crate) fn port_of(&self, id: &str) -> Option<u16> {
        self.services
            .iter()
            .find(|service| service.id == id)
            .map(|service| service.port)
    }

    /// Stops every service and waits until their ports are free.
    pub async fn close(mut self) {
        close_all(&mut self.services, self.grace).await;
    }
}

async fn recheck_service(service: &mut RunningService, ctx: &RunContext) -> Result<(), String> {
    if ctx.cancel.is_cancelled() {
        return Err(format!(
            "operación cancelada antes de iniciar la suite del servicio {}",
            service.id
        ));
    }
    if let Some(code) = service.process.poll_leader() {
        return Err(early_exit_message(&service.id, code));
    }
    match confirm_owned_health(
        service.process.pgid(),
        service.port,
        &service.health_path,
        &service.id,
        ctx,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(HealthWait::Fail(message)) => Err(message),
        Err(HealthWait::Retry) => Err(format!(
            "el servicio {} ya no responde HTTP 2xx en 127.0.0.1:{}{}",
            service.id, service.port, service.health_path
        )),
    }
}

async fn close_all(services: &mut [RunningService], grace: Duration) {
    for service in services.iter_mut() {
        service.process.close(Some(grace)).await;
    }
    // A killed descendant may hold its socket for a moment after the leader is gone.
    let deadline = Instant::now() + PORT_RELEASE_TIMEOUT;
    for service in services.iter() {
        while Instant::now() < deadline
            && let ListenInspect::Pids(pids) = inspect_listeners(service.port).await
            && !matches!(
                crate::listeners::ownership(&pids, service.process.pgid()),
                Ownership::Foreign { .. }
            )
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn wait_healthy(
    process: &mut SupervisedProcess,
    spec: &ServiceSpec,
    ctx: &RunContext,
) -> Result<(), SessionFailure> {
    let deadline = Instant::now() + ctx.health_timeout;
    loop {
        if ctx.cancel.is_cancelled() {
            return Err(failure(
                ctx,
                OutcomeStatus::Failed,
                format!(
                    "operación cancelada durante el arranque del servicio {}",
                    spec.id
                ),
                Some(&spec.id),
            ));
        }
        if let Some(code) = process.poll_leader() {
            return Err(failure(
                ctx,
                OutcomeStatus::Failed,
                early_exit_message(&spec.id, code),
                Some(&spec.id),
            ));
        }
        if Instant::now() >= deadline {
            return Err(failure(
                ctx,
                OutcomeStatus::Failed,
                format!(
                    "el servicio {} no respondió HTTP 2xx en 127.0.0.1:{}{} dentro del plazo",
                    spec.id, spec.port, spec.health_path
                ),
                Some(&spec.id),
            ));
        }
        match confirm_owned_health(process.pgid(), spec.port, &spec.health_path, &spec.id, ctx)
            .await
        {
            Ok(()) => return Ok(()),
            Err(HealthWait::Retry) => {}
            Err(HealthWait::Fail(message)) => {
                return Err(failure(ctx, OutcomeStatus::Failed, message, Some(&spec.id)));
            }
        }
        tokio::time::sleep(ctx.health_poll).await;
    }
}

enum HealthWait {
    Retry,
    Fail(String),
}

async fn confirm_owned_health(
    pgid: u32,
    port: u16,
    health_path: &str,
    service_id: &str,
    ctx: &RunContext,
) -> Result<(), HealthWait> {
    let pids = match inspect_listeners(port).await {
        ListenInspect::None => return Err(HealthWait::Retry),
        ListenInspect::Pids(pids) => pids,
        ListenInspect::Failed {
            detail,
            missing_tool,
        } => {
            let status_word = if missing_tool {
                "no está disponible"
            } else {
                "falló"
            };
            return Err(HealthWait::Fail(format!(
                "la inspección del puerto {port} {status_word}: {detail}"
            )));
        }
    };
    match crate::listeners::ownership(&pids, pgid) {
        Ownership::Owned => {}
        Ownership::Foreign { .. } => {
            return Err(HealthWait::Fail(format!(
                "el listener del puerto {port} no pertenece al servicio {service_id}"
            )));
        }
        Ownership::Gone => return Err(HealthWait::Retry),
        Ownership::Error(message) => {
            return Err(HealthWait::Fail(format!(
                "no se pudo comprobar el grupo del puerto {port}: {message}"
            )));
        }
    }
    match probe_status(port, health_path, ctx.probe_timeout).await {
        Ok(code) if is_success(code) => {}
        Ok(_) | Err(_) => return Err(HealthWait::Retry),
    }
    // Accept the 2xx only if the listener is still ours.
    match inspect_listeners(port).await {
        ListenInspect::Pids(pids) => match crate::listeners::ownership(&pids, pgid) {
            Ownership::Owned => Ok(()),
            Ownership::Foreign { .. } => Err(HealthWait::Fail(format!(
                "el listener del puerto {port} no pertenece al servicio {service_id}"
            ))),
            Ownership::Gone => Err(HealthWait::Retry),
            Ownership::Error(message) => Err(HealthWait::Fail(format!(
                "no se pudo comprobar el grupo del puerto {port}: {message}"
            ))),
        },
        ListenInspect::None => Err(HealthWait::Retry),
        ListenInspect::Failed { detail, .. } => Err(HealthWait::Fail(format!(
            "la inspección del puerto {port} falló: {detail}"
        ))),
    }
}

fn early_exit_message(id: &str, code: Option<i32>) -> String {
    match code {
        Some(code) => format!("el servicio {id} terminó antes de estar sano (código {code})"),
        None => format!("el servicio {id} terminó antes de estar sano"),
    }
}

async fn inspect_ports(specs: &[ServiceSpec], ctx: &RunContext) -> Option<SessionFailure> {
    for spec in specs {
        match inspect_listeners(spec.port).await {
            ListenInspect::None => {}
            ListenInspect::Pids(_) => {
                // Only the user can free it: no change in the code would fix this.
                return Some(failure(
                    ctx,
                    OutcomeStatus::Blocked,
                    format!(
                        "el puerto {} ya está ocupado por otro proceso; no se inició el servicio {}",
                        spec.port, spec.id
                    ),
                    Some(&spec.id),
                ));
            }
            ListenInspect::Failed {
                detail,
                missing_tool,
            } => {
                let detail = ctx.redact(&detail);
                let diagnosis = format!(
                    "no se pudo inspeccionar el puerto {} del servicio {}: {}",
                    spec.port, spec.id, detail
                );
                return Some(SessionFailure {
                    service: Some(spec.id.clone()),
                    status: if missing_tool {
                        OutcomeStatus::Blocked
                    } else {
                        OutcomeStatus::Failed
                    },
                    diagnosis: ctx.redact(&diagnosis),
                    log: None,
                });
            }
        }
    }
    None
}

fn validate_specs(specs: &[ServiceSpec], ctx: &RunContext) -> Option<SessionFailure> {
    let mut seen_ids = BTreeMap::<String, ()>::new();
    let mut ports: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    for spec in specs {
        if spec.id.trim().is_empty() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                "un servicio no tiene identificador".to_owned(),
                Some(&spec.id),
            ));
        }
        if seen_ids.insert(spec.id.clone(), ()).is_some() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} está declarado más de una vez", spec.id),
                Some(&spec.id),
            ));
        }
        if spec.port == 0 {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} declara un puerto inválido", spec.id),
                Some(&spec.id),
            ));
        }
        if spec.start.trim().is_empty() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} no tiene comando de arranque", spec.id),
                Some(&spec.id),
            ));
        }
        if !spec.worktree.is_dir() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el worktree del servicio {} no existe", spec.id),
                Some(&spec.id),
            ));
        }
        if !valid_health_path(&spec.health_path) {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} tiene un health_path inválido", spec.id),
                Some(&spec.id),
            ));
        }
        ports.entry(spec.port).or_default().push(spec.id.clone());
    }
    for (port, ids) in ports {
        if ids.len() > 1 {
            let mut names = ids;
            names.sort();
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!(
                    "los servicios {} declaran el mismo puerto {port}",
                    join_names(&names)
                ),
                None,
            ));
        }
    }
    None
}

fn join_names(names: &[String]) -> String {
    let Some((last, rest)) = names.split_last() else {
        return String::new();
    };
    if rest.is_empty() {
        return last.clone();
    }
    if rest.len() == 1 {
        return format!("{} y {last}", rest[0]);
    }
    format!("{} y {last}", rest.join(", "))
}

fn failure(
    ctx: &RunContext,
    status: OutcomeStatus,
    diagnosis: String,
    service: Option<&str>,
) -> SessionFailure {
    SessionFailure {
        service: service.map(str::to_owned),
        status,
        diagnosis: ctx.redact(&diagnosis),
        log: None,
    }
}

pub(crate) fn resolve_service<'a>(specs: &'a [ServiceSpec], id: &str) -> Option<&'a ServiceSpec> {
    specs.iter().find(|spec| spec.id == id)
}

pub(crate) fn worktree_ready(path: &Path) -> bool {
    path.is_dir()
}
