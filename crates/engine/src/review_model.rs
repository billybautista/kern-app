//! Pure review identity, parsers, escalation rules and execution report.
//!
//! Performance rows are an output of a finished agent turn. Nothing in this
//! module, the planner, or a transition reads them to choose the next step.

use std::collections::BTreeMap;

use kern_core::{ClockInterval, compute_durations};
use protocol::{
    AgentUsageInfo, FeatureReport, FeatureStatus, RepairAttemptInfo, ReportCriterion,
    ReportPullRequest, StepTimeInfo, TaskUsageInfo,
};
use serde_json::{Value, json};

use crate::workflow_model::FindingSeverity;

const DIFF_CHAR_CAP: usize = 180_000;

/// Stable finding identity. The line is not part of the id, so the same
/// finding on another line of the same file keeps its history.
pub fn finding_identity(repo_id: &str, file: &str, category: &str, title: &str) -> String {
    format!(
        "{}|{}|{}|{}",
        normalize_token(repo_id),
        normalize_path(file),
        normalize_token(category),
        normalize_token(title)
    )
}

pub fn normalize_token(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

pub fn normalize_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches("./");
    normalize_token(&trimmed.replace('\\', "/"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFinding {
    pub severity: FindingSeverity,
    pub file: String,
    pub line: u32,
    pub category: String,
    pub title: String,
    pub detail: String,
    pub recommendation: String,
    /// The Reviewer says it can correct this one itself, inside this file.
    pub small: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDecision {
    pub finding_id: String,
    pub closed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewOutput {
    pub findings: Vec<ParsedFinding>,
    pub decisions: Vec<ParsedDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedResponse {
    pub finding_id: String,
    pub fixed: bool,
    pub description: String,
    pub reproduction_test: Option<String>,
    pub reproduction_result: Option<String>,
}

/// Finds the JSON object that carries `key` in an agent answer. Providers may
/// return it structured, raw, inside a fenced block or surrounded by prose.
pub fn extract_json_object(
    structured: Option<&Value>,
    text: &str,
    key: &str,
) -> Result<Value, String> {
    if let Some(value @ Value::Object(_)) = structured {
        return Ok(value.clone());
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("la salida del agente está vacía".to_owned());
    }
    let extracted = agents::extract_json_value(trimmed);
    if let Ok(value) = &extracted
        && value.get(key).is_some()
    {
        return Ok(value.clone());
    }
    // Prose may contain other brackets (`items[0]`, `fn main() {}`) before the answer.
    for (start, _) in trimmed.match_indices('{') {
        if let Some(Ok(value)) = serde_json::Deserializer::from_str(&trimmed[start..])
            .into_iter::<Value>()
            .next()
            && value.get(key).is_some()
        {
            return Ok(value);
        }
    }
    match extracted {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err(format!(
            "la salida del agente no es un objeto JSON con {key}"
        )),
        Err(err) => Err(format!("la salida del agente no es JSON: {err}")),
    }
}

/// Schema sent to the provider for a review turn. Every property is required
/// because strict structured output modes reject optional ones.
pub fn review_output_schema(allow_fixes: bool) -> Value {
    let mut schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["findings", "previousDecisions"],
        "properties": {
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "severity", "file", "line", "category", "title", "detail", "recommendation"
                    ],
                    "properties": {
                        "severity": {
                            "type": "string",
                            "enum": ["CRITICAL", "HIGH", "MEDIUM", "LOW"]
                        },
                        "file": { "type": "string" },
                        "line": { "type": "integer", "minimum": 1 },
                        "category": { "type": "string" },
                        "title": { "type": "string" },
                        "detail": { "type": "string" },
                        "recommendation": { "type": "string" }
                    }
                }
            },
            "previousDecisions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["findingId", "decision", "reason"],
                    "properties": {
                        "findingId": { "type": "string" },
                        "decision": { "type": "string", "enum": ["closed", "reopened"] },
                        "reason": { "type": "string" }
                    }
                }
            }
        }
    });
    if allow_fixes && let Some(items) = schema.pointer_mut("/properties/findings/items") {
        if let Some(required) = items.get_mut("required").and_then(Value::as_array_mut) {
            required.push(json!("fix"));
        }
        if let Some(properties) = items.get_mut("properties").and_then(Value::as_object_mut) {
            properties.insert(
                "fix".to_owned(),
                json!({ "type": "string", "enum": ["small", "large"] }),
            );
        }
    }
    schema
}

