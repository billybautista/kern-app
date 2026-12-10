//! Evidence per acceptance criterion.
//!
//! Every mandatory criterion needs verified evidence before delivery: exact
//! commands and passed criterion-tagged cases must match their repository.
//!
//! Only the approved brief (`verification: manual`) or the approved plan
//! (`needsRealEnv`) exempts a criterion. What the Developer reports as pending
//! reaches the user's checklist and never opens the gate.

use protocol::{Brief, VerificationMethod};
use serde_json::Value;
use store::{CriterionEvidenceRecord, Store, VerificationResultRecord};

use crate::error::EngineError;
use crate::plan_schema::{TechnicalPlan, validate_plan_output};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualPending {
    pub criterion_id: String,
    pub repo_id: Option<String>,
    pub steps: String,
    pub expected: String,
    pub reason: String,
}

pub fn backtick_commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        let command = after[..end].trim();
        if !command.is_empty() {
            out.push(command.to_owned());
        }
        rest = &after[end + 1..];
    }
    out
}

pub async fn pending_manual_checks(
    store: &Store,
    feature_id: &str,
) -> Result<Vec<ManualPending>, EngineError> {
    let rows = store.list_criterion_evidence(feature_id).await?;
    let brief = store
        .get_feature_brief(feature_id, None)
        .await?
        .map(|record| serde_json::from_str::<Brief>(&record.brief_json))
        .transpose()?;
    let plan = store
        .latest_feature_plan(feature_id)
        .await?
        .and_then(|record| plan_from_json(&record.plan_json));
    let mut latest: Vec<ManualPending> = Vec::new();
    for row in rows.into_iter().filter(|row| row.status == "MANUAL") {
        if let Some(existing) = latest
            .iter_mut()
            .find(|item| item.criterion_id == row.criterion_id && item.repo_id == row.repo_id)
        {
            *existing = manual_from_row(&row);
        } else {
            latest.push(manual_from_row(&row));
        }
    }
    // Exempt criteria are the user's to test even if the Developer reported nothing.
    for criterion in brief.iter().flat_map(|brief| &brief.acceptance_criteria) {
        let reason = if criterion.verification == VerificationMethod::Manual {
            "El brief aprobado lo marca como prueba manual."
        } else if plan
            .iter()
            .flat_map(|plan| &plan.repos)
            .flat_map(|repo| &repo.verification)
            .any(|item| item.needs_real_env && item.criterion_id == criterion.id)
        {
            "El plan aprobado dice que solo se puede probar con el entorno real."
        } else {
            continue;
        };
        if !latest.iter().any(|item| item.criterion_id == criterion.id) {
            latest.push(ManualPending {
                criterion_id: criterion.id.clone(),
                repo_id: None,
                steps: format!("Probá a mano: {}", criterion.statement),
                expected: criterion.statement.clone(),
                reason: reason.to_owned(),
            });
        }
    }
    Ok(latest)
}

fn manual_from_row(row: &CriterionEvidenceRecord) -> ManualPending {
    ManualPending {
        criterion_id: row.criterion_id.clone(),
        repo_id: row.repo_id.clone(),
        steps: row.steps_text.clone().unwrap_or_default(),
        expected: row.expected_text.clone().unwrap_or_default(),
        reason: row.reason.clone().unwrap_or_default(),
    }
}

pub fn format_manual_checklist(items: &[ManualPending]) -> String {
    if items.is_empty() {
        return "No hay pruebas manuales pendientes.".to_owned();
    }
    let mut out = String::from("Pruebas que quedaron para después de los PRs:\n");
    for item in items {
        out.push_str(&format!("\n## {}\n", item.criterion_id));
        if let Some(repo) = &item.repo_id {
            out.push_str(&format!("Repositorio: {repo}\n"));
        }
        out.push_str(&format!("Pasos: {}\n", item.steps));
        out.push_str(&format!("Resultado esperado: {}\n", item.expected));
        out.push_str(&format!("Por qué no se pudo probar: {}\n", item.reason));
    }
    out
}

