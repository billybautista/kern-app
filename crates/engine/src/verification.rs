//! Production `KernStepRunner`: checks, functional suites and browser tests.
//!
//! The runner is injected from `kernd`. Tests keep using their own runner.
//! Services start only after a permission that shows the database host.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::BoxFuture;
use git::{GitCli, GitConfig};
use kern_core::{Redactor, RedactorBuilder, parse_dotenv_values};
use serde_json::json;
use store::{CriterionEvidenceRecord, Store, VerificationResultRecord, new_row_id};
use verify::{
    BrowserSpec, CaseResult, CaseStatus, CheckKind, FunctionalSpec, OutcomeStatus, RepoSpec,
    RunContext, ServiceSpec, TestVar, run_browser_tests, run_checks, run_functional_tests,
};

use crate::delegated::{
    DATABASE_HOST_VARS, database_host, load_all_env, load_named_env, redactor_with_env,
    resolve_env_files,
};
use crate::error::EngineError;
use crate::events::{KernStepContext, KernStepRunner, StepResult};
use crate::evidence::plan_from_json;
use crate::plan_schema::ServicePlan;
use crate::workflow_model::KernStepKind;

const MAX_FAILURE_EXCERPT_LINES: usize = 30;
const MAX_FAILURE_EXCERPT_CHARS: usize = 2000;
const MAX_TEST_FILE_BYTES: u64 = 1_000_000;

pub struct ProductionKernStepRunner {
    pub store: Store,
    pub data_dir: PathBuf,
    pub redactor: Redactor,
}

impl ProductionKernStepRunner {
    pub fn new(store: Store, data_dir: PathBuf, redactor: Redactor) -> Arc<Self> {
        Arc::new(Self {
            store,
            data_dir,
            redactor,
        })
    }