/// Schema sent to the provider for a turn that must answer blocking findings.
pub fn finding_responses_schema(require_reproduction: bool) -> Value {
    let reproduction = if require_reproduction {
        json!({ "type": "string" })
    } else {
        json!({ "type": ["string", "null"] })
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["findingResponses"],
        "properties": {
            "findingResponses": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "findingId", "status", "description", "reproductionTest",
                        "reproductionResult"
                    ],
                    "properties": {
                        "findingId": { "type": "string" },
                        "status": { "type": "string", "enum": ["fixed", "disputed"] },
                        "description": { "type": "string" },
                        "reproductionTest": reproduction.clone(),
                        "reproductionResult": reproduction
                    }
                }
            }
        }
    })
}

/// Reads the finding responses of one repository turn.
pub fn read_finding_responses(
    structured: Option<&Value>,
    text: &str,
    expected_ids: &[String],
    require_reproduction: bool,
) -> Result<Vec<ParsedResponse>, String> {
    let value = extract_json_object(structured, text, "findingResponses")?;
    parse_finding_responses(&value, expected_ids, require_reproduction)
}

/// Follow-up sent once, in the same session, when the responses are invalid.
pub fn finding_responses_correction(
    error: &str,
    expected_ids: &[String],
    require_reproduction: bool,
) -> String {
    let mut out = format!(
        "Your previous answer could not be read: {error}\n\nKeep the code changes you already made. Return ONLY a JSON object {{\"findingResponses\":[...]}} with exactly one entry per finding id:\n"
    );
    for id in expected_ids {
        out.push_str(&format!("- {id}\n"));
    }
    out.push_str(
        "Each entry has findingId, status (\"fixed\" or \"disputed\"), description, reproductionTest and reproductionResult",
    );
    out.push_str(if require_reproduction {
        " (both reproduction fields are required text).\n"
    } else {
        " (use null for the reproduction fields when there is none).\n"
    });
    out
}

pub fn parse_review_output(
    value: &Value,
    expected_previous: &[String],
) -> Result<ReviewOutput, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "la salida del review debe ser un objeto".to_owned())?;
    let findings_value = obj
        .get("findings")
        .ok_or_else(|| "falta el campo obligatorio findings".to_owned())?;
    let finding_items = findings_value
        .as_array()
        .ok_or_else(|| "findings debe ser una lista".to_owned())?;
    let mut findings = Vec::new();
    for (idx, item) in finding_items.iter().enumerate() {
        findings.push(parse_finding(item, idx)?);
    }
    let mut decisions = Vec::new();
    if let Some(raw) = obj.get("previousDecisions") {
        let items = raw
            .as_array()
            .ok_or_else(|| "previousDecisions debe ser una lista".to_owned())?;
        for (idx, item) in items.iter().enumerate() {
            decisions.push(parse_decision(item, idx)?);
        }
    }
    let mut seen = BTreeMap::new();
    for decision in &decisions {
        if seen
            .insert(decision.finding_id.clone(), decision.closed)
            .is_some()
        {
            return Err(format!(
                "previousDecisions repite el hallazgo {}",
                decision.finding_id
            ));
        }
    }
    for expected in expected_previous {
        if !seen.contains_key(expected) {
            return Err(format!(
                "falta la decisión del hallazgo bloqueante {expected}"
            ));
        }
    }
    for decision in &decisions {
        if !expected_previous
            .iter()
            .any(|id| id == &decision.finding_id)
        {
            return Err(format!(
                "previousDecisions incluye un hallazgo desconocido {}",
                decision.finding_id
            ));
        }
    }
    Ok(ReviewOutput {
        findings,
        decisions,
    })
}