/// Findings for mandatory criteria that still lack verified evidence.
///
/// `evidence_rows` and `results` must already be filtered to the active/current
/// cycle for each step so stale results from earlier cycles do not count.
pub fn missing_evidence_findings(
    brief: &Brief,
    plan: Option<&TechnicalPlan>,
    repos: &[(String, String)],
    evidence_rows: &[CriterionEvidenceRecord],
    results: &[VerificationResultRecord],
) -> Vec<String> {
    let mut findings = Vec::new();
    for criterion in &brief.acceptance_criteria {
        if criterion.verification == VerificationMethod::Manual {
            continue;
        }
        let planned: Vec<_> = plan
            .into_iter()
            .flat_map(|plan| &plan.repos)
            .filter(|repo| {
                repo.verification
                    .iter()
                    .any(|item| item.criterion_id == criterion.id)
            })
            .collect();
        let targets = if planned.is_empty() {
            target_repos_for_brief(brief, repos)
        } else {
            planned
                .iter()
                .map(|repo| resolve_repo(repos, &repo.repo))
                .collect()
        };
        // Criteria also quote routes, status codes or names. Only commands are required.
        let inline: Vec<String> = backtick_commands(&criterion.statement)
            .into_iter()
            .filter(|text| {
                looks_like_command(text)
                    || results.iter().any(|result| {
                        result
                            .command
                            .as_deref()
                            .is_some_and(|ran| proves_command(ran, text))
                    })
            })
            .collect();
        if targets.is_empty() {
            findings.push(format!(
                "Falta evidencia de {}: no hay un repositorio asignado.",
                criterion.id
            ));
        }
        for (repo_id, repo_name) in targets {
            let scoped_rows = evidence_rows.iter().filter(|row| {
                row.criterion_id == criterion.id && row.repo_id.as_deref() == Some(repo_id.as_str())
            });
            let needs_real_env = planned
                .iter()
                .filter(|repo| resolve_repo(repos, &repo.repo).0 == repo_id)
                .flat_map(|repo| &repo.verification)
                .any(|item| item.needs_real_env && item.criterion_id == criterion.id);
            if needs_real_env {
                continue;
            }

            let mut commands: Vec<&str> = planned
                .iter()
                .filter(|repo| resolve_repo(repos, &repo.repo).0 == repo_id)
                .flat_map(|repo| &repo.verification)
                .filter(|item| item.criterion_id == criterion.id)
                .flat_map(|item| item.commands.iter().map(String::as_str))
                .collect();
            for command in &inline {
                let assigned = planned
                    .iter()
                    .flat_map(|repo| &repo.verification)
                    .any(|item| {
                        item.criterion_id == criterion.id && item.commands.contains(command)
                    });
                if !assigned {
                    commands.push(command);
                }
            }
            commands.sort_unstable();
            commands.dedup();
            if commands.is_empty() {
                if !scoped_rows.clone().any(|row| row.status == "PASSED") {
                    findings.push(format!(
                        "{repo_id}|evidence|Falta evidencia de {} en '{repo_name}': agregá un test con `@{}` en el nombre (o `ac_{}_` en Rust, Go y Python) y un reporter que liste el resultado de cada caso.",
                        criterion.id,
                        criterion.id,
                        criterion.id.trim_start_matches("AC-")
                    ));
                }
                continue;
            }

            for command in commands {
                let passed = results.iter().any(|result| {
                    result.repo_id == repo_id
                        && result.status == "passed"
                        && result
                            .command
                            .as_deref()
                            .is_some_and(|ran| proves_command(ran, command))
                });
                if !passed {
                    findings.push(format!(
                        "{repo_id}|evidence|Falta evidencia de {} en '{repo_name}': el comando `{command}` no pasó en este ciclo.",
                        criterion.id
                    ));
                }
            }
        }
    }
    findings
}