    /// How a Developer's own test proves one criterion when QA is off.
    async fn tagged_evidence(
        &self,
        ctx: &KernStepContext,
        repo_id: &str,
        evidence_dir: &Path,
        log_ref: Option<&str>,
    ) -> Result<Vec<CriterionEvidenceRecord>, EngineError> {
        let Some(log) =
            log_ref.and_then(|rel| std::fs::read_to_string(evidence_dir.join(rel)).ok())
        else {
            return Ok(Vec::new());
        };
        if !log.contains("@AC-") && !log.contains("ac_") {
            return Ok(Vec::new());
        }
        let worktrees = self.store.list_feature_worktrees(&ctx.feature_id).await?;
        let Some(worktree) = worktrees.into_iter().find(|item| item.repo_id == repo_id) else {
            return Ok(Vec::new());
        };
        let root = PathBuf::from(&worktree.path);
        let git = GitCli::new(GitConfig::new(self.data_dir.join("worktrees")));
        let diff = git
            .run(
                &root,
                [
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--unified=0",
                    worktree.base_sha.as_str(),
                ],
            )
            .await?;
        let others = git
            .run(&root, ["ls-files", "--others", "--exclude-standard", "-z"])
            .await?;
        let untracked: Vec<String> = others
            .stdout_lossy()
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(|name| root.join(name))
            .filter(|path| {
                std::fs::symlink_metadata(path)
                    .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_TEST_FILE_BYTES)
            })
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .collect();
        let titles = new_titles(&diff.stdout_lossy(), &untracked);
        Ok(proven_criteria(&log, &titles)
            .iter()
            .map(|id| passed_row(ctx, repo_id, id, "test del repositorio"))
            .collect())
    }

    async fn execute(&self, ctx: KernStepContext, kind: KernStepKind) -> StepResult {
        match self.execute_inner(ctx, kind).await {
            Ok(result) => result,
            Err(err) => StepResult::Blocked {
                reason: self.redactor.redact(&err.to_string()),
            },
        }
    }

    async fn execute_inner(
        &self,
        ctx: KernStepContext,
        kind: KernStepKind,
    ) -> Result<StepResult, EngineError> {
        let feature = self.store.get_feature(&ctx.feature_id).await?;
        let workspace = self.store.get_workspace(&feature.workspace_id).await?;
        let plan = match self.store.latest_feature_plan(&ctx.feature_id).await? {
            Some(record) => plan_from_json(&record.plan_json),
            None => None,
        };
        let evidence = self
            .data_dir
            .join("evidence")
            .join(&ctx.feature_id)
            .join(&ctx.step_id)
            .join(format!("cycle-{}", ctx.cycle));
        let (test_users, user_secrets) =
            load_workspace_test_users(&self.data_dir, &feature.workspace_id);
        let run_redactor = extend_redactor(&self.redactor, &user_secrets);
        let run_ctx = RunContext::new(&evidence, run_redactor.clone());
        let mut findings = Vec::new();
        let mut rows = Vec::new();
        let mut passed_evidence = Vec::new();
        let mut blocked_reason: Option<String> = None;

        match kind {
            KernStepKind::Checks => {
                let mut specs = Vec::new();
                for repo in &ctx.repos {
                    let Some(stored) = workspace
                        .repositories
                        .iter()
                        .find(|item| item.id == repo.repo_id)
                    else {
                        continue;
                    };
                    specs.push(RepoSpec {
                        id: repo.repo_id.clone(),
                        worktree: repo.worktree_path.clone(),
                        lint: stored.commands.lint.clone(),
                        typecheck: stored.commands.typecheck.clone(),
                        test: stored.commands.test.clone(),
                        build: stored.commands.build.clone(),
                        e2e: None,
                        env: crate::setup_flow::tools_env(&self.data_dir),
                    });
                }
                let report = run_checks(&specs, &run_ctx)
                    .await
                    .map_err(|err| EngineError::InvalidState(err.to_string()))?;
                for repo_report in &report.repos {
                    let spec = specs.iter().find(|item| item.id == repo_report.repo_id);
                    for check in &repo_report.checks {
                        let command = spec
                            .and_then(|item| item.command(check.kind))
                            .map(str::to_owned);
                        let status = status_name(check.status);
                        let cycle_log_ref = check
                            .log
                            .as_deref()
                            .map(|rel| format!("cycle-{}/{rel}", ctx.cycle));
                        let diagnosis = if check.status != OutcomeStatus::Passed
                            && check.status != OutcomeStatus::NotRun
                        {
                            let detail = failure_detail(
                                &evidence,
                                check.diagnosis.as_deref(),
                                check.log.as_deref(),
                                &run_redactor,
                            );
                            findings.push(format!(
                                "{}|{}|{detail}",
                                repo_report.repo_id,
                                check.kind.as_str(),
                            ));
                            Some(detail)
                        } else {
                            if check.status == OutcomeStatus::Passed
                                && check.kind == CheckKind::Test
                            {
                                passed_evidence.extend(
                                    self.tagged_evidence(
                                        &ctx,
                                        &repo_report.repo_id,
                                        &evidence,
                                        check.log.as_deref(),
                                    )
                                    .await?,
                                );
                            }
                            check.diagnosis.clone()
                        };
                        rows.push(row(
                            &ctx,
                            &repo_report.repo_id,
                            Some(check.kind.as_str().to_owned()),
                            command,
                            status,
                            diagnosis,
                            cycle_log_ref,
                        ));
                    }
                }
            }
            KernStepKind::FunctionalTests | KernStepKind::BrowserTests => {
                for repo in &ctx.repos {
                    let Some(stored) = workspace
                        .repositories
                        .iter()
                        .find(|item| item.id == repo.repo_id)
                    else {
                        continue;
                    };
                    let tests_dir = crate::qa_session::private_tests_dir(
                        &self.data_dir,
                        &ctx.feature_id,
                        &repo.repo_id,
                    );
                    if kind == KernStepKind::BrowserTests
                        && !crate::qa_session::has_test_files(&tests_dir)
                    {
                        // Only QA writes these tests. With QA off there is nothing to run and
                        // no reason to start the apps. The evidence gate still applies.
                        rows.push(row(
                            &ctx,
                            &repo.repo_id,
                            Some("browser".to_owned()),
                            None,
                            status_name(OutcomeStatus::NotRun),
                            Some("No hay tests de navegador de QA para correr.".to_owned()),
                            None,
                        ));
                        continue;
                    }
                    let mut services = plan
                        .as_ref()
                        .map(|plan| {
                            services_for(plan, &repo.repo_name, &repo.repo_id, &repo.worktree_path)
                        })
                        .unwrap_or_default();
                    // The workspace configuration wins; the plan is the alternative.
                    let e2e = stored
                        .commands
                        .e2e
                        .clone()
                        .filter(|command| !command.trim().is_empty())
                        .or_else(|| {
                            plan.as_ref()?
                                .repos
                                .iter()
                                .find(|item| {
                                    item.repo == repo.repo_name || item.repo == repo.repo_id
                                })?
                                .services
                                .iter()
                                .find_map(|service| service.e2e.clone())
                        });
                    if services.is_empty()
                        && (kind == KernStepKind::BrowserTests || e2e.is_some())
                        && let Some(fallback) =
                            fallback_repo_service(stored, &repo.repo_name, &repo.worktree_path)
                    {
                        services.push(fallback);
                    }
                    let starts_services = match kind {
                        KernStepKind::FunctionalTests => e2e.is_some() && !services.is_empty(),
                        KernStepKind::BrowserTests => !services.is_empty(),
                        _ => false,
                    };
                    let mut run_redactor = run_redactor.clone();
                    if starts_services {
                        let env_files =
                            resolve_env_files(Path::new(&stored.path), &stored.env_files);
                        match service_gate(&self.store, &ctx.feature_id, &env_files).await? {
                            ServiceGate::Approved => {}
                            ServiceGate::Denied => {
                                return Ok(StepResult::Blocked {
                                    reason: "El usuario no autorizó levantar las apps.".to_owned(),
                                });
                            }
                            ServiceGate::Ask { host } => {
                                return Ok(StepResult::NeedsServicePermission { host });
                            }
                        }
                        run_redactor =
                            give_env_to_services(&mut services, &run_redactor, &env_files);
                    }
                    let run_ctx = RunContext::new(&evidence, run_redactor.clone());
                    if kind == KernStepKind::FunctionalTests {
                        let spec = FunctionalSpec {
                            repo_id: repo.repo_id.clone(),
                            worktree: repo.worktree_path.clone(),
                            e2e: e2e.clone(),
                            env: Default::default(),
                            base_service: services.first().map(|service| service.id.clone()),
                            api_service: None,
                            test_users: test_users.clone(),
                            services,
                        };
                        let report = run_functional_tests(&spec, &run_ctx)
                            .await
                            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
                        let cycle_log_ref = report
                            .log
                            .as_deref()
                            .map(|rel| format!("cycle-{}/{rel}", ctx.cycle));
                        let diagnosis = if report.status == OutcomeStatus::Failed
                            || report.status == OutcomeStatus::Blocked
                        {
                            let detail = failure_detail(
                                &evidence,
                                report.diagnosis.as_deref(),
                                report.log.as_deref(),
                                &run_redactor,
                            );
                            findings.push(format!("{}|e2e|{detail}", repo.repo_id));
                            Some(detail)
                        } else {
                            if report.status == OutcomeStatus::Passed {
                                passed_evidence.extend(
                                    self.tagged_evidence(
                                        &ctx,
                                        &repo.repo_id,
                                        &evidence,
                                        report.log.as_deref(),
                                    )
                                    .await?,
                                );
                            }
                            report.diagnosis.clone()
                        };
                        rows.push(row(
                            &ctx,
                            &repo.repo_id,
                            Some("e2e".to_owned()),
                            e2e,
                            status_name(report.status),
                            diagnosis,
                            cycle_log_ref,
                        ));
                    } else {
                        let (playwright_bin, playwright_package) =
                            resolve_playwright(&self.data_dir, &repo.worktree_path);
                        let env = browser_env(&self.data_dir);
                        let spec = BrowserSpec {
                            repo_id: repo.repo_id.clone(),
                            worktree: repo.worktree_path.clone(),
                            tests_dir,
                            playwright_bin,
                            sandbox_profile: None,
                            playwright_package,
                            env,
                            base_service: services
                                .first()
                                .map(|service| service.id.clone())
                                .unwrap_or_else(|| "app".to_owned()),
                            api_service: None,
                            test_users: test_users.clone(),
                            services,
                        };
                        let report = run_browser_tests(&spec, &run_ctx)
                            .await
                            .map_err(|err| EngineError::InvalidState(err.to_string()))?;
                        let cycle_log_ref = report
                            .log
                            .as_deref()
                            .map(|rel| format!("cycle-{}/{rel}", ctx.cycle));
                        if report.status == OutcomeStatus::Blocked {
                            let detail = failure_detail(
                                &evidence,
                                report.diagnosis.as_deref(),
                                report.log.as_deref(),
                                &run_redactor,
                            );
                            blocked_reason = Some(detail.clone());
                            rows.push(row(
                                &ctx,
                                &repo.repo_id,
                                Some("browser".to_owned()),
                                None,
                                status_name(report.status),
                                Some(detail),
                                cycle_log_ref.clone(),
                            ));
                        } else if report.status == OutcomeStatus::Failed {
                            let detail = failure_detail(
                                &evidence,
                                report.diagnosis.as_deref(),
                                report.log.as_deref(),
                                &run_redactor,
                            );
                            findings.push(format!("{}|browser|{detail}", repo.repo_id));
                            rows.push(row(
                                &ctx,
                                &repo.repo_id,
                                Some("browser".to_owned()),
                                None,
                                status_name(report.status),
                                Some(detail),
                                cycle_log_ref.clone(),
                            ));
                        }
                        for criterion in &report.criteria {
                            let passed = criterion_passed(&criterion.cases);
                            rows.push(row(
                                &ctx,
                                &repo.repo_id,
                                Some(criterion.id.clone()),
                                Some(format!("@{}", criterion.id)),
                                if passed { "passed" } else { "failed" },
                                None,
                                cycle_log_ref.clone(),
                            ));
                            if passed {
                                passed_evidence.push(passed_row(
                                    &ctx,
                                    &repo.repo_id,
                                    &criterion.id,
                                    "test de navegador Playwright",
                                ));
                            }
                        }
                    }
                }
            }
            KernStepKind::Commit | KernStepKind::PullRequest | KernStepKind::ManualVerification => {
                return Ok(StepResult::Passed { output: None });
            }
        }

        if !rows.is_empty() {
            self.store.insert_verification_results(&rows).await?;
        }
        for evidence_row in &passed_evidence {
            self.store.upsert_criterion_evidence(evidence_row).await?;
        }
        if let Some(reason) = blocked_reason {
            return Ok(StepResult::Blocked { reason });
        }
        if findings.is_empty() {
            Ok(StepResult::Passed {
                output: Some(json!({ "checks": rows.len() })),
            })
        } else {
            Ok(StepResult::Failed { findings })
        }
    }
}