fn parse_finding(item: &Value, idx: usize) -> Result<ParsedFinding, String> {
    let obj = item
        .as_object()
        .ok_or_else(|| format!("findings[{idx}] debe ser un objeto"))?;
    let severity_raw = required_str(obj, "severity", idx)?;
    let severity = FindingSeverity::parse_yaml(severity_raw)
        .ok_or_else(|| format!("findings[{idx}].severity inválida"))?;
    let file = required_str(obj, "file", idx)?.to_owned();
    if file.trim().is_empty() || file.contains("..") || file.starts_with('/') {
        return Err(format!("findings[{idx}].file no es una ruta relativa"));
    }
    let line = obj
        .get("line")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .ok_or_else(|| format!("findings[{idx}].line debe ser un entero positivo"))?;
    Ok(ParsedFinding {
        severity,
        file,
        line,
        category: required_str(obj, "category", idx)?.to_owned(),
        title: required_str(obj, "title", idx)?.to_owned(),
        detail: required_str(obj, "detail", idx)?.to_owned(),
        recommendation: required_str(obj, "recommendation", idx)?.to_owned(),
        small: obj.get("fix").and_then(Value::as_str) == Some("small"),
    })
}

fn parse_decision(item: &Value, idx: usize) -> Result<ParsedDecision, String> {
    let obj = item
        .as_object()
        .ok_or_else(|| format!("previousDecisions[{idx}] debe ser un objeto"))?;
    let finding_id = required_str(obj, "findingId", idx)?.to_owned();
    let decision = required_str(obj, "decision", idx)?;
    let closed = match decision {
        "closed" => true,
        "reopened" => false,
        other => {
            return Err(format!(
                "previousDecisions[{idx}].decision inválida '{other}'"
            ));
        }
    };
    Ok(ParsedDecision {
        finding_id,
        closed,
        reason: required_str(obj, "reason", idx)?.to_owned(),
    })
}

fn required_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    field: &str,
    idx: usize,
) -> Result<&'a str, String> {
    obj.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("falta {field} en el elemento {idx}"))
}