fn looks_like_command(text: &str) -> bool {
    const PROGRAMS: &[&str] = &[
        "bash",
        "biome",
        "bun",
        "bundle",
        "cargo",
        "composer",
        "deno",
        "dotnet",
        "eslint",
        "go",
        "gradle",
        "jest",
        "just",
        "make",
        "mix",
        "mvn",
        "mypy",
        "node",
        "npm",
        "npx",
        "php",
        "playwright",
        "pnpm",
        "poetry",
        "pytest",
        "python",
        "python3",
        "rake",
        "rspec",
        "ruff",
        "sh",
        "swift",
        "tsc",
        "uv",
        "vitest",
        "xcodebuild",
        "yarn",
        "zsh",
    ];
    let mut words = text.split_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    PROGRAMS.contains(&program)
        || program.starts_with("./")
        || (!program.starts_with('-') && words.any(|word| word.starts_with("--")))
}

fn proves_command(ran: &str, required: &str) -> bool {
    let (ran, required) = (ran.trim(), required.trim());
    if ran == required {
        return true;
    }
    // Only split a simple AND-list with no shell quoting, substitution or other operators.
    let plain_chain = |text: &str| {
        !text.replace("&&", "").contains([
            '|', ';', '&', '\n', '\r', '\'', '"', '\\', '$', '`', '#', '(', ')', '{', '}',
        ])
    };
    let parts: Vec<_> = ran.split("&&").map(str::trim).collect();
    plain_chain(ran)
        && plain_chain(required)
        && parts.iter().all(|part| {
            part.split_whitespace().next().is_some_and(|program| {
                !matches!(
                    program,
                    "exit" | "exec" | "return" | "." | "source" | "eval" | "command" | "builtin"
                )
            })
        })
        && parts.contains(&required)
}

fn resolve_repo(repos: &[(String, String)], label: &str) -> (String, String) {
    if let Some((id, name)) = repos.iter().find(|(id, name)| id == label || name == label) {
        (id.clone(), name.clone())
    } else {
        (label.to_owned(), label.to_owned())
    }
}

fn target_repos_for_brief(brief: &Brief, repos: &[(String, String)]) -> Vec<(String, String)> {
    if !brief.affected_repos.is_empty() {
        let matched: Vec<(String, String)> = brief
            .affected_repos
            .iter()
            .filter_map(|affected| {
                repos
                    .iter()
                    .find(|(id, name)| id == &affected.repo || name == &affected.repo)
                    .cloned()
            })
            .collect();
        if !matched.is_empty() {
            return matched;
        }
    }
    repos.to_vec()
}