impl KernStepRunner for ProductionKernStepRunner {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        Box::pin(self.execute(ctx, kind))
    }
}

pub(crate) enum ServiceGate {
    Approved,
    Denied,
    Ask { host: String },
}

/// Hosts the user approved for a feature, in one text column.
pub(crate) const HOST_SEPARATOR: &str = ", ";

/// The approval covers the database hosts the user saw. A repository that points
/// to another database asks again.
pub(crate) async fn service_gate(
    store: &Store,
    feature_id: &str,
    env_files: &[String],
) -> Result<ServiceGate, EngineError> {
    let values = load_named_env(env_files, &DATABASE_HOST_VARS.map(str::to_owned));
    let host = database_host(&values);
    Ok(match store.get_service_permission(feature_id).await? {
        Some(record) if record.status == "denied" => ServiceGate::Denied,
        Some(record)
            if record.status == "approved"
                && (values.is_empty()
                    || record
                        .host
                        .as_deref()
                        .unwrap_or_default()
                        .split(HOST_SEPARATOR)
                        .any(|approved| approved == host)) =>
        {
            ServiceGate::Approved
        }
        _ => ServiceGate::Ask { host },
    })
}

/// Gives the approved apps their project env and returns a redactor that masks it.
/// The test suites never receive these values.
pub(crate) fn give_env_to_services(
    services: &mut [ServiceSpec],
    redactor: &Redactor,
    env_files: &[String],
) -> Redactor {
    let env = load_all_env(env_files);
    for service in services {
        service.env.clone_from(&env);
    }
    redactor_with_env(redactor, env_files)
}

