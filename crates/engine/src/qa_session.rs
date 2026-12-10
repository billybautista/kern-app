//! QA may only leave Playwright tests in a private directory outside the repo.
//!
//! Anything else written during the QA turn is restored from the snapshot taken
//! before the turn, so Developer work already in the worktree stays.
//! Criteria are approved only after Playwright executes and passes `@AC-n` cases.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use agents::BoxFuture;
use kern_core::Redactor;
use store::Store;
use tokio::process::Command;
use verify::{
    BrowserSpec, DEFAULT_COMMAND_TIMEOUT, OutcomeStatus, RunContext, parse_playwright_report,
};

use crate::error::EngineError;
use crate::session_services::{
    RepoServices, SERVICES_DENIED, ServiceRefusal, active_worktrees, all_services,
    approve_services, load_session_services, owner_of,
};
use crate::verification::{
    SharedSuite, browser_env, criterion_passed, extend_redactor, failure_detail,
    load_workspace_test_users, local_git, resolve_playwright, session_finding,
};

const STANDALONE_CONFIG_JS: &str = r#"module.exports = {
  testDir: process.env.KERN_PW_TEST_DIR,
  outputDir: process.env.KERN_PW_OUTPUT,
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 30000,
  reporter: [["json"]],
  use: {
    browserName: "chromium",
    headless: true,
    screenshot: "on",
    trace: "off",
    video: "off",
  },
};
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QaCriterion {
    pub id: String,
    pub passed: bool,
}

#[derive(Debug, Clone)]
pub struct QaRunRequest {
    pub feature_id: String,
    pub workspace_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub repo_id: String,
    pub worktree: PathBuf,
    pub tests_dir: PathBuf,
    pub data_dir: PathBuf,
    pub env_files: Vec<String>,
    pub repo_checkout_path: PathBuf,
    /// The running services of the feature, shared with its other test steps.
    pub session: crate::test_session::TestSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QaRunOutcome {
    Completed {
        criteria: Vec<QaCriterion>,
        findings: Vec<String>,
    },
    NeedsServicePermission {
        host: String,
    },
    Blocked {
        reason: String,
    },
}

pub trait QaRunner: Send + Sync {
    fn run(&self, request: QaRunRequest) -> BoxFuture<'_, QaRunOutcome>;
}

/// Real QA runner that executes Playwright tests and only marks criteria passed
/// from verified Playwright JSON results.
pub struct PlaywrightQaRunner {
    pub store: Store,
    pub redactor: Redactor,
}

impl PlaywrightQaRunner {
    pub fn new(store: Store, redactor: Redactor) -> Arc<Self> {
        Arc::new(Self { store, redactor })
    }

    /// Every worktree of the feature and the services they bring to its session.
    async fn session_of(
        &self,
        request: &QaRunRequest,
    ) -> Result<(Vec<(String, PathBuf)>, Vec<RepoServices>), EngineError> {
        let mut worktrees = active_worktrees(&self.store, &request.feature_id).await?;
        if !worktrees.iter().any(|(id, _)| *id == request.repo_id) {
            worktrees.push((request.repo_id.clone(), request.worktree.clone()));
        }
        let repos = load_session_services(
            &self.store,
            &request.feature_id,
            &request.workspace_id,
            &worktrees,
            request.session.leases(),
        )
        .await?;
        Ok((worktrees, repos))
    }