pub fn parse_finding_responses(
    value: &Value,
    expected_ids: &[String],
    require_reproduction: bool,
) -> Result<Vec<ParsedResponse>, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "la respuesta del developer debe ser un objeto".to_owned())?;
    let items = obj
        .get("findingResponses")
        .and_then(Value::as_array)
        .ok_or_else(|| "falta findingResponses".to_owned())?;
    if items.len() != expected_ids.len() {
        return Err(format!(
            "findingResponses debe tener {} entradas y tiene {}",
            expected_ids.len(),
            items.len()
        ));
    }
    let mut responses = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let entry = item
            .as_object()
            .ok_or_else(|| format!("findingResponses[{idx}] debe ser un objeto"))?;
        let finding_id = required_str(entry, "findingId", idx)?.to_owned();
        let status = required_str(entry, "status", idx)?;
        let fixed = match status {
            "fixed" => true,
            "disputed" => false,
            other => return Err(format!("status inválido '{other}'")),
        };
        let reproduction_test = entry
            .get("reproductionTest")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let reproduction_result = entry
            .get("reproductionResult")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if require_reproduction && (reproduction_test.is_none() || reproduction_result.is_none()) {
            return Err(format!(
                "el intento enfocado de {finding_id} no incluye la prueba de reproducción"
            ));
        }
        responses.push(ParsedResponse {
            finding_id,
            fixed,
            description: required_str(entry, "description", idx)?.to_owned(),
            reproduction_test,
            reproduction_result,
        });
    }
    for expected in expected_ids {
        if !responses
            .iter()
            .any(|response| &response.finding_id == expected)
        {
            return Err(format!("falta la respuesta del hallazgo {expected}"));
        }
    }
    if responses
        .iter()
        .map(|response| response.finding_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != responses.len()
    {
        return Err("findingResponses repite un hallazgo".to_owned());
    }
    Ok(responses)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationMark {
    Open,
    Closed,
}

/// Consecutive open reviews. A close resets the streak.
pub fn open_review_streak(marks: &[ObservationMark]) -> u32 {
    let mut streak = 0u32;
    for mark in marks {
        match mark {
            ObservationMark::Open => streak = streak.saturating_add(1),
            ObservationMark::Closed => streak = 0,
        }
    }
    streak
}

#[derive(Debug, Clone, Copy)]
pub struct OpenBlocking {
    pub open_reviews: u32,
}

/// Escalation starts when a blocking finding is still open after the reference
/// review plus two repair reviews, or when `max_cycles` is already used.
pub fn should_escalate(open: &[OpenBlocking], used_cycles: u32, max_cycles: u32) -> bool {
    if open.is_empty() {
        return false;
    }
    if used_cycles >= max_cycles {
        return true;
    }
    open.iter().any(|finding| finding.open_reviews >= 3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisputeEvent {
    Disputed,
    Fixed,
    Reopened,
    Closed,
}

/// Counts disputed responses that a later review reopened. A close or a fix
/// clears a pending dispute.
pub fn dispute_pairs(events: &[DisputeEvent]) -> u32 {
    let mut pending = false;
    let mut pairs = 0u32;
    for event in events {
        match event {
            DisputeEvent::Disputed => pending = true,
            DisputeEvent::Fixed | DisputeEvent::Closed => pending = false,
            DisputeEvent::Reopened => {
                if pending {
                    pairs = pairs.saturating_add(1);
                    pending = false;
                }
            }
        }
    }
    pairs
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UsageAccumulator {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

impl UsageAccumulator {
    /// Later usage events are cumulative snapshots. Absent fields stay unknown.
    pub fn observe(
        &mut self,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cache_read_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
        cost_usd: Option<f64>,
    ) {
        self.input_tokens = max_opt(self.input_tokens, input_tokens);
        self.output_tokens = max_opt(self.output_tokens, output_tokens);
        self.cache_read_tokens = max_opt(self.cache_read_tokens, cache_read_tokens);
        self.cache_write_tokens = max_opt(self.cache_write_tokens, cache_write_tokens);
        self.cost_usd = match (self.cost_usd, cost_usd) {
            (Some(current), Some(next)) if next.is_finite() && current.is_finite() => {
                Some(current.max(next))
            }
            (None, Some(next)) if next.is_finite() => Some(next),
            (current, _) => current,
        };
    }

    /// Adds the next turn of the same step. Tokens are reported per turn and are
    /// summed. The cost of a live session is already cumulative, so the highest wins.
    pub fn add_turn(&mut self, next: &UsageAccumulator) {
        let sum = |left: Option<u64>, right: Option<u64>| Some(left?.saturating_add(right?));
        self.input_tokens = sum(self.input_tokens, next.input_tokens);
        self.output_tokens = sum(self.output_tokens, next.output_tokens);
        self.cache_read_tokens = sum(self.cache_read_tokens, next.cache_read_tokens);
        self.cache_write_tokens = sum(self.cache_write_tokens, next.cache_write_tokens);
        self.observe(None, None, None, None, next.cost_usd);
    }
}

fn max_opt(current: Option<u64>, next: Option<u64>) -> Option<u64> {
    match (current, next) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (None, Some(right)) => Some(right),
        (current, None) => current,
    }
}

#[derive(Debug, Clone)]
pub struct ReportUsageRow {
    pub repo_id: Option<String>,
    pub task_id: Option<String>,
    pub execution_ms: Option<i64>,
    /// Which run of a step this row belongs to, to count runs.
    pub run: String,
    pub agent_id: String,
    pub role: String,
    pub provider: String,
    pub model: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ReportStepSpan {
    pub step_id: String,
    pub step_index: i64,
    pub started_ms: Option<i64>,
    pub finished_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ReportParts {
    pub feature_id: String,
    pub status: FeatureStatus,
    pub intervals: Vec<ClockInterval>,
    pub now_ms: i64,
    pub steps: Vec<ReportStepSpan>,
    pub human_interventions: u32,
    pub cycles: u32,
    pub attempts: Vec<RepairAttemptInfo>,
    pub usage: Vec<ReportUsageRow>,
    pub tasks: Vec<ReportTask>,
    pub pull_requests: Vec<ReportPullRequest>,
    pub criteria: Vec<ReportCriterion>,
    pub waiver_reason: Option<String>,
    pub delivery_revision: u32,
}

pub fn assemble_report(parts: ReportParts) -> Result<FeatureReport, String> {
    let durations = compute_durations(&parts.intervals, parts.now_ms)
        .map_err(|err| format!("no se pudo calcular el reloj: {err}"))?;
    let execution_ms = i64::try_from(durations.execution_ms)
        .map_err(|_| "execution time fuera de rango".to_owned())?;
    let step_times = {
        let mut rows: Vec<(i64, StepTimeInfo)> = Vec::new();
        let mut seen = BTreeMap::<String, usize>::new();
        for step in &parts.steps {
            let Some(start) = step.started_ms else {
                continue;
            };
            let Some(end) = step.finished_ms else {
                continue;
            };
            let Some(delta) = end.checked_sub(start).filter(|delta| *delta >= 0) else {
                continue;
            };
            if let Some(index) = seen.get(&step.step_id).copied() {
                rows[index].1.duration_ms = rows[index].1.duration_ms.saturating_add(delta);
                rows[index].0 = rows[index].0.min(step.step_index);
            } else {
                seen.insert(step.step_id.clone(), rows.len());
                rows.push((
                    step.step_index,
                    StepTimeInfo {
                        step_id: step.step_id.clone(),
                        duration_ms: delta,
                    },
                ));
            }
        }
        rows.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then(left.1.step_id.cmp(&right.1.step_id))
        });
        rows.into_iter().map(|(_, info)| info).collect()
    };
    Ok(FeatureReport {
        feature_id: parts.feature_id,
        status: parts.status,
        execution_ms,
        step_times,
        human_interventions: parts.human_interventions,
        cycles: parts.cycles,
        attempts: parts.attempts,
        usage_by_agent: aggregate_usage(&parts.usage),
        usage_by_task: aggregate_task_usage(&parts.usage, &parts.tasks),
        pull_requests: parts.pull_requests,
        criteria: parts.criteria,
        waiver_reason: parts.waiver_reason,
        delivery_revision: parts.delivery_revision,
    })
}

fn aggregate_usage(rows: &[ReportUsageRow]) -> Vec<AgentUsageInfo> {
    let mut order: Vec<String> = Vec::new();
    for row in rows {
        if !order.iter().any(|id| id == &row.agent_id) {
            order.push(row.agent_id.clone());
        }
    }
    order
        .into_iter()
        .filter_map(|agent_id| {
            let group: Vec<&ReportUsageRow> =
                rows.iter().filter(|row| row.agent_id == agent_id).collect();
            let first = group.first()?;
            let runs: std::collections::BTreeSet<&str> =
                group.iter().map(|row| row.run.as_str()).collect();
            Some(AgentUsageInfo {
                execution_ms: sum_ms(group.iter().map(|row| row.execution_ms)),
                cycles: u32::try_from(runs.len()).unwrap_or(u32::MAX),
                agent_id,
                role: first.role.clone(),
                provider: first.provider.clone(),
                model: first.model.clone(),
                input_tokens: sum_optional(group.iter().map(|row| row.input_tokens)),
                output_tokens: sum_optional(group.iter().map(|row| row.output_tokens)),
                cache_read_tokens: sum_optional(group.iter().map(|row| row.cache_read_tokens)),
                cache_write_tokens: sum_optional(group.iter().map(|row| row.cache_write_tokens)),
                cost_usd: sum_cost(group.iter().map(|row| row.cost_usd)),
            })
        })
        .collect()
}

/// A task as the report names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportTask {
    pub repo_id: String,
    pub task_id: String,
    pub title: String,
    /// Turns of the task: one, plus the ones that failed.
    pub cycles: u32,
}

fn aggregate_task_usage(rows: &[ReportUsageRow], tasks: &[ReportTask]) -> Vec<TaskUsageInfo> {
    tasks
        .iter()
        .filter_map(|task| {
            let group: Vec<&ReportUsageRow> = rows
                .iter()
                .filter(|row| {
                    row.task_id.as_deref() == Some(task.task_id.as_str())
                        && row.repo_id.as_deref() == Some(task.repo_id.as_str())
                })
                .collect();
            // The last run says which model finished the task.
            let last = group.last()?;
            Some(TaskUsageInfo {
                repo_id: task.repo_id.clone(),
                task_id: task.task_id.clone(),
                title: task.title.clone(),
                agent_id: last.agent_id.clone(),
                provider: last.provider.clone(),
                model: last.model.clone(),
                input_tokens: sum_optional(group.iter().map(|row| row.input_tokens)),
                output_tokens: sum_optional(group.iter().map(|row| row.output_tokens)),
                cache_read_tokens: sum_optional(group.iter().map(|row| row.cache_read_tokens)),
                cache_write_tokens: sum_optional(group.iter().map(|row| row.cache_write_tokens)),
                cost_usd: sum_cost(group.iter().map(|row| row.cost_usd)),
                execution_ms: sum_ms(group.iter().map(|row| row.execution_ms)),
                cycles: task.cycles,
            })
        })
        .collect()
}

fn sum_ms<I>(values: I) -> Option<i64>
where
    I: Iterator<Item = Option<i64>>,
{
    let mut total = 0i64;
    for value in values {
        total = total.saturating_add(value?);
    }
    Some(total)
}

fn sum_optional<I>(values: I) -> Option<u64>
where
    I: Iterator<Item = Option<u64>>,
{
    let mut total = 0u64;
    for value in values {
        let value = value?;
        total = total.saturating_add(value);
    }
    Some(total)
}

fn sum_cost<I>(values: I) -> Option<f64>
where
    I: Iterator<Item = Option<f64>>,
{
    let mut total = 0f64;
    for value in values {
        let value = value.filter(|value| value.is_finite())?;
        total += value;
    }
    Some(total)
}

pub fn build_review_prompt(parts: &ReviewPromptParts<'_>) -> String {
    let mut out = String::from("# Review\n\n");
    out.push_str("## Brief\n");
    out.push_str(parts.brief_json);
    out.push_str("\n\n");
    if let Some(plan) = parts.plan_json {
        out.push_str("## Plan\n");
        out.push_str(plan);
        out.push_str("\n\n");
    }
    out.push_str("## Diff\n```\n");
    out.push_str(parts.diff);
    out.push_str("\n```\n\n## Checks\n");
    out.push_str(parts.checks_json.unwrap_or("sin resultados"));
    out.push_str("\n\n## Tests\n");
    out.push_str(parts.tests_json.unwrap_or("sin resultados"));
    out.push_str("\n\n");
    if let Some(qa) = parts.qa_report {
        out.push_str("## QA\n");
        out.push_str(qa);
        out.push_str("\n\n");
    }
    if !parts.open_findings.is_empty() {
        out.push_str("## Previous blocking findings\n");
        for finding in parts.open_findings {
            out.push_str(&format!(
                "- {} {} {}:{}\n",
                finding.id, finding.severity, finding.file, finding.line
            ));
        }
        out.push_str(
            "\nReturn previousDecisions for every id above. A weakened test is HIGH. A pending manual check is not blocking.\n",
        );
    } else {
        out.push_str(
            "A weakened test is HIGH. A pending manual check is not a blocking finding.\n",
        );
    }
    out
}

pub struct ReviewPromptParts<'a> {
    pub brief_json: &'a str,
    pub plan_json: Option<&'a str>,
    pub diff: &'a str,
    pub checks_json: Option<&'a str>,
    pub tests_json: Option<&'a str>,
    pub qa_report: Option<&'a str>,
    pub open_findings: &'a [PromptFinding],
}

pub struct PromptFinding {
    pub id: String,
    pub severity: String,
    pub file: String,
    pub line: u32,
}

pub fn cap_diff(diff: &str) -> String {
    if diff.chars().count() <= DIFF_CHAR_CAP {
        return diff.to_owned();
    }
    let mut out: String = diff.chars().take(DIFF_CHAR_CAP).collect();
    out.push_str("\n\n[diff truncado]\n");
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use kern_core::IntervalKind;

    #[test]
    fn finding_identity_ignores_line_and_whitespace() {
        let left = finding_identity("Repo", "./src/App.rs", " Tests ", "Weakened   Assertion");
        let right = finding_identity("repo", "src/app.rs", "tests", "weakened assertion");
        assert_eq!(left, right);
        assert_ne!(
            left,
            finding_identity("repo", "src/other.rs", "tests", "weakened assertion")
        );
    }

    #[test]
    fn invalid_review_is_not_a_clean_result() {
        let err = extract_json_object(None, "LGTM", "findings").unwrap_err();
        assert!(err.contains("JSON"));
        let missing = parse_review_output(&serde_json::json!({"ok": true}), &[]).unwrap_err();
        assert!(missing.contains("findings"));
        let clean = parse_review_output(&serde_json::json!({"findings": []}), &[]).unwrap();
        assert!(clean.findings.is_empty());
    }

    #[test]
    fn json_answers_are_read_from_fences_and_prose() {
        let fenced = "Review listo:\n```json\n{\"findings\": []}\n```\nSaludos.";
        let prose = "Cambié `items[0]` y `fn main() {}`. {\"findings\": []} Listo.";
        for text in [fenced, prose, "{\"findings\": []}"] {
            let value = extract_json_object(None, text, "findings").unwrap();
            assert!(
                parse_review_output(&value, &[])
                    .unwrap()
                    .findings
                    .is_empty()
            );
        }
        assert!(extract_json_object(None, "quedó en items[0]", "findings").is_err());
    }

    #[test]
    fn output_schemas_accept_what_the_parsers_accept() {
        let review = json!({
            "findings": [{
                "severity": "HIGH", "file": "src/a.rs", "line": 3, "category": "bug",
                "title": "t", "detail": "d", "recommendation": "r"
            }],
            "previousDecisions": [{"findingId": "id", "decision": "closed", "reason": "ok"}]
        });
        agents::validate_json_schema(&review_output_schema(false), &review).unwrap();
        parse_review_output(&review, &["id".to_owned()]).unwrap();

        let response = json!({"findingResponses": [{
            "findingId": "id", "status": "fixed", "description": "d",
            "reproductionTest": null, "reproductionResult": null
        }]});
        agents::validate_json_schema(&finding_responses_schema(false), &response).unwrap();
        read_finding_responses(Some(&response), "", &["id".to_owned()], false).unwrap();
        assert!(agents::validate_json_schema(&finding_responses_schema(true), &response).is_err());
    }

    #[test]
    fn escalation_waits_for_two_repair_reviews_unless_max_cycles_is_hit() {
        assert!(!should_escalate(&[OpenBlocking { open_reviews: 1 }], 0, 2));
        assert!(!should_escalate(&[OpenBlocking { open_reviews: 2 }], 1, 2));
        assert!(should_escalate(&[OpenBlocking { open_reviews: 3 }], 2, 10));
        assert!(should_escalate(&[OpenBlocking { open_reviews: 2 }], 1, 1));
        assert!(!should_escalate(&[], 5, 1));
    }

    #[test]
    fn two_disputes_count_and_a_close_resets() {
        assert_eq!(
            dispute_pairs(&[
                DisputeEvent::Disputed,
                DisputeEvent::Reopened,
                DisputeEvent::Disputed,
                DisputeEvent::Reopened,
            ]),
            2
        );
        assert_eq!(
            dispute_pairs(&[DisputeEvent::Disputed, DisputeEvent::Closed]),
            0
        );
        assert_eq!(
            open_review_streak(&[
                ObservationMark::Open,
                ObservationMark::Closed,
                ObservationMark::Open,
            ]),
            1
        );
    }

    #[test]
    fn usage_keeps_unknown_distinct_from_zero() {
        let mut usage = UsageAccumulator::default();
        usage.observe(Some(10), None, None, None, Some(1.5));
        usage.observe(Some(12), Some(0), None, None, Some(1.25));
        assert_eq!(usage.input_tokens, Some(12));
        assert_eq!(usage.output_tokens, Some(0));
        assert_eq!(usage.cache_read_tokens, None);
        assert_eq!(usage.cost_usd, Some(1.5));
    }

    #[test]
    fn report_sums_active_time_and_keeps_unknown_usage() {
        let report = assemble_report(ReportParts {
            tasks: Vec::new(),
            feature_id: "feat".to_owned(),
            status: FeatureStatus::Completed,
            intervals: vec![
                ClockInterval {
                    id: "a".to_owned(),
                    kind: IntervalKind::Active,
                    started_at_ms: 0,
                    ended_at_ms: Some(1_000),
                    last_heartbeat_at_ms: None,
                },
                ClockInterval {
                    id: "h".to_owned(),
                    kind: IntervalKind::HumanWait,
                    started_at_ms: 1_000,
                    ended_at_ms: Some(5_000),
                    last_heartbeat_at_ms: None,
                },
                ClockInterval {
                    id: "b".to_owned(),
                    kind: IntervalKind::Active,
                    started_at_ms: 5_000,
                    ended_at_ms: Some(8_000),
                    last_heartbeat_at_ms: None,
                },
            ],
            now_ms: 8_000,
            steps: vec![ReportStepSpan {
                step_id: "developer".to_owned(),
                step_index: 2,
                started_ms: Some(0),
                finished_ms: Some(1_000),
            }],
            human_interventions: 1,
            cycles: 2,
            attempts: vec![RepairAttemptInfo {
                execution_key: "attempt:review:2:focused".to_owned(),
                repo_id: "app".to_owned(),
                step_id: "review".to_owned(),
                cycle: 2,
                stage: "focused".to_owned(),
                agent_id: "developer".to_owned(),
                provider: "fake".to_owned(),
                model: None,
                status: "done".to_owned(),
                summary: "reproduced".to_owned(),
            }],
            usage: vec![
                usage_row("dev", Some(10), Some(1.0)),
                usage_row("dev", Some(5), Some(0.5)),
                usage_row("rev", None, None),
                ReportUsageRow {
                    repo_id: None,
                    task_id: None,
                    execution_ms: None,
                    run: String::new(),
                    agent_id: "zero".to_owned(),
                    role: "developer".to_owned(),
                    provider: "fake".to_owned(),
                    model: None,
                    input_tokens: Some(0),
                    output_tokens: Some(0),
                    cache_read_tokens: Some(0),
                    cache_write_tokens: Some(0),
                    cost_usd: Some(0.0),
                },
            ],
            pull_requests: vec![],
            criteria: vec![],
            waiver_reason: Some("dispensa".to_owned()),
            delivery_revision: 1,
        })
        .unwrap();
        assert_eq!(report.execution_ms, 4_000);
        assert_eq!(report.cycles, 2);
        assert_eq!(report.attempts.len(), 1);
        assert_eq!(report.human_interventions, 1);
        assert_eq!(report.step_times[0].duration_ms, 1_000);
        let dev = report
            .usage_by_agent
            .iter()
            .find(|row| row.agent_id == "dev")
            .unwrap();
        assert_eq!(dev.input_tokens, Some(15));
        assert_eq!(dev.cost_usd, Some(1.5));
        let rev = report
            .usage_by_agent
            .iter()
            .find(|row| row.agent_id == "rev")
            .unwrap();
        assert_eq!(rev.input_tokens, None);
        assert_eq!(rev.cost_usd, None);
        let zero = report
            .usage_by_agent
            .iter()
            .find(|row| row.agent_id == "zero")
            .unwrap();
        assert_eq!(zero.input_tokens, Some(0));
        assert_eq!(zero.cost_usd, Some(0.0));
        assert_eq!(report.waiver_reason.as_deref(), Some("dispensa"));
    }

    fn usage_row(agent_id: &str, input: Option<u64>, cost: Option<f64>) -> ReportUsageRow {
        ReportUsageRow {
            repo_id: None,
            task_id: None,
            execution_ms: None,
            run: String::new(),
            agent_id: agent_id.to_owned(),
            role: "developer".to_owned(),
            provider: "fake".to_owned(),
            model: None,
            input_tokens: input,
            output_tokens: Some(0),
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            cost_usd: cost,
        }
    }
}