/// `AC-n` ids tagged as `@AC-n` in `text`.
fn criterion_tags(text: &str) -> impl Iterator<Item = (usize, String)> + '_ {
    text.match_indices("@AC-").filter_map(|(index, tag)| {
        let digits: String = text[index + tag.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (!digits.is_empty()).then(|| (index, format!("AC-{digits}")))
    })
}

/// `AC-n` ids written as `ac_n_` in a test function name. Rust, Go and Python
/// identifiers cannot hold `@AC-n`.
fn identifier_ids(name: &str) -> Vec<String> {
    name.match_indices("ac_")
        .filter(|(index, _)| *index == 0 || name[..*index].ends_with('_'))
        .filter_map(|(index, tag)| {
            let rest = &name[index + tag.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let described = rest[digits.len()..]
                .strip_prefix('_')
                .is_some_and(|text| text.chars().filter(|ch| ch.is_alphanumeric()).count() >= 3);
            (!digits.is_empty() && described).then(|| format!("AC-{digits}"))
        })
        .collect()
}

/// A tagged test function declared on one source line.
fn tagged_function(line: &str) -> Option<String> {
    let mut rest = line.trim_start();
    for modifier in ["pub(crate) ", "pub ", "async "] {
        rest = rest.strip_prefix(modifier).unwrap_or(rest);
    }
    let rest = ["fn ", "func ", "def "]
        .iter()
        .find_map(|keyword| rest.strip_prefix(keyword))?;
    let name: String = rest
        .chars()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect();
    (!identifier_ids(&name).is_empty()).then_some(name)
}

fn tagged_names(line: &str) -> Vec<String> {
    let mut names = tagged_titles(line);
    names.extend(tagged_function(line));
    names
}

/// Quoted test names in one source line that carry a criterion tag.
///
/// A name that is only the tag is useless: it would match any older test.
fn tagged_titles(line: &str) -> Vec<String> {
    criterion_tags(line)
        .filter_map(|(index, id)| {
            let title = ['"', '\'', '`']
                .into_iter()
                .filter_map(|quote| {
                    let start = line[..index].rfind(quote)? + quote.len_utf8();
                    let end = index + line[index..].find(quote)?;
                    Some(&line[start..end])
                })
                .min_by_key(|title| title.len())?;
            let named = title
                .replace(&format!("@{id}"), "")
                .chars()
                .filter(|ch| ch.is_alphanumeric())
                .count();
            (named >= 3).then(|| title.to_owned())
        })
        .collect()
}

/// Tagged test names this feature added, from a `git diff` and its untracked files.
///
/// Suites keep the `@AC-n` tags of earlier features, and those prove nothing here.
fn new_titles(diff: &str, untracked: &[String]) -> BTreeSet<String> {
    let mut added = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for line in diff.lines() {
        if let Some(text) = line.strip_prefix('+') {
            added.extend(tagged_names(text));
        } else if let Some(text) = line.strip_prefix('-') {
            removed.extend(tagged_names(text));
        }
    }
    for text in untracked {
        added.extend(text.lines().flat_map(tagged_names));
    }
    added.difference(&removed).cloned().collect()
}

/// Criteria proven by a suite Kern ran: a new tagged test shown as passed in its log.
fn proven_criteria(log: &str, titles: &BTreeSet<String>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in log.lines() {
        for title in titles.iter().filter(|title| line.contains(title.as_str())) {
            // The name itself may say "skip" or "ok"; only the reporter's marks count.
            let marks = line.replace(title.as_str(), " ").to_lowercase();
            let skipped = ["skip", "ignored", "todo", "pending", "not ok"]
                .iter()
                .any(|word| marks.contains(word));
            let line = line.trim_start();
            // Vitest and TAP report individual cases on these lines.
            let quoted = !skipped
                && (line.starts_with(['✓', '✔', '√'])
                    || line.strip_prefix("ok ").is_some_and(|report| {
                        report
                            .split_once(" - ")
                            .is_some_and(|(_, name)| name.trim() == title)
                            || report.trim() == title
                    }));
            // libtest, pytest and `go test -v` name the case next to an exact verdict,
            // so a module called `pending` does not make it skipped.
            let named = |name: &str| name.rsplit("::").next() == Some(title.as_str());
            let libtest = line
                .strip_prefix("test ")
                .and_then(|report| report.strip_suffix(" ... ok"))
                .is_some_and(named);
            let pytest = line
                .split_once(" PASSED")
                .is_some_and(|(name, _)| named(name.split('[').next().unwrap_or(name)));
            let go = line
                .strip_prefix("--- PASS: ")
                .is_some_and(|report| report.split([' ', '/']).next() == Some(title.as_str()));
            if quoted || libtest || pytest || go {
                found.extend(criterion_tags(title).map(|(_, id)| id));
                found.extend(identifier_ids(title));
            }
        }
    }
    found
}

fn passed_row(
    ctx: &KernStepContext,
    repo_id: &str,
    criterion_id: &str,
    reason: &str,
) -> CriterionEvidenceRecord {
    CriterionEvidenceRecord {
        id: new_row_id(),
        feature_id: ctx.feature_id.clone(),
        criterion_id: criterion_id.to_owned(),
        repo_id: Some(repo_id.to_owned()),
        step_id: ctx.step_id.clone(),
        cycle: ctx.cycle,
        status: "PASSED".to_owned(),
        steps_text: None,
        expected_text: None,
        reason: Some(reason.to_owned()),
        created_at: String::new(),
    }
}

pub(crate) fn criterion_passed(cases: &[CaseResult]) -> bool {
    cases.iter().any(|case| case.status == CaseStatus::Passed)
        && cases
            .iter()
            .all(|case| matches!(case.status, CaseStatus::Passed | CaseStatus::Skipped))
}

pub(crate) fn browser_env(data_dir: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "PLAYWRIGHT_BROWSERS_PATH".to_owned(),
        data_dir.join("browsers").display().to_string(),
    );
    env
}

