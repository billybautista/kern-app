//! Service session: port preflight, owned health checks and group shutdown.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use crate::evidence::{relative_inside, safe_component};
use crate::health::{is_success, probe_status, valid_health_path};
use crate::listeners::{ListenInspect, Ownership, inspect_listeners};
use crate::process::SupervisedProcess;
use crate::types::{OutcomeStatus, RunContext, ServiceSpec};

pub(crate) struct SessionFailure {
    pub status: OutcomeStatus,
    pub diagnosis: String,
    pub log: Option<String>,
}

struct RunningService {
    id: String,
    port: u16,
    health_path: String,
    log: Option<String>,
    process: SupervisedProcess,
}

pub(crate) struct ServiceSession {
    services: Vec<RunningService>,
}

impl ServiceSession {
    pub(crate) async fn start(
        specs: &[ServiceSpec],
        ctx: &RunContext,
    ) -> Result<Self, SessionFailure> {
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
                close_all(&mut services, ctx).await;
                return Err(failure(
                    ctx,
                    OutcomeStatus::Failed,
                    format!(
                        "operación cancelada durante el arranque del servicio {}",
                        spec.id
                    ),
                    None,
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
            })
            .await;
            let mut process = match spawned {
                Ok(process) => process,
                Err(err) => {
                    close_all(&mut services, ctx).await;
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
                        status,
                        diagnosis: line,
                        log: relative_inside(&ctx.evidence_dir, &log_path),
                    });
                }
            };
            let log = relative_inside(&ctx.evidence_dir, &log_path);
            if let Err(failure) = wait_healthy(&mut process, spec, ctx).await {
                let mut started = services;
                started.push(RunningService {
                    id: spec.id.clone(),
                    port: spec.port,
                    health_path: spec.health_path.clone(),
                    log: log.clone(),
                    process,
                });
                close_all(&mut started, ctx).await;
                return Err(SessionFailure {
                    status: failure.status,
                    diagnosis: failure.diagnosis,
                    log: failure.log.or(log),
                });
            }
            services.push(RunningService {
                id: spec.id.clone(),
                port: spec.port,
                health_path: spec.health_path.clone(),
                log,
                process,
            });
        }
        Ok(Self { services })
    }

    pub(crate) async fn recheck(&mut self, ctx: &RunContext) -> Result<(), SessionFailure> {
        for service in &mut self.services {
            if ctx.cancel.is_cancelled() {
                return Err(failure(
                    ctx,
                    OutcomeStatus::Failed,
                    format!(
                        "operación cancelada antes de iniciar la suite del servicio {}",
                        service.id
                    ),
                    service.log.clone(),
                ));
            }
            if let Some(code) = service.process.poll_leader() {
                return Err(failure(
                    ctx,
                    OutcomeStatus::Failed,
                    early_exit_message(&service.id, code),
                    service.log.clone(),
                ));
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
                Ok(()) => {}
                Err(HealthWait::Fail(message)) => {
                    return Err(failure(
                        ctx,
                        OutcomeStatus::Failed,
                        message,
                        service.log.clone(),
                    ));
                }
                Err(HealthWait::Retry) => {
                    return Err(failure(
                        ctx,
                        OutcomeStatus::Failed,
                        format!(
                            "el servicio {} ya no responde HTTP 2xx en 127.0.0.1:{}{}",
                            service.id, service.port, service.health_path
                        ),
                        service.log.clone(),
                    ));
                }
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

    pub(crate) async fn close(&mut self, ctx: &RunContext) {
        close_all(&mut self.services, ctx).await;
    }
}

async fn close_all(services: &mut [RunningService], ctx: &RunContext) {
    for service in services.iter_mut() {
        service.process.close(Some(ctx.cancel_grace)).await;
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
                None,
            ));
        }
        if let Some(code) = process.poll_leader() {
            return Err(failure(
                ctx,
                OutcomeStatus::Failed,
                early_exit_message(&spec.id, code),
                None,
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
                None,
            ));
        }
        match confirm_owned_health(process.pgid(), spec.port, &spec.health_path, &spec.id, ctx)
            .await
        {
            Ok(()) => return Ok(()),
            Err(HealthWait::Retry) => {}
            Err(HealthWait::Fail(message)) => {
                return Err(failure(ctx, OutcomeStatus::Failed, message, None));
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
                return Some(failure(
                    ctx,
                    OutcomeStatus::Failed,
                    format!(
                        "el puerto {} ya está ocupado por otro proceso; no se inició el servicio {}",
                        spec.port, spec.id
                    ),
                    None,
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
                None,
            ));
        }
        if seen_ids.insert(spec.id.clone(), ()).is_some() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} está declarado más de una vez", spec.id),
                None,
            ));
        }
        if spec.port == 0 {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} declara un puerto inválido", spec.id),
                None,
            ));
        }
        if spec.start.trim().is_empty() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} no tiene comando de arranque", spec.id),
                None,
            ));
        }
        if !spec.worktree.is_dir() {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el worktree del servicio {} no existe", spec.id),
                None,
            ));
        }
        if !valid_health_path(&spec.health_path) {
            return Some(failure(
                ctx,
                OutcomeStatus::Failed,
                format!("el servicio {} tiene un health_path inválido", spec.id),
                None,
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
    log: Option<String>,
) -> SessionFailure {
    SessionFailure {
        status,
        diagnosis: ctx.redact(&diagnosis),
        log,
    }
}

pub(crate) fn resolve_service<'a>(specs: &'a [ServiceSpec], id: &str) -> Option<&'a ServiceSpec> {
    specs.iter().find(|spec| spec.id == id)
}

pub(crate) fn worktree_ready(path: &Path) -> bool {
    path.is_dir()
}
