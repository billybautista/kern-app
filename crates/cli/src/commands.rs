use std::process::ExitCode;

use protocol::{
    EmptyParams, EndpointFile, FeatureBriefApprove, FeatureBriefApproveParams, FeatureCreate,
    FeatureCreateParams, FeatureGet, FeatureIdParams, FeatureList, FeatureListParams,
    FeatureReport, FeatureReportMethod, FeatureReportParams, HumanTaskItem, InboxList,
    InboxListParams, SystemActivity, SystemInfo, TaskRespond, TaskRespondParams, WorkspaceList,
    WorkspaceSummary,
};
use serde_json::{Value, json};

use crate::approval::{APPROVE_OPTION, Approvable, classify};
use crate::args::exit;
use crate::connection::Client;
use crate::errors::CliError;
use crate::lookup::{FeatureRow, pick_feature, pick_workspace};
use crate::output_text::{duration_text, status_label, table, task_kind_label};
use crate::terminal_text::{clean, clean_line};

const TITLE_CHARS: usize = 80;
const APP_ANSWERS: &str =
    "Eso se responde en la app: kern no contesta permisos, preguntas ni bloqueos.";

pub struct Session {
    pub client: Client,
    pub endpoint: EndpointFile,
    pub json: bool,
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

async fn workspaces(session: &mut Session) -> Result<Vec<WorkspaceSummary>, CliError> {
    Ok(session
        .client
        .call::<WorkspaceList>(&EmptyParams {})
        .await?
        .workspaces)
}

async fn feature_rows(
    session: &mut Session,
    only: Option<&WorkspaceSummary>,
    all: &[WorkspaceSummary],
) -> Result<Vec<FeatureRow>, CliError> {
    let mut rows = Vec::new();
    for workspace in all
        .iter()
        .filter(|workspace| only.is_none_or(|only| only.id == workspace.id))
    {
        let listed = session
            .client
            .call::<FeatureList>(&FeatureListParams {
                workspace_id: workspace.id.clone(),
            })
            .await?;
        rows.extend(listed.features.into_iter().map(|summary| FeatureRow {
            workspace_name: workspace.name.clone(),
            summary,
        }));
    }
    Ok(rows)
}

async fn find_feature(session: &mut Session, wanted: &str) -> Result<FeatureRow, CliError> {
    let all = workspaces(session).await?;
    let rows = feature_rows(session, None, &all).await?;
    pick_feature(&rows, wanted).cloned()
}

pub async fn status(session: &mut Session) -> Result<ExitCode, CliError> {
    let info = session.client.call::<SystemInfo>(&EmptyParams {}).await?;
    let activity = session
        .client
        .call::<SystemActivity>(&EmptyParams {})
        .await?;
    let inbox = session
        .client
        .call::<InboxList>(&InboxListParams::default())
        .await?;
    let waiting = inbox.tasks.len();
    if session.json {
        print_json(&json!({
            "kernd": {
                "version": info.version,
                "pid": session.endpoint.pid,
                "port": session.endpoint.port,
                "dataDir": info.data_dir,
            },
            "running": activity.running_features.len(),
            "pendingFeatures": activity.pending_features.len(),
            "pendingTasks": waiting,
        }));
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "kernd {} en marcha (pid {}, puerto {})",
        clean_line(&info.version),
        session.endpoint.pid,
        session.endpoint.port
    );
    println!("Datos: {}", clean_line(&info.data_dir));
    println!("Features en curso: {}", activity.running_features.len());
    println!(
        "Features que esperan algo de vos: {}",
        activity.pending_features.len()
    );
    println!("Tareas pendientes en la bandeja: {waiting}");
    Ok(ExitCode::SUCCESS)
}

fn title_of(text: &str) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut title: String = first.chars().take(TITLE_CHARS).collect();
    if first.chars().count() > TITLE_CHARS {
        title.push('…');
    }
    title
}

pub async fn feature_new(
    session: &mut Session,
    text: &str,
    workspace: Option<&str>,
) -> Result<ExitCode, CliError> {
    if text.trim().is_empty() {
        return Err(CliError::Failed(
            "El texto de la feature está vacío.".to_owned(),
        ));
    }
    let all = workspaces(session).await?;
    let chosen = pick_workspace(&all, workspace)?.clone();
    let detail = session
        .client
        .call::<FeatureCreate>(&FeatureCreateParams {
            workspace_id: chosen.id.clone(),
            title: title_of(text),
            description: text.trim().to_owned(),
            attachments: None,
        })
        .await?;
    if session.json {
        print_json(&json!({
            "id": detail.id,
            "readableId": detail.readable_id,
            "workspaceId": detail.workspace_id,
            "title": detail.title,
            "status": detail.status,
        }));
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "Creé {} en {}: {}",
        clean_line(&detail.readable_id),
        clean_line(&chosen.name),
        clean_line(&detail.title)
    );
    println!(
        "Seguila con `kern feature list` o `kern inbox`; las decisiones importantes las tomás vos."
    );
    Ok(ExitCode::SUCCESS)
}