pub(crate) fn resolve_playwright(data_dir: &Path, worktree: &Path) -> (PathBuf, Option<PathBuf>) {
    let candidates = [
        (
            data_dir.join("browsers/node_modules/.bin/playwright"),
            Some(data_dir.join("browsers/node_modules/@playwright/test")),
        ),
        (
            data_dir.join("browsers/node_modules/@playwright/test/cli.js"),
            Some(data_dir.join("browsers/node_modules/@playwright/test")),
        ),
        (
            data_dir.join("browser/node_modules/.bin/playwright"),
            Some(data_dir.join("browser/node_modules/@playwright/test")),
        ),
        (
            data_dir.join("browser/node_modules/@playwright/test/cli.js"),
            Some(data_dir.join("browser/node_modules/@playwright/test")),
        ),
        (
            worktree.join("node_modules/.bin/playwright"),
            Some(worktree.join("node_modules/@playwright/test")),
        ),
        (
            worktree.join("node_modules/@playwright/test/cli.js"),
            Some(worktree.join("node_modules/@playwright/test")),
        ),
    ];
    for (bin, pkg) in candidates {
        if bin.is_file() {
            let resolved_pkg = pkg.filter(|dir| dir.is_dir());
            return (bin, resolved_pkg);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("playwright");
            if candidate.is_file() {
                return (candidate, None);
            }
        }
    }
    (data_dir.join("browsers/node_modules/.bin/playwright"), None)
}