    async fn execute(&self, request: QaRunRequest) -> QaRunOutcome {
        match retain_test_files(&request.tests_dir) {
            Ok(true) => {}
            Err(err) => {
                return QaRunOutcome::Blocked {
                    reason: self.redactor.redact(&err.to_string()),
                };
            }
            Ok(false) => {
                return QaRunOutcome::Completed {
                    criteria: Vec::new(),
                    findings: vec![format!(
                        "{}|qa|QA no escribió ningún archivo de test Playwright.",
                        request.repo_id
                    )],
                };
            }
        }
        if !cfg!(target_os = "macos") {
            return QaRunOutcome::Blocked {
                reason: "El aislamiento de QA requiere macOS.".to_owned(),
            };
        }
        let (playwright_bin, playwright_package) =
            resolve_playwright(&request.data_dir, &request.worktree);
        if !playwright_bin.is_file() {
            return QaRunOutcome::Blocked {
                reason: "Playwright no está instalado: no se encontró el ejecutable local."
                    .to_owned(),
            };
        }

        let evidence_dir = request
            .data_dir
            .join("evidence")
            .join(&request.feature_id)
            .join(&request.step_id)
            .join(format!("cycle-{}", request.cycle));
        let (test_users, user_secrets) =
            load_workspace_test_users(&request.data_dir, &request.workspace_id);
        let run_redactor = extend_redactor(&self.redactor, &user_secrets);

        let (worktrees, repos) = match self.session_of(&request).await {
            Ok(session) => session,
            Err(err) => {
                return QaRunOutcome::Blocked {
                    reason: run_redactor.redact(&err.to_string()),
                };
            }
        };
        let base_service = repos
            .iter()
            .find(|repo| repo.repo_id == request.repo_id)
            .and_then(|repo| repo.services.first())
            .map(|service| service.id.clone());

        let runtime = evidence_dir.join("browser");
        if let Err(err) = fs::create_dir_all(&runtime) {
            return QaRunOutcome::Blocked {
                reason: run_redactor.redact(&err.to_string()),
            };
        }
        let suite_env_files: Vec<_> = request
            .env_files
            .iter()
            .flat_map(|name| {
                [
                    request.repo_checkout_path.join(name),
                    request.worktree.join(name),
                ]
            })
            .collect();
        let service_ports: Vec<_> = if base_service.is_some() {
            all_services(&repos)
                .iter()
                .map(|service| service.port)
                .collect()
        } else {
            Vec::new()
        };
        let profile = match agents::filesystem_sandbox::qa_test_profile(
            &request.data_dir,
            &runtime,
            &request.tests_dir,
            &suite_env_files,
            &service_ports,
        ) {
            Ok(profile) => profile,
            Err(err) => {
                return QaRunOutcome::Blocked {
                    reason: run_redactor.redact(&err.to_string()),
                };
            }
        };

        if let Some(base_service) = base_service {
            let approved =
                match approve_services(&self.store, &request.feature_id, &repos, &run_redactor)
                    .await
                {
                    Ok(Ok(approved)) => approved,
                    Ok(Err(ServiceRefusal::Denied)) => {
                        return QaRunOutcome::Blocked {
                            reason: SERVICES_DENIED.to_owned(),
                        };
                    }
                    Ok(Err(ServiceRefusal::Ask { host })) => {
                        return QaRunOutcome::NeedsServicePermission { host };
                    }
                    Err(err) => {
                        return QaRunOutcome::Blocked {
                            reason: run_redactor.redact(&err.to_string()),
                        };
                    }
                };
            let run_redactor = approved.redactor;
            let mut run_ctx = RunContext::new(&evidence_dir, run_redactor.clone());
            run_ctx.processes = request.session.processes();
            // Services this suite starts run the agents' code too.
            let service_worktrees: Vec<_> = std::iter::once(request.worktree.clone())
                .chain(
                    all_services(&repos)
                        .into_iter()
                        .map(|service| service.worktree),
                )
                .collect();
            let checkouts = [(
                request.repo_checkout_path.clone(),
                request.env_files.clone(),
            )];
            run_ctx.sandbox_profile = match crate::verification::verification_sandbox(
                &request.data_dir,
                &evidence_dir,
                &checkouts,
                &service_worktrees,
            ) {
                Ok(profile) => profile,
                Err(err) => {
                    return QaRunOutcome::Blocked {
                        reason: run_redactor.redact(&err.to_string()),
                    };
                }
            };

            let spec = BrowserSpec {
                repo_id: request.repo_id.clone(),
                worktree: request.worktree.clone(),
                tests_dir: request.tests_dir.clone(),
                only_criteria: Vec::new(),
                playwright_bin,
                playwright_package,
                env: qa_browser_env(&request.data_dir, &runtime),
                sandbox_profile: Some(profile),
                base_service,
                api_service: None,
                test_users,
                services: approved.specs,
            };
            let suite = SharedSuite {
                session: &request.session,
                git: local_git(&request.data_dir),
                worktrees: &worktrees,
                ctx: &run_ctx,
            };
            let report = match suite.browser(&spec).await {
                Ok(Ok(report)) => report,
                Ok(Err(failure)) => {
                    let owner = failure
                        .service
                        .as_deref()
                        .and_then(|id| owner_of(&repos, id))
                        .map(str::to_owned);
                    return match session_finding(&request.repo_id, "qa", owner, &failure) {
                        Some(finding) => QaRunOutcome::Completed {
                            criteria: Vec::new(),
                            findings: vec![finding],
                        },
                        None => QaRunOutcome::Blocked {
                            reason: failure.diagnosis,
                        },
                    };
                }
                Err(err) => {
                    return QaRunOutcome::Blocked {
                        reason: run_redactor.redact(&err.to_string()),
                    };
                }
            };
            let criteria: Vec<QaCriterion> = report
                .criteria
                .iter()
                .map(|criterion| QaCriterion {
                    id: criterion.id.clone(),
                    passed: criterion_passed(&criterion.cases),
                })
                .collect();
            return match report.status {
                OutcomeStatus::Passed => QaRunOutcome::Completed {
                    criteria,
                    findings: Vec::new(),
                },
                OutcomeStatus::Blocked => QaRunOutcome::Blocked {
                    reason: failure_detail(
                        &evidence_dir,
                        report.diagnosis.as_deref(),
                        report.log.as_deref(),
                        &run_redactor,
                    ),
                },
                OutcomeStatus::Failed | OutcomeStatus::NotRun => QaRunOutcome::Completed {
                    criteria,
                    findings: vec![format!(
                        "{}|qa|{}",
                        request.repo_id,
                        failure_detail(
                            &evidence_dir,
                            report.diagnosis.as_deref(),
                            report.log.as_deref(),
                            &run_redactor,
                        )
                    )],
                },
            };
        }

        run_standalone_playwright(
            &request,
            &playwright_bin,
            playwright_package.as_deref(),
            &evidence_dir,
            &test_users,
            &run_redactor,
            &profile,
        )
        .await
    }
}

impl QaRunner for PlaywrightQaRunner {
    fn run(&self, request: QaRunRequest) -> BoxFuture<'_, QaRunOutcome> {
        Box::pin(self.execute(request))
    }
}