pub async fn feature_list(
    session: &mut Session,
    workspace: Option<&str>,
) -> Result<ExitCode, CliError> {
    let all = workspaces(session).await?;
    let only = match workspace {
        Some(wanted) => Some(pick_workspace(&all, Some(wanted))?.clone()),
        None => None,
    };
    let rows = feature_rows(session, only.as_ref(), &all).await?;
    if session.json {
        let features: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({
                    "id": row.summary.id,
                    "readableId": row.summary.readable_id,
                    "workspaceId": row.summary.workspace_id,
                    "workspace": row.workspace_name,
                    "title": row.summary.title,
                    "status": row.summary.status,
                    "currentStep": row.summary.current_step,
                    "updatedAt": row.summary.updated_at,
                })
            })
            .collect();
        print_json(&json!({ "features": features }));
        return Ok(ExitCode::SUCCESS);
    }
    if rows.is_empty() {
        println!("No hay features.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut cells = vec![vec![
        "ID".to_owned(),
        "ESTADO".to_owned(),
        "WORKSPACE".to_owned(),
        "TÍTULO".to_owned(),
    ]];
    for row in &rows {
        cells.push(vec![
            clean_line(&row.summary.readable_id),
            status_label(row.summary.status).to_owned(),
            clean_line(&row.workspace_name),
            clean_line(&row.summary.title),
        ]);
    }
    print!("{}", table(&cells));
    Ok(ExitCode::SUCCESS)
}

pub async fn inbox(session: &mut Session) -> Result<ExitCode, CliError> {
    let all = workspaces(session).await?;
    let rows = feature_rows(session, None, &all).await?;
    let tasks = session
        .client
        .call::<InboxList>(&InboxListParams::default())
        .await?
        .tasks;
    let readable = |feature_id: &str| {
        rows.iter()
            .find(|row| row.summary.id == feature_id)
            .map_or_else(
                || feature_id.to_owned(),
                |row| row.summary.readable_id.clone(),
            )
    };
    if session.json {
        let items: Vec<Value> = tasks
            .iter()
            .map(|task| {
                json!({
                    "id": task.id,
                    "featureId": task.feature_id,
                    "readableId": readable(&task.feature_id),
                    "kind": task.kind,
                    "title": task.title,
                    "createdAt": task.created_at,
                })
            })
            .collect();
        print_json(&json!({ "tasks": items }));
        return Ok(ExitCode::SUCCESS);
    }
    if tasks.is_empty() {
        println!("La bandeja está vacía.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut cells = vec![vec![
        "FEATURE".to_owned(),
        "TIPO".to_owned(),
        "TAREA".to_owned(),
    ]];
    for task in &tasks {
        cells.push(vec![
            clean_line(&readable(&task.feature_id)),
            task_kind_label(task.kind).to_owned(),
            clean_line(&task.title),
        ]);
    }
    print!("{}", table(&cells));
    println!("Aprobá con `kern feature approve <id>`; lo demás se responde en la app.");
    Ok(ExitCode::SUCCESS)
}