pub(crate) fn load_workspace_test_users(
    data_dir: &Path,
    workspace_id: &str,
) -> (Vec<TestVar>, Vec<String>) {
    let path = data_dir.join(format!("{workspace_id}.test.env"));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return (Vec::new(), Vec::new());
    };
    let parsed = parse_dotenv_values(&raw);
    let mut vars = Vec::with_capacity(parsed.len());
    let mut secrets = Vec::with_capacity(parsed.len());
    for (name, value) in parsed {
        if !value.is_empty() {
            secrets.push(value.clone());
        }
        vars.push(TestVar { name, value });
    }
    (vars, secrets)
}

pub(crate) fn extend_redactor(base: &Redactor, secrets: &[String]) -> Redactor {
    if secrets.is_empty() {
        return base.clone();
    }
    let mut builder = RedactorBuilder::new();
    for secret in secrets {
        builder.add_secret(secret);
    }
    let extra = builder.build();
    base.merged_with(&extra)
}

pub(crate) fn failure_detail(
    evidence_dir: &Path,
    diagnosis: Option<&str>,
    log_ref: Option<&str>,
    redactor: &Redactor,
) -> String {
    if let Some(text) = diagnosis.map(str::trim).filter(|text| !text.is_empty()) {
        return redactor.redact(text);
    }
    if let Some(rel) = log_ref
        && let Ok(raw) = std::fs::read_to_string(evidence_dir.join(rel))
    {
        let redacted = redactor.redact(&raw);
        let excerpt = tail_excerpt(
            &redacted,
            MAX_FAILURE_EXCERPT_LINES,
            MAX_FAILURE_EXCERPT_CHARS,
        );
        if !excerpt.is_empty() {
            return excerpt;
        }
    }
    "falló".to_owned()
}

fn tail_excerpt(text: &str, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let start = lines.len().saturating_sub(max_lines);
    let joined = lines[start..].join("\n");
    let count = joined.chars().count();
    if count <= max_chars {
        joined
    } else {
        joined.chars().skip(count - max_chars).collect()
    }
}

pub(crate) fn services_for(
    plan: &crate::plan_schema::TechnicalPlan,
    repo_name: &str,
    repo_id: &str,
    worktree: &Path,
) -> Vec<ServiceSpec> {
    let Some(repo) = plan
        .repos
        .iter()
        .find(|item| item.repo == repo_name || item.repo == repo_id)
    else {
        return Vec::new();
    };
    repo.services
        .iter()
        .map(|service| service_spec(service, worktree))
        .collect()
}

pub(crate) fn fallback_repo_service(
    repo: &store::Repository,
    repo_name: &str,
    worktree: &Path,
) -> Option<ServiceSpec> {
    let start = repo
        .commands
        .start
        .as_deref()
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty())?;
    let port = repo.port?;
    Some(ServiceSpec {
        id: repo_name.to_owned(),
        worktree: worktree.to_path_buf(),
        start: start.to_owned(),
        port,
        // Browser suites open the app itself; a web app has no `/health` by convention.
        health_path: "/".to_owned(),
        env: Default::default(),
    })
}