async fn run_standalone_playwright(
    request: &QaRunRequest,
    playwright_bin: &Path,
    playwright_package: Option<&Path>,
    evidence_dir: &Path,
    test_users: &[verify::TestVar],
    redactor: &Redactor,
    profile: &str,
) -> QaRunOutcome {
    let browser_dir = evidence_dir.join("browser");
    let output_dir = browser_dir.join("output");
    if let Err(err) = fs::create_dir_all(&output_dir) {
        return QaRunOutcome::Blocked {
            reason: redactor.redact(&err.to_string()),
        };
    }
    let config_path = browser_dir.join("playwright.config.cjs");
    if let Err(err) = write_private_file(&config_path, STANDALONE_CONFIG_JS.as_bytes()) {
        return QaRunOutcome::Blocked {
            reason: redactor.redact(&err.to_string()),
        };
    }

    let mut env = minimal_host_env();
    for (k, v) in qa_browser_env(&request.data_dir, &browser_dir) {
        env.insert(k, v);
    }
    for user in test_users {
        env.insert(user.name.clone(), user.value.clone());
    }
    env.insert(
        "PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD".to_owned(),
        "1".to_owned(),
    );
    env.insert(
        "KERN_PW_TEST_DIR".to_owned(),
        request.tests_dir.display().to_string(),
    );
    env.insert(
        "KERN_PW_OUTPUT".to_owned(),
        output_dir.display().to_string(),
    );
    if let Some(pkg) = playwright_package {
        env.insert(
            "KERN_PLAYWRIGHT_PACKAGE".to_owned(),
            pkg.display().to_string(),
        );
        if let Some(modules) = pkg.parent().and_then(Path::parent)
            && modules.file_name().and_then(|n| n.to_str()) == Some("node_modules")
        {
            env.insert("NODE_PATH".to_owned(), modules.display().to_string());
        }
    }

    let (program, mut args) = if playwright_bin.extension().and_then(|e| e.to_str()) == Some("js") {
        (
            "node".to_owned(),
            vec![playwright_bin.display().to_string()],
        )
    } else {
        (playwright_bin.display().to_string(), Vec::new())
    };
    args.extend([
        "test".to_owned(),
        "--config".to_owned(),
        config_path.display().to_string(),
        "--browser".to_owned(),
        "chromium".to_owned(),
    ]);

    let mut cmd = Command::new(agents::filesystem_sandbox::SANDBOX_EXEC);
    cmd.args(["-p", profile, &program])
        .args(&args)
        .current_dir(&request.worktree)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(DEFAULT_COMMAND_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => {
            return QaRunOutcome::Blocked {
                reason: redactor.redact(&err.to_string()),
            };
        }
        Err(_) => {
            return QaRunOutcome::Completed {
                criteria: Vec::new(),
                findings: vec![format!(
                    "{}|qa|La suite Playwright de QA superó el plazo.",
                    request.repo_id
                )],
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let parsed = parse_playwright_report(&stdout, evidence_dir, redactor);
    let _ = fs::remove_dir_all(&output_dir);

    if let Some(err) = parsed.error {
        let detail = if !stderr.trim().is_empty() {
            redactor.redact(stderr.trim())
        } else {
            redactor.redact(&err)
        };
        return QaRunOutcome::Completed {
            criteria: Vec::new(),
            findings: vec![format!("{}|qa|{detail}", request.repo_id)],
        };
    }

    let criteria: Vec<QaCriterion> = parsed
        .criteria
        .iter()
        .map(|criterion| QaCriterion {
            id: criterion.id.clone(),
            passed: criterion_passed(&criterion.cases),
        })
        .collect();

    if output.status.success() {
        QaRunOutcome::Completed {
            criteria,
            findings: Vec::new(),
        }
    } else {
        let detail = parsed
            .note
            .or_else(|| {
                let text = stderr.trim();
                (!text.is_empty()).then(|| redactor.redact(text))
            })
            .unwrap_or_else(|| "La suite Playwright de QA falló.".to_owned());
        QaRunOutcome::Completed {
            criteria,
            findings: vec![format!("{}|qa|{detail}", request.repo_id)],
        }
    }
}

fn minimal_host_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for key in ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "USER"] {
        if let Ok(value) = std::env::var(key) {
            env.insert(key.to_owned(), value);
        }
    }
    env
}

fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

fn qa_browser_env(data_dir: &Path, runtime: &Path) -> BTreeMap<String, String> {
    let mut env = browser_env(data_dir);
    env.insert("TMPDIR".to_owned(), runtime.to_string_lossy().into_owned());
    env
}

fn is_test_file(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        [".spec.ts", ".spec.js", ".test.ts", ".test.js"]
            .iter()
            .any(|ext| name.ends_with(ext))
    })
}