pub fn plan_from_json(raw: &str) -> Option<TechnicalPlan> {
    let value: Value = serde_json::from_str(raw).ok()?;
    validate_plan_output(&value).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use protocol::{Brief, BriefAcceptanceCriterion, BriefAffectedRepo, VerificationMethod};
    use store::{CriterionEvidenceRecord, VerificationResultRecord};

    use super::*;
    use crate::plan_schema::{RepoPlan, TechnicalPlan, VerificationPlan};

    fn brief(statement: &str, method: VerificationMethod) -> Brief {
        Brief {
            affected_repos: vec![BriefAffectedRepo {
                repo: "app".to_owned(),
                reason: "r".to_owned(),
                changes: vec!["c".to_owned()],
            }],
            summary: "s".to_owned(),
            use_cases: Vec::new(),
            acceptance_criteria: vec![BriefAcceptanceCriterion {
                id: "AC-1".to_owned(),
                statement: statement.to_owned(),
                verification: method,
            }],
            questions: Vec::new(),
            suggested_template: None,
            suggested_size: None,
            size_reason: None,
            scope_risks: None,
            features_plan: None,
            developer_plan: Vec::new(),
        }
    }

    fn passed_result(repo_id: &str, check_name: &str, command: &str) -> VerificationResultRecord {
        VerificationResultRecord {
            id: "r".to_owned(),
            feature_id: "f".to_owned(),
            repo_id: repo_id.to_owned(),
            step_id: "checks".to_owned(),
            cycle: 1,
            check_name: Some(check_name.to_owned()),
            command: Some(command.to_owned()),
            status: "passed".to_owned(),
            diagnosis: None,
            log_ref: None,
            created_at: String::new(),
        }
    }

    fn evidence_row(criterion_id: &str, status: &str) -> CriterionEvidenceRecord {
        CriterionEvidenceRecord {
            id: "e".to_owned(),
            feature_id: "f".to_owned(),
            criterion_id: criterion_id.to_owned(),
            repo_id: Some("repo-app".to_owned()),
            step_id: "qa".to_owned(),
            cycle: 1,
            status: status.to_owned(),
            steps_text: None,
            expected_text: None,
            reason: None,
            created_at: String::new(),
        }
    }

    #[test]
    fn backtick_commands_count_only_when_the_exact_command_passed() {
        let criteria = brief(
            "Pasa `cargo test` y `cargo fmt`",
            VerificationMethod::Integration,
        );
        let repos = vec![("repo-app".to_owned(), "app".to_owned())];
        assert_eq!(
            missing_evidence_findings(
                &criteria,
                None,
                &repos,
                &[],
                &[passed_result("repo-app", "test", "cargo test")],
            )
            .len(),
            1
        );
        assert!(
            missing_evidence_findings(
                &criteria,
                None,
                &repos,
                &[],
                &[
                    passed_result("repo-app", "test", "cargo test"),
                    passed_result("repo-app", "lint", "cargo fmt"),
                ],
            )
            .is_empty()
        );
        // A Developer report never exempts a criterion.
        assert_eq!(
            missing_evidence_findings(
                &criteria,
                None,
                &repos,
                &[evidence_row("AC-1", "MANUAL")],
                &[],
            )
            .len(),
            2
        );
        assert!(
            missing_evidence_findings(
                &brief("Se prueba a mano", VerificationMethod::Manual),
                None,
                &repos,
                &[],
                &[],
            )
            .is_empty()
        );
    }

    #[test]
    fn a_passed_chain_proves_simple_parts_and_unknown_commands_are_required() {
        assert!(proves_command("pnpm lint && cargo test", "cargo test"));
        assert!(!proves_command("cargo test || true", "cargo test"));
        assert!(!proves_command("cargo test; true", "cargo test"));
        assert!(!proves_command("exit 0 && cargo test", "cargo test"));
        assert!(!proves_command("echo 'a && cargo test && b'", "cargo test"));
        let repos = vec![("repo-app".to_owned(), "app".to_owned())];
        let criteria = brief(
            "Corre `custom-verify --all`",
            VerificationMethod::Integration,
        );
        assert_eq!(
            missing_evidence_findings(
                &criteria,
                None,
                &repos,
                &[],
                &[passed_result("other", "test", "custom-verify --all")],
            )
            .len(),
            1
        );
    }

    #[test]
    fn mandatory_criterion_without_backticks_requires_verified_evidence() {
        let repos = vec![("repo-app".to_owned(), "app".to_owned())];
        let integration = brief("El endpoint responde 200", VerificationMethod::Integration);
        // Lint alone is not evidence for a mandatory criterion.
        assert_eq!(
            missing_evidence_findings(
                &integration,
                None,
                &repos,
                &[],
                &[passed_result("repo-app", "lint", "cargo fmt")],
            )
            .len(),
            1
        );
        // A passing suite alone provides no criterion-level evidence.
        assert_eq!(
            missing_evidence_findings(
                &integration,
                None,
                &repos,
                &[],
                &[passed_result("repo-app", "test", "cargo test")],
            )
            .len(),
            1
        );
        let mut wrong_repo = evidence_row("AC-1", "PASSED");
        wrong_repo.repo_id = Some("other".to_owned());
        assert_eq!(
            missing_evidence_findings(&integration, None, &repos, &[wrong_repo], &[]).len(),
            1
        );
        // Playwright criteria require criterion-level PASSED evidence (QA or browser_tests).
        let ui = brief("La pantalla carga", VerificationMethod::Playwright);
        assert_eq!(
            missing_evidence_findings(
                &ui,
                None,
                &repos,
                &[],
                &[passed_result("repo-app", "test", "pnpm test")],
            )
            .len(),
            1
        );
        assert!(
            missing_evidence_findings(&ui, None, &repos, &[evidence_row("AC-1", "PASSED")], &[])
                .is_empty()
        );
    }

    #[test]
    fn plan_verification_commands_are_validated_against_the_owning_repo() {
        let repos = vec![
            ("repo-api".to_owned(), "api".to_owned()),
            ("repo-web".to_owned(), "web".to_owned()),
        ];
        let plan = TechnicalPlan {
            repos: vec![RepoPlan {
                repo: "api".to_owned(),
                steps: vec!["implementar".to_owned()],
                likely_files: Vec::new(),
                env_vars: Vec::new(),
                risks: Vec::new(),
                verification: vec![VerificationPlan {
                    criterion_id: "AC-1".to_owned(),
                    commands: vec!["cargo test".to_owned()],
                    needs_real_env: false,
                }],
                services: Vec::new(),
                tasks: Vec::new(),
            }],
            local_setup: Vec::new(),
            external_setup: Vec::new(),
        };
        let criteria = brief("API responde", VerificationMethod::Integration);
        // Running `cargo test` in `web` does NOT satisfy `api`'s requirement.
        let wrong_repo = missing_evidence_findings(
            &criteria,
            Some(&plan),
            &repos,
            &[],
            &[passed_result("repo-web", "test", "cargo test")],
        );
        assert_eq!(wrong_repo.len(), 1);
        assert!(wrong_repo[0].starts_with("repo-api|evidence|"));

        // Running `cargo test` in `api` satisfies it.
        let right_repo = missing_evidence_findings(
            &criteria,
            Some(&plan),
            &repos,
            &[],
            &[passed_result("repo-api", "test", "cargo test")],
        );
        assert!(right_repo.is_empty());
    }

    #[test]
    fn quoted_routes_and_codes_are_not_commands_and_the_plan_can_exempt() {
        let repos = vec![("repo-app".to_owned(), "app".to_owned())];
        let criteria = brief(
            "`GET /health` responde `200`",
            VerificationMethod::Integration,
        );
        let missing = missing_evidence_findings(&criteria, None, &repos, &[], &[]);
        assert_eq!(missing.len(), 1);
        assert!(!missing[0].contains("GET /health"), "{}", missing[0]);
        let passed = evidence_row("AC-1", "PASSED");
        assert!(missing_evidence_findings(&criteria, None, &repos, &[passed], &[]).is_empty());

        let plan = plan_from_json(
            r#"{"repos":[{"repo":"app","verification":[{"criterionId":"AC-1","needsRealEnv":true}]}]}"#,
        )
        .unwrap();
        assert!(missing_evidence_findings(&criteria, Some(&plan), &repos, &[], &[]).is_empty());
    }

    #[test]
    fn checklist_keeps_steps_expected_and_reason() {
        let text = format_manual_checklist(&[ManualPending {
            criterion_id: "AC-2".to_owned(),
            repo_id: Some("api".to_owned()),
            steps: "llamá al endpoint".to_owned(),
            expected: "200".to_owned(),
            reason: "necesita el .env real".to_owned(),
        }]);
        assert!(text.contains("AC-2"));
        assert!(text.contains("llamá al endpoint"));
        assert!(text.contains("200"));
        assert!(text.contains("necesita el .env real"));
    }
}