fn service_spec(service: &ServicePlan, worktree: &Path) -> ServiceSpec {
    ServiceSpec {
        id: service.id.clone(),
        worktree: worktree.to_path_buf(),
        start: service.start.clone(),
        port: service.port,
        health_path: service
            .health_path
            .clone()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/health".to_owned()),
        env: Default::default(),
    }
}

fn status_name(status: OutcomeStatus) -> &'static str {
    match status {
        OutcomeStatus::Passed => "passed",
        OutcomeStatus::Failed => "failed",
        OutcomeStatus::Blocked => "blocked",
        OutcomeStatus::NotRun => "not_run",
    }
}

fn row(
    ctx: &KernStepContext,
    repo_id: &str,
    check_name: Option<String>,
    command: Option<String>,
    status: &str,
    diagnosis: Option<String>,
    log_ref: Option<String>,
) -> VerificationResultRecord {
    VerificationResultRecord {
        id: new_row_id(),
        feature_id: ctx.feature_id.clone(),
        repo_id: repo_id.to_owned(),
        step_id: ctx.step_id.clone(),
        cycle: ctx.cycle,
        check_name,
        command,
        status: status.to_owned(),
        diagnosis,
        log_ref,
        created_at: String::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::plan_schema::{RepoPlan, TechnicalPlan};

    fn case(status: CaseStatus) -> CaseResult {
        CaseResult {
            title: "t".to_owned(),
            status,
            attempts: 1,
            screenshots: Vec::new(),
        }
    }

    #[test]
    fn criterion_passed_rejects_empty_all_skipped_and_failed() {
        assert!(!criterion_passed(&[]));
        assert!(!criterion_passed(&[case(CaseStatus::Skipped)]));
        assert!(!criterion_passed(&[
            case(CaseStatus::Passed),
            case(CaseStatus::Failed)
        ]));
        assert!(criterion_passed(&[case(CaseStatus::Passed)]));
        assert!(criterion_passed(&[
            case(CaseStatus::Passed),
            case(CaseStatus::Skipped)
        ]));
    }

    #[test]
    fn only_new_tagged_tests_shown_as_passed_prove_a_criterion() {
        let diff = "\
--- a/home.test.ts\n\
+++ b/home.test.ts\n\
+it('carga todo @AC-1', () => {})\n\
+it('later @AC-2', () => {})\n\
+it('broken @AC-3', () => {})\n\
+it(\"it's other @AC-4\", () => {})\n\
+it('@AC-6', () => {})\n\
-it('moved @AC-7', () => {})\n\
+  it('moved @AC-7', () => {})\n";
        let titles = new_titles(diff, &["test(`menu @AC-12`, fn)\n".to_owned()]);
        let log = "\
 ✓ home > carga todo @AC-1 12ms\n\
 ↓ home > later @AC-2 [skipped]\n\
 × home > broken @AC-3\n\
not ok 4 - it's other @AC-4\n\
 ✓ home > from an older feature @AC-5\n\
 ✓ home > @AC-6\n\
 ✓ home > moved @AC-7\n\
ok 5 - menu @AC-12\n";
        assert_eq!(
            proven_criteria(log, &titles),
            BTreeSet::from(["AC-1".to_owned(), "AC-12".to_owned()])
        );
    }

    #[test]
    fn identifier_tags_prove_criteria_in_cargo_go_and_pytest_output() {
        let diff = "\
+    fn ac_1_health_returns_ok() {}\n\
+    async fn ac_2_rejects_empty() {}\n\
+func Test_ac_3_lists(t *testing.T) {}\n\
+def test_ac_4_creates():\n\
+    fn ac_5_ignored_case() {}\n\
+    fn ac_6_() {}\n\
+    fn mac_7_address() {}\n";
        let titles = new_titles(diff, &[]);
        let log = "\
     Running unittests src/lib.rs (target/debug/deps/app-1)\n\
\n\
running 3 tests\n\
test pending::tests::ac_1_health_returns_ok ... ok\n\
test tests::ac_2_rejects_empty ... FAILED\n\
test tests::ac_5_ignored_case ... ignored\n\
--- PASS: Test_ac_3_lists (0.00s)\n\
tests/test_api.py::test_ac_4_creates PASSED      [100%]\n";
        assert_eq!(
            proven_criteria(log, &titles),
            BTreeSet::from(["AC-1".to_owned(), "AC-3".to_owned(), "AC-4".to_owned()])
        );
    }

    #[tokio::test]
    async fn service_approval_covers_only_the_hosts_the_user_saw() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
        let workspace = store
            .create_workspace(store::NewWorkspace {
                name: "Hosts".to_owned(),
                root_path: None,
                repositories: Vec::new(),
            })
            .await
            .unwrap();
        let feature_id = store
            .create_running_feature_at(&workspace.workspace.id, "t", "d", "setter", 1)
            .await
            .unwrap()
            .0
            .id;
        let env_file = |name: &str, host: &str| {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!("DATABASE_HOST={host}\nAPP_KEY=app-key-value\n"),
            )
            .unwrap();
            vec![path.display().to_string()]
        };
        let seen = env_file("a.env", "a.example.test");
        let unseen = env_file("b.env", "b.example.test");
        store
            .save_service_permission(&store::ServicePermissionRecord {
                feature_id: feature_id.clone(),
                status: "approved".to_owned(),
                host: Some("a.example.test".to_owned()),
                decided_at: String::new(),
            })
            .await
            .unwrap();
        assert!(matches!(
            service_gate(&store, &feature_id, &seen).await.unwrap(),
            ServiceGate::Approved
        ));
        assert!(matches!(
            service_gate(&store, &feature_id, &[]).await.unwrap(),
            ServiceGate::Approved
        ));
        assert!(matches!(
            service_gate(&store, &feature_id, &unseen).await.unwrap(),
            ServiceGate::Ask { host } if host == "b.example.test"
        ));

        let mut services = vec![ServiceSpec {
            id: "web".to_owned(),
            worktree: dir.path().to_path_buf(),
            start: "true".to_owned(),
            port: 1,
            health_path: "/".to_owned(),
            env: Default::default(),
        }];
        let redactor = give_env_to_services(&mut services, &Redactor::new(), &seen);
        assert_eq!(
            services[0].env.get("APP_KEY").map(String::as_str),
            Some("app-key-value")
        );
        assert!(
            !redactor
                .redact("boot app-key-value")
                .contains("app-key-value")
        );
    }

    #[test]
    fn failure_detail_reads_and_redacts_log_when_diagnosis_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("checks/app");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::write(
            log_dir.join("test.log"),
            "running 1 test\nerror: secret-token-123 broke assertion\n",
        )
        .unwrap();
        let mut builder = RedactorBuilder::new();
        builder.add_secret("secret-token-123");
        let redactor = builder.build();
        let detail = failure_detail(dir.path(), None, Some("checks/app/test.log"), &redactor);
        assert!(detail.contains("broke assertion"), "{detail}");
        assert!(!detail.contains("secret-token-123"), "{detail}");
        assert!(detail.contains(kern_core::REDACTED), "{detail}");
    }

    #[test]
    fn services_for_keeps_services_without_e2e_for_browser_tests() {
        let plan = TechnicalPlan {
            repos: vec![RepoPlan {
                repo: "web".to_owned(),
                steps: vec!["ui".to_owned()],
                likely_files: Vec::new(),
                env_vars: Vec::new(),
                risks: Vec::new(),
                verification: Vec::new(),
                services: vec![ServicePlan {
                    id: "frontend".to_owned(),
                    start: "pnpm dev:web".to_owned(),
                    port: 5173,
                    health_path: Some("/".to_owned()),
                    e2e: None,
                }],
                tasks: Vec::new(),
            }],
            local_setup: Vec::new(),
            external_setup: Vec::new(),
        };
        let services = services_for(&plan, "web", "repo-1", Path::new("/tmp/wt"));
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].id, "frontend");
        assert_eq!(services[0].port, 5173);
    }

    #[test]
    fn resolve_playwright_finds_installed_binary_under_data_dir_or_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let worktree = dir.path().join("wt");
        let wt_bin = worktree.join("node_modules/.bin/playwright");
        std::fs::create_dir_all(wt_bin.parent().unwrap()).unwrap();
        std::fs::write(&wt_bin, "#!/bin/sh\n").unwrap();
        let (found, _) = resolve_playwright(&data_dir, &worktree);
        assert_eq!(found, wt_bin);

        let data_bin = data_dir.join("browsers/node_modules/.bin/playwright");
        std::fs::create_dir_all(data_bin.parent().unwrap()).unwrap();
        std::fs::write(&data_bin, "#!/bin/sh\n").unwrap();
        let (found_data, _) = resolve_playwright(&data_dir, &worktree);
        assert_eq!(found_data, data_bin);
    }
}