pub(crate) fn has_test_files(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| {
            kind.is_dir() && has_test_files(&entry.path())
                || kind.is_file() && is_test_file(&entry.file_name())
        })
    })
}

fn retain_test_files(dir: &Path) -> io::Result<bool> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::other("invalid QA test directory"));
    }
    let mut found = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            found |= retain_test_files(&entry.path())?;
        } else if file_type.is_file() && is_test_file(&entry.file_name()) {
            found = true;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(found)
}

#[derive(Debug)]
pub struct WorktreeSnapshot {
    root: (u64, u64),
    root_mode: u32,
    entries: BTreeMap<PathBuf, SnapshotEntry>,
}

#[derive(Debug, PartialEq, Eq)]
enum SnapshotEntry {
    Directory(u32),
    File { mode: u32, bytes: Vec<u8> },
    Symlink(PathBuf),
}

use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

pub fn snapshot_worktree(root: &Path) -> io::Result<WorktreeSnapshot> {
    let metadata = worktree_metadata(root)?;
    let mut entries = BTreeMap::new();
    walk_snapshot(root, Path::new(""), &mut entries)?;
    Ok(WorktreeSnapshot {
        root: (metadata.dev(), metadata.ino()),
        root_mode: metadata.permissions().mode() & 0o7777,
        entries,
    })
}

fn worktree_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("QA worktree root is not a directory"));
    }
    Ok(metadata)
}