fn describe_for_app(tasks: &[&HumanTaskItem]) -> String {
    tasks
        .iter()
        .map(|task| {
            format!(
                "  - {}: {}",
                task_kind_label(task.kind),
                clean_line(&task.title)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn app_tasks_json(tasks: &[&HumanTaskItem]) -> Vec<Value> {
    tasks
        .iter()
        .map(|task| json!({"id": task.id, "kind": task.kind, "title": task.title}))
        .collect()
}

pub async fn feature_approve(session: &mut Session, wanted: &str) -> Result<ExitCode, CliError> {
    let row = find_feature(session, wanted).await?;
    let feature = &row.summary;
    let readable = clean_line(&feature.readable_id);
    let tasks = session
        .client
        .call::<InboxList>(&InboxListParams {
            workspace_id: None,
            feature_id: Some(feature.id.clone()),
        })
        .await?
        .tasks;
    let pending = classify(&tasks);

    let Some(approvable) = pending.approvable else {
        if session.json {
            print_json(&json!({
                "approved": null,
                "pendingForApp": app_tasks_json(&pending.for_the_app),
            }));
        } else if pending.for_the_app.is_empty() {
            println!("{readable} no tiene nada pendiente de aprobar.");
        } else {
            println!("{readable} no tiene nada que kern pueda aprobar. Esperan en la app:");
            println!("{}", describe_for_app(&pending.for_the_app));
            println!("{APP_ANSWERS}");
        }
        return Ok(ExitCode::from(exit::NOTHING_TO_APPROVE));
    };

    let (what, task_id) = match approvable {
        Approvable::Brief(task) => {
            let detail = session
                .client
                .call::<FeatureGet>(&FeatureIdParams {
                    feature_id: feature.id.clone(),
                })
                .await?;
            let version = detail.brief_version.ok_or_else(|| {
                CliError::Failed(format!(
                    "{readable} todavía no tiene un brief para aprobar."
                ))
            })?;
            session
                .client
                .call::<FeatureBriefApprove>(&FeatureBriefApproveParams {
                    feature_id: feature.id.clone(),
                    version,
                })
                .await?;
            (format!("el brief (v{version})"), task.id.clone())
        }
        Approvable::Plan(task) => {
            respond_approve(session, &task.id).await?;
            (
                format!("el plan «{}»", clean_line(&task.title)),
                task.id.clone(),
            )
        }
        Approvable::Delivery(task) => {
            respond_approve(session, &task.id).await?;
            ("la entrega".to_owned(), task.id.clone())
        }
    };

    if session.json {
        print_json(&json!({
            "approved": {"featureId": feature.id, "taskId": task_id, "what": what},
            "pendingForApp": app_tasks_json(&pending.for_the_app),
        }));
        return Ok(ExitCode::SUCCESS);
    }
    println!("Aprobé {what} de {readable}.");
    if !pending.for_the_app.is_empty() {
        println!("Quedan pendientes en la app:");
        println!("{}", describe_for_app(&pending.for_the_app));
    }
    Ok(ExitCode::SUCCESS)
}

async fn respond_approve(session: &mut Session, task_id: &str) -> Result<(), CliError> {
    session
        .client
        .call::<TaskRespond>(&TaskRespondParams {
            id: task_id.to_owned(),
            selected_option: Some(APPROVE_OPTION.to_owned()),
            text: None,
            data: None,
        })
        .await?;
    Ok(())
}

fn render_report(readable: &str, title: &str, report: &FeatureReport) -> String {
    let mut out = format!(
        "Reporte de {readable}: {title}\nEstado: {}\nTiempo de ejecución: {}\n",
        status_label(report.status),
        duration_text(report.execution_ms)
    );
    out.push_str(&format!(
        "Intervenciones humanas: {}\nCiclos: {}\n",
        report.human_interventions, report.cycles
    ));
    if let Some(reason) = &report.waiver_reason {
        out.push_str(&format!("Entregada tal cual por: {}\n", clean_line(reason)));
    }
    if !report.pull_requests.is_empty() {
        out.push_str("Pull requests:\n");
        for pr in &report.pull_requests {
            out.push_str(&format!("  - #{} {}\n", pr.number, clean_line(&pr.url)));
        }
    }
    if !report.criteria.is_empty() {
        out.push_str("Criterios:\n");
        for criterion in &report.criteria {
            out.push_str(&format!(
                "  - {}: {}\n",
                clean_line(&criterion.criterion_id),
                clean_line(&criterion.status)
            ));
        }
    }
    if !report.step_times.is_empty() {
        out.push_str("Pasos:\n");
        for step in &report.step_times {
            out.push_str(&format!(
                "  - {}: {}\n",
                clean_line(&step.step_id),
                duration_text(step.duration_ms)
            ));
        }
    }
    if !report.usage_by_agent.is_empty() {
        out.push_str("Uso por rol:\n");
        for usage in &report.usage_by_agent {
            out.push_str(&format!(
                "  - {}: {}\n",
                clean_line(&usage.role),
                usage_text(
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cost_usd,
                    usage.execution_ms,
                    usage.cycles,
                )
            ));
        }
    }
    if !report.usage_by_task.is_empty() {
        out.push_str("Uso por task:\n");
        for usage in &report.usage_by_task {
            out.push_str(&format!(
                "  - {} {}: {}\n",
                clean_line(&usage.task_id),
                clean_line(&usage.title),
                usage_text(
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cost_usd,
                    usage.execution_ms,
                    usage.cycles,
                )
            ));
        }
    }
    clean(&out)
}

/// A measure the provider did not report is shown as unknown, never as zero.
fn usage_text(
    input: Option<u64>,
    output: Option<u64>,
    cost: Option<f64>,
    execution_ms: Option<i64>,
    cycles: u32,
) -> String {
    let tokens = |value: Option<u64>| value.map_or_else(|| "?".to_owned(), |n| n.to_string());
    let cost = cost.map_or_else(|| "?".to_owned(), |value| format!("{value:.4}"));
    let time = execution_ms.map_or_else(|| "?".to_owned(), duration_text);
    format!(
        "tokens {} de entrada y {} de salida, USD {cost}, tiempo {time}, ciclos {cycles}",
        tokens(input),
        tokens(output)
    )
}

pub async fn feature_report(session: &mut Session, wanted: &str) -> Result<ExitCode, CliError> {
    let row = find_feature(session, wanted).await?;
    let report = session
        .client
        .call::<FeatureReportMethod>(&FeatureReportParams {
            feature_id: row.summary.id.clone(),
        })
        .await?;
    if session.json {
        print_json(&serde_json::to_value(&report).unwrap_or(Value::Null));
        return Ok(ExitCode::SUCCESS);
    }
    print!(
        "{}",
        render_report(
            &clean_line(&row.summary.readable_id),
            &clean_line(&row.summary.title),
            &report
        )
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_the_first_nonempty_line_cut_at_80_characters() {
        assert_eq!(title_of("\n  Hacer login  \nmás detalle"), "Hacer login");
        let long = "á".repeat(100);
        let title = title_of(&long);
        assert_eq!(title.chars().count(), TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }
}