fn walk_snapshot(
    root: &Path,
    relative: &Path,
    entries: &mut BTreeMap<PathBuf, SnapshotEntry>,
) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let child = relative.join(entry.file_name());
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        let mode = metadata.permissions().mode() & 0o7777;
        let saved = if metadata.is_dir() {
            walk_snapshot(root, &child, entries)?;
            SnapshotEntry::Directory(mode)
        } else if metadata.is_symlink() {
            SnapshotEntry::Symlink(fs::read_link(path)?)
        } else if metadata.is_file() {
            SnapshotEntry::File {
                mode,
                bytes: fs::read(path)?,
            }
        } else {
            return Err(io::Error::other("unsupported file type in QA snapshot"));
        };
        entries.insert(child, saved);
    }
    Ok(())
}

/// The provider turn has ended. Reconcile directory entries from the root down,
/// so a symlink is removed before any of its former children are accessed.
pub fn restore_worktree(root: &Path, snapshot: &WorktreeSnapshot) -> io::Result<()> {
    let metadata = worktree_metadata(root)?;
    if (metadata.dev(), metadata.ino()) != snapshot.root {
        return Err(io::Error::other("QA worktree root was replaced"));
    }
    restore_mode(root, snapshot.root_mode | 0o700)?;
    restore_directory(root, Path::new(""), &snapshot.entries)?;
    restore_mode(root, snapshot.root_mode)
}

fn restore_directory(
    root: &Path,
    relative: &Path,
    entries: &BTreeMap<PathBuf, SnapshotEntry>,
) -> io::Result<()> {
    let dir = root.join(relative);
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let saved = entries.get(&relative.join(entry.file_name()));
        let keep = match saved {
            Some(SnapshotEntry::Directory(_)) => kind.is_dir(),
            Some(SnapshotEntry::File { .. }) => kind.is_file(),
            Some(SnapshotEntry::Symlink(target)) => {
                kind.is_symlink() && fs::read_link(entry.path())? == *target
            }
            None => false,
        };
        if !keep {
            if kind.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }

    for (child, saved) in entries.range(relative.to_path_buf()..) {
        if !child.starts_with(relative) {
            break;
        }
        if child.parent() != Some(relative) {
            continue;
        }
        let path = root.join(child);
        match saved {
            SnapshotEntry::Directory(mode) => {
                if !path.exists() {
                    fs::create_dir(&path)?;
                }
                restore_mode(&path, *mode | 0o700)?;
                restore_directory(root, child, entries)?;
                restore_mode(&path, *mode)?;
            }
            SnapshotEntry::Symlink(target) => {
                if path
                    .symlink_metadata()
                    .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
                {
                    symlink(target, &path)?;
                }
            }
            SnapshotEntry::File { mode, bytes } => {
                let unchanged = match path.symlink_metadata() {
                    Ok(meta) if meta.is_file() => {
                        meta.permissions().mode() & 0o7777 == *mode && fs::read(&path)? == *bytes
                    }
                    Ok(_) => {
                        return Err(io::Error::other("QA worktree entry changed during restore"));
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                    Err(err) => return Err(err),
                };
                if !unchanged {
                    // Rename replaces the directory entry, including a hard link, without writing through it.
                    let mut temporary = tempfile::NamedTempFile::new_in(&dir)?;
                    temporary.write_all(bytes)?;
                    temporary
                        .as_file()
                        .set_permissions(fs::Permissions::from_mode(*mode))?;
                    temporary.persist(&path)?;
                }
            }
        }
    }
    Ok(())
}

fn matches_snapshot(root: &Path, snapshot: &WorktreeSnapshot) -> io::Result<bool> {
    let mut seen = 0;
    Ok(
        matches_directory(root, Path::new(""), &snapshot.entries, &mut seen)?
            && seen == snapshot.entries.len(),
    )
}

/// Reads one file at a time: a second full snapshot would double the memory.
fn matches_directory(
    root: &Path,
    relative: &Path,
    entries: &BTreeMap<PathBuf, SnapshotEntry>,
    seen: &mut usize,
) -> io::Result<bool> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let child = relative.join(entry.file_name());
        let metadata = fs::symlink_metadata(entry.path())?;
        let mode = metadata.permissions().mode() & 0o7777;
        let same = match entries.get(&child) {
            Some(SnapshotEntry::Directory(saved)) => {
                metadata.is_dir()
                    && mode == *saved
                    && matches_directory(root, &child, entries, seen)?
            }
            Some(SnapshotEntry::Symlink(target)) => {
                metadata.is_symlink() && fs::read_link(entry.path())? == *target
            }
            Some(SnapshotEntry::File { mode: saved, bytes }) => {
                metadata.is_file()
                    && mode == *saved
                    && metadata.len() == bytes.len() as u64
                    && fs::read(entry.path())? == *bytes
            }
            None => false,
        };
        if !same {
            return Ok(false);
        }
        *seen += 1;
    }
    Ok(true)
}

fn restore_mode(path: &Path, mode: u32) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::Error::other(
            "QA worktree directory changed during restore",
        ));
    }
    if metadata.permissions().mode() & 0o7777 != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Reverts QA's edits however the turn ends: finished, failed, paused or aborted.
pub(crate) struct QaWorktreeGuard {
    root: PathBuf,
    snapshot: Option<WorktreeSnapshot>,
}

impl QaWorktreeGuard {
    pub(crate) fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.to_path_buf(),
            snapshot: Some(snapshot_worktree(root)?),
        })
    }

    /// Whether the turn left every file as it was, ignored ones included.
    pub(crate) fn is_unchanged(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|snapshot| matches_snapshot(&self.root, snapshot).unwrap_or(false))
    }

    pub(crate) fn restore(mut self) -> io::Result<()> {
        match self.snapshot.take() {
            Some(snapshot) => restore_worktree(&self.root, &snapshot),
            None => Ok(()),
        }
    }
}

impl Drop for QaWorktreeGuard {
    fn drop(&mut self) {
        if let Some(snapshot) = self.snapshot.take()
            && let Err(err) = restore_worktree(&self.root, &snapshot)
        {
            tracing::error!(error = %err, "could not revert the QA worktree edits");
        }
    }
}

pub fn private_tests_dir(data_dir: &Path, feature_id: &str, repo_id: &str) -> PathBuf {
    data_dir.join("qa").join(feature_id).join(repo_id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn restore_drops_qa_edits_and_keeps_developer_files_and_private_tests() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        let private_dir = root.path().join("qa");
        fs::create_dir_all(work.join("src")).unwrap();
        fs::create_dir_all(&private_dir).unwrap();
        fs::write(work.join("README.md"), "original\n").unwrap();
        fs::write(work.join("src").join("feature.rs"), "fn feature() {}\n").unwrap();
        let snapshot = snapshot_worktree(&work).unwrap();

        fs::write(work.join("README.md"), "qa changed this\n").unwrap();
        fs::write(work.join("src-evil.rs"), "qa\n").unwrap();
        fs::write(
            private_dir.join("home.spec.ts"),
            "test('@AC-1', () => {})\n",
        )
        .unwrap();
        restore_worktree(&work, &snapshot).unwrap();

        assert_eq!(
            fs::read_to_string(work.join("README.md")).unwrap(),
            "original\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("src").join("feature.rs")).unwrap(),
            "fn feature() {}\n"
        );
        assert!(!work.join("src-evil.rs").exists());
        assert!(private_dir.join("home.spec.ts").exists());
    }

    #[test]
    fn restores_large_files_modes_and_links_without_following_replacements() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("work");
        let outside = root.path().join("outside");
        fs::create_dir_all(work.join("src")).unwrap();
        fs::create_dir(&outside).unwrap();
        let original = vec![b'x'; 1_000_001];
        fs::write(work.join("src/file"), &original).unwrap();
        fs::set_permissions(work.join("src/file"), fs::Permissions::from_mode(0o751)).unwrap();
        fs::write(outside.join("file"), b"outside").unwrap();
        symlink("src/file", work.join("old-link")).unwrap();
        let snapshot = snapshot_worktree(&work).unwrap();

        fs::remove_dir_all(work.join("src")).unwrap();
        symlink(&outside, work.join("src")).unwrap();
        fs::remove_file(work.join("old-link")).unwrap();
        fs::create_dir(work.join("old-link")).unwrap();
        symlink(&outside, work.join("new-link")).unwrap();

        restore_worktree(&work, &snapshot).unwrap();
        assert_eq!(fs::read(work.join("src/file")).unwrap(), original);
        assert_eq!(
            fs::metadata(work.join("src/file")).unwrap().mode() & 0o7777,
            0o751
        );
        assert_eq!(
            fs::read_link(work.join("old-link")).unwrap(),
            Path::new("src/file")
        );
        assert!(!work.join("new-link").exists());
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"outside");
    }

    #[test]
    fn an_interrupted_qa_turn_still_reverts_its_edits() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("app.rs"), "original\n").unwrap();
        let guard = QaWorktreeGuard::new(root.path()).unwrap();
        assert!(guard.is_unchanged());
        fs::write(root.path().join("app.rs"), "qa\n").unwrap();
        assert!(!guard.is_unchanged());
        fs::write(root.path().join("app.rs"), "original\n").unwrap();
        fs::write(root.path().join("extra.rs"), "").unwrap();
        assert!(!guard.is_unchanged());
        fs::remove_file(root.path().join("extra.rs")).unwrap();
        assert!(guard.is_unchanged());
        fs::write(root.path().join("app.rs"), "qa\n").unwrap();
        drop(guard);
        assert_eq!(
            fs::read_to_string(root.path().join("app.rs")).unwrap(),
            "original\n"
        );
        assert!(QaWorktreeGuard::new(&root.path().join("app.rs")).is_err());
    }

    #[tokio::test]
    async fn playwright_qa_runner_executes_playwright_and_rejects_skipped_or_missing() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("kern.db")).await.unwrap();
        let data_dir = root.path().join("data");
        let worktree = root.path().join("wt");
        let workspace = store
            .create_workspace(store::NewWorkspace {
                name: "QA".to_owned(),
                root_path: None,
                repositories: Vec::new(),
            })
            .await
            .unwrap();
        let tests_dir = private_tests_dir(&data_dir, "feat-1", "repo-1");
        fs::create_dir_all(&worktree).unwrap();
        fs::create_dir_all(&tests_dir).unwrap();
        fs::write(
            tests_dir.join("home.spec.ts"),
            "test('@AC-1', () => {})\ntest('@AC-2', () => {})\n",
        )
        .unwrap();

        let runner = PlaywrightQaRunner::new(store.clone(), Redactor::new());
        let base_req = QaRunRequest {
            feature_id: "feat-1".to_owned(),
            workspace_id: workspace.workspace.id,
            step_id: "qa".to_owned(),
            cycle: 1,
            repo_id: "repo-1".to_owned(),
            worktree: worktree.clone(),
            tests_dir: tests_dir.clone(),
            data_dir: data_dir.clone(),
            env_files: Vec::new(),
            repo_checkout_path: worktree.clone(),
            session: Default::default(),
        };

        // No here-documents in this script: Bash on macOS puts them in the host temp
        // directory, where the QA profile does not allow writing.
        let fake_bin = data_dir.join("browsers/node_modules/.bin/playwright");
        fs::create_dir_all(fake_bin.parent().unwrap()).unwrap();
        let script = r#"#!/bin/sh
printf '%s\n' '{
  "suites": [
    {
      "title": "home.spec.ts",
      "specs": [
        {
          "title": "loads page @AC-1",
          "tags": ["AC-1"],
          "tests": [{"results": [{"status": "passed", "duration": 12}]}]
        },
        {
          "title": "skipped check @AC-2",
          "tags": ["AC-2"],
          "tests": [{"results": [{"status": "skipped", "duration": 0}]}]
        }
      ]
    }
  ]
}'
"#;
        fs::write(&fake_bin, script).unwrap();
        let mut perms = fs::metadata(&fake_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_bin, perms).unwrap();

        let outcome = runner.run(base_req).await;
        match outcome {
            QaRunOutcome::Completed { criteria, findings } => {
                assert!(findings.is_empty(), "{findings:?}");
                assert!(criteria.contains(&QaCriterion {
                    id: "AC-1".to_owned(),
                    passed: true,
                }));
                assert!(criteria.contains(&QaCriterion {
                    id: "AC-2".to_owned(),
                    passed: false,
                }));
            }
            other => panic!("expected Completed, got {other:?}"),
        }
    }
}
