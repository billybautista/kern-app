//! Playwright Test against services this library started.
//!
//! Chromium is never installed or downloaded from here. A missing browser is
//! `BLOCKED`. The JSON report stays in memory.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::VerifyError;
use crate::classify::chromium_missing_line;
use crate::evidence::{prepare_private_dir, relative_inside, safe_component};
use crate::functional::{inject_users, origin};
use crate::playwright_report::parse_playwright_report;
use crate::process::{SpawnRequest, SupervisedProcess, WaitEnd, isolated_env};
use crate::services::{ServiceSession, SessionFailure, resolve_service, worktree_ready};
use crate::types::{
    BrowserReport, BrowserSpec, CaseResult, CriterionResult, OutcomeStatus, RunContext,
    valid_env_name,
};

const CONFIG_JS: &str = r#"module.exports = {
  testDir: process.env.KERN_PW_TEST_DIR,
  outputDir: process.env.KERN_PW_OUTPUT,
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: 30000,
  reporter: [["json"]],
  use: {
    baseURL: process.env.BASE_URL,
    browserName: "chromium",
    headless: true,
    screenshot: "on",
    trace: "off",
    video: "off",
  },
};
"#;

const PROBE_JS: &str = r#"
const fs = require("fs");
let pw;
try {
  pw = require(process.env.KERN_PLAYWRIGHT_PACKAGE);
} catch (err) {
  const message = err && err.message ? err.message : String(err);
  process.stderr.write(message + "\n");
  process.exit(2);
}
const exe = pw.chromium && pw.chromium.executablePath();
if (!exe || !fs.existsSync(exe)) {
  process.stderr.write("Executable doesn't exist at " + (exe || "chromium") + "\n");
  process.exit(1);
}
"#;

/// Runs the suite on services started only for it.
pub async fn run_browser_tests(
    spec: &BrowserSpec,
    ctx: &RunContext,
) -> Result<BrowserReport, VerifyError> {
    if let Some(report) = browser_preflight(spec, ctx).await? {
        return Ok(report);
    }
    let mut session = match ServiceSession::start(&spec.services, ctx).await {
        Ok(session) => session,
        Err(failure) => return Ok(not_ready(failure)),
    };
    let report = run_browser_suite(spec, &mut session, ctx).await;
    session.close().await;
    report
}

/// The result when the suite cannot run, before any service starts.
pub async fn browser_preflight(
    spec: &BrowserSpec,
    ctx: &RunContext,
) -> Result<Option<BrowserReport>, VerifyError> {
    ctx.prepare_evidence()?;
    if let Some(report) = validate_browser(spec, ctx) {
        return Ok(Some(report));
    }
    Ok(probe_browser(spec, ctx).await)
}

/// Runs the suite on services that are already up and leaves them up.
pub async fn run_browser_suite(
    spec: &BrowserSpec,
    session: &mut ServiceSession,
    ctx: &RunContext,
) -> Result<BrowserReport, VerifyError> {
    ctx.prepare_evidence()?;
    Ok(match session.recheck(ctx).await {
        Ok(()) => execute_suite(spec, session, ctx).await,
        Err(failure) => not_ready(failure),
    })
}

fn not_ready(failure: SessionFailure) -> BrowserReport {
    finish(
        failure.status,
        None,
        failure.log,
        Some(failure.diagnosis),
        Vec::new(),
        Vec::new(),
    )
}

fn validate_browser(spec: &BrowserSpec, ctx: &RunContext) -> Option<BrowserReport> {
    if spec.sandbox_profile.is_some() && !cfg!(target_os = "macos") {
        return Some(blocked(ctx, "El aislamiento de Playwright requiere macOS."));
    }
    if !spec.playwright_bin.is_file() {
        return Some(blocked(
            ctx,
            "Playwright no está instalado: no se encontró el ejecutable local",
        ));
    }
    if !worktree_ready(&spec.worktree) {
        return Some(failed(ctx, "el worktree de la suite de browser no existe"));
    }
    if !spec.tests_dir.is_dir() {
        return Some(failed(ctx, "el directorio de casos Playwright no existe"));
    }
    if resolve_service(&spec.services, &spec.base_service).is_none() {
        return Some(failed(
            ctx,
            &format!(
                "la suite nombra el servicio {} pero no está entre los servicios de la corrida",
                spec.base_service
            ),
        ));
    }
    if let Some(id) = &spec.api_service
        && resolve_service(&spec.services, id).is_none()
    {
        return Some(failed(
            ctx,
            &format!(
                "la suite nombra el servicio {id} pero no está entre los servicios de la corrida"
            ),
        ));
    }
    for user in &spec.test_users {
        if !valid_env_name(&user.name) {
            return Some(failed(
                ctx,
                "el usuario de prueba tiene un nombre de variable inválido",
            ));
        }
    }
    None
}

async fn probe_browser(spec: &BrowserSpec, ctx: &RunContext) -> Option<BrowserReport> {
    let package = package_dir(spec)?;
    match chromium_probe(&package, &spec.env, spec.sandbox_profile.as_deref(), ctx).await {
        ChromiumProbe::Ready | ChromiumProbe::Unknown => None,
        ChromiumProbe::Cancelled => Some(failed(ctx, "operación cancelada")),
        ChromiumProbe::Missing(line) => {
            Some(blocked(ctx, &format!("Chromium no está instalado: {line}")))
        }
    }
}

enum ChromiumProbe {
    Ready,
    Missing(String),
    Unknown,
    Cancelled,
}

/// Uses the suite's own environment so a browser installed under a configured
/// `PLAYWRIGHT_BROWSERS_PATH` is found exactly as the suite will find it.
async fn chromium_probe(
    package: &Path,
    suite_env: &BTreeMap<String, String>,
    sandbox_profile: Option<&str>,
    ctx: &RunContext,
) -> ChromiumProbe {
    if ctx.cancel.is_cancelled() {
        return ChromiumProbe::Cancelled;
    }
    let mut env = isolated_env(&ctx.host(), suite_env);
    env.insert(
        "KERN_PLAYWRIGHT_PACKAGE".to_owned(),
        package.display().to_string(),
    );
    env.insert(
        "PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD".to_owned(),
        "1".to_owned(),
    );
    let mut command = if let Some(profile) = sandbox_profile {
        let mut wrapped = Command::new("/usr/bin/sandbox-exec");
        wrapped.args(["-p", profile, "node"]);
        wrapped
    } else {
        Command::new("node")
    };
    command
        .args(["-e", PROBE_JS])
        .env_clear()
        .envs(&env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // `kill_on_drop` stops the probe's own child when cancellation drops the future.
    let output = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(20), command.output()) => match result {
            Ok(Ok(output)) => output,
            Ok(Err(_)) | Err(_) => return ChromiumProbe::Unknown,
        },
        () = ctx.cancel.cancelled() => return ChromiumProbe::Cancelled,
    };
    if output.status.success() {
        return ChromiumProbe::Ready;
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stderr}\n{stdout}");
    match chromium_missing_line(&combined) {
        Some(line) => ChromiumProbe::Missing(ctx.redact(line)),
        None => ChromiumProbe::Unknown,
    }
}

async fn execute_suite(
    spec: &BrowserSpec,
    session: &ServiceSession,
    ctx: &RunContext,
) -> BrowserReport {
    let env = match suite_env(spec, session, ctx) {
        Ok(env) => env,
        Err(diagnosis) => return failed_owned(diagnosis),
    };
    let config_path = ctx
        .evidence_dir
        .join("browser")
        .join("playwright.config.cjs");
    let output_dir = ctx.evidence_dir.join("browser").join("output");
    let log_path = ctx
        .evidence_dir
        .join("browser")
        .join(format!("{}.log", safe_component(&spec.repo_id)));
    if let Err(err) = write_private(&config_path, CONFIG_JS.as_bytes()) {
        return failed_owned(ctx.redact(&err.to_string()));
    }
    if let Err(err) = prepare_private_dir(&output_dir) {
        return failed_owned(ctx.redact(&err.to_string()));
    }

    let (program, mut args) = runner_invocation(&spec.playwright_bin);
    args.push("test".to_owned());
    args.push("--config".to_owned());
    args.push(config_path.display().to_string());
    args.push("--browser".to_owned());
    args.push("chromium".to_owned());
    if !spec.only_criteria.is_empty() {
        args.push("--grep".to_owned());
        args.push(format!("@({})\\b", spec.only_criteria.join("|")));
    }

    let program = if let Some(profile) = &spec.sandbox_profile {
        args.splice(..0, ["-p".to_owned(), profile.clone(), program]);
        "/usr/bin/sandbox-exec".to_owned()
    } else {
        program
    };
    let host = ctx.host();
    let spawned = SupervisedProcess::spawn(SpawnRequest {
        program: &program,
        args: &args,
        cwd: &spec.worktree,
        env: &env,
        host_env: &host,
        redactor: &ctx.redactor,
        log_path: &log_path,
        capture_stdout: true,
        tracker: ctx.processes.as_ref(),
        sandbox_profile: None,
    })
    .await;

    let mut process = match spawned {
        Ok(process) => process,
        Err(err) => {
            let line = ctx.redact(&err.to_string());
            let _ = write_private(&log_path, line.as_bytes());
            let status = if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) {
                OutcomeStatus::Blocked
            } else {
                OutcomeStatus::Failed
            };
            return finish(
                status,
                None,
                relative_inside(&ctx.evidence_dir, &log_path),
                Some(line),
                Vec::new(),
                Vec::new(),
            );
        }
    };

    let end = process
        .wait(ctx.command_timeout, &ctx.cancel, ctx.cancel_grace)
        .await;
    let stdout = String::from_utf8_lossy(&process.take_stdout()).into_owned();
    let log_text = fs::read_to_string(&log_path).unwrap_or_default();
    let log = relative_inside(&ctx.evidence_dir, &log_path);
    let parsed = parse_playwright_report(&stdout, &ctx.evidence_dir, &ctx.redactor);
    let _ = fs::remove_dir_all(&output_dir);

    let chromium =
        chromium_missing_line(&format!("{log_text}\n{stdout}")).map(|line| ctx.redact(line));
    if let Some(line) = chromium {
        let (criteria, untagged) = if parsed.error.is_none() {
            (parsed.criteria, parsed.untagged)
        } else {
            (Vec::new(), Vec::new())
        };
        return finish(
            OutcomeStatus::Blocked,
            exit_code(&end),
            log,
            Some(ctx.redact(&format!("Chromium no está instalado: {line}"))),
            criteria,
            untagged,
        );
    }

    let note = parsed.note.clone();
    let (criteria, untagged, parse_error) = (parsed.criteria, parsed.untagged, parsed.error);
    match end {
        WaitEnd::Exited { code: Some(0) } if parse_error.is_none() => finish(
            OutcomeStatus::Passed,
            Some(0),
            log,
            None,
            criteria,
            untagged,
        ),
        WaitEnd::Exited { code } if parse_error.is_none() => {
            finish(OutcomeStatus::Failed, code, log, note, criteria, untagged)
        }
        WaitEnd::Exited { code } => finish(
            OutcomeStatus::Failed,
            code,
            log,
            parse_error.map(|text| ctx.redact(&text)),
            Vec::new(),
            Vec::new(),
        ),
        WaitEnd::TimedOut { code } => finish(
            OutcomeStatus::Failed,
            code,
            log,
            Some(ctx.redact("la suite de browser superó el plazo")),
            criteria,
            untagged,
        ),
        WaitEnd::Cancelled { code } => finish(
            OutcomeStatus::Failed,
            code,
            log,
            Some(ctx.redact("operación cancelada")),
            criteria,
            untagged,
        ),
    }
}

fn suite_env(
    spec: &BrowserSpec,
    session: &ServiceSession,
    ctx: &RunContext,
) -> Result<BTreeMap<String, String>, String> {
    let mut env = spec.env.clone();
    inject_users(&mut env, &spec.test_users).map_err(|text| ctx.redact(&text))?;
    let base_port = session.port_of(&spec.base_service).ok_or_else(|| {
        ctx.redact(&format!(
            "no se pudo resolver BASE_URL para el servicio {}",
            spec.base_service
        ))
    })?;
    env.insert("BASE_URL".to_owned(), origin(base_port));
    if let Some(id) = &spec.api_service {
        let port = session.port_of(id).ok_or_else(|| {
            ctx.redact(&format!(
                "no se pudo resolver API_URL para el servicio {id}"
            ))
        })?;
        env.insert("API_URL".to_owned(), origin(port));
    }
    env.insert(
        "PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD".to_owned(),
        "1".to_owned(),
    );
    env.insert(
        "KERN_PW_TEST_DIR".to_owned(),
        spec.tests_dir.display().to_string(),
    );
    env.insert(
        "KERN_PW_OUTPUT".to_owned(),
        ctx.evidence_dir
            .join("browser")
            .join("output")
            .display()
            .to_string(),
    );
    if let Some(package) = package_dir(spec) {
        env.insert(
            "KERN_PLAYWRIGHT_PACKAGE".to_owned(),
            package.display().to_string(),
        );
        if let Some(modules) = node_modules_dir(&package) {
            env.insert("NODE_PATH".to_owned(), modules.display().to_string());
        }
    }
    Ok(env)
}

fn runner_invocation(bin: &Path) -> (String, Vec<String>) {
    if bin.extension().and_then(|ext| ext.to_str()) == Some("js") {
        ("node".to_owned(), vec![bin.display().to_string()])
    } else {
        (bin.display().to_string(), Vec::new())
    }
}

fn package_dir(spec: &BrowserSpec) -> Option<PathBuf> {
    if let Some(path) = &spec.playwright_package
        && path.is_dir()
    {
        return Some(path.clone());
    }
    let bin = &spec.playwright_bin;
    if bin.file_name().and_then(|name| name.to_str()) == Some("cli.js") {
        let package = bin.parent()?;
        if package.is_dir() {
            return Some(package.to_path_buf());
        }
    }
    let parent = bin.parent()?;
    if parent.file_name().and_then(|name| name.to_str()) == Some(".bin") {
        let package = parent.parent()?.join("@playwright").join("test");
        if package.is_dir() {
            return Some(package);
        }
    }
    None
}

fn node_modules_dir(package: &Path) -> Option<PathBuf> {
    let modules = package.parent()?.parent()?;
    if modules.file_name().and_then(|name| name.to_str()) == Some("node_modules") {
        Some(modules.to_path_buf())
    } else {
        None
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        prepare_private_dir(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

fn exit_code(end: &WaitEnd) -> Option<i32> {
    match end {
        WaitEnd::Exited { code } | WaitEnd::TimedOut { code } | WaitEnd::Cancelled { code } => {
            *code
        }
    }
}

fn blocked(ctx: &RunContext, diagnosis: &str) -> BrowserReport {
    finish(
        OutcomeStatus::Blocked,
        None,
        None,
        Some(ctx.redact(diagnosis)),
        Vec::new(),
        Vec::new(),
    )
}

fn failed(ctx: &RunContext, diagnosis: &str) -> BrowserReport {
    finish(
        OutcomeStatus::Failed,
        None,
        None,
        Some(ctx.redact(diagnosis)),
        Vec::new(),
        Vec::new(),
    )
}

fn failed_owned(diagnosis: String) -> BrowserReport {
    finish(
        OutcomeStatus::Failed,
        None,
        None,
        Some(diagnosis),
        Vec::new(),
        Vec::new(),
    )
}

fn finish(
    status: OutcomeStatus,
    exit_code: Option<i32>,
    log: Option<String>,
    diagnosis: Option<String>,
    criteria: Vec<CriterionResult>,
    untagged: Vec<CaseResult>,
) -> BrowserReport {
    BrowserReport {
        status,
        exit_code,
        log,
        diagnosis,
        criteria,
        untagged,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::RedactorBuilder;

    use super::*;

    fn node_available() -> bool {
        std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// A stand-in for `@playwright/test` whose Chromium lives under
    /// `PLAYWRIGHT_BROWSERS_PATH`, like a real install in a custom location.
    fn fake_package(root: &Path) -> PathBuf {
        let package = root.join("fake-playwright");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("index.js"),
            "const path = require('path');\n\
             const base = process.env.PLAYWRIGHT_BROWSERS_PATH || '/kern-missing-browsers';\n\
             module.exports = { chromium: { executablePath: () => path.join(base, 'chromium') } };\n",
        )
        .unwrap();
        package
    }

    #[tokio::test]
    async fn probe_uses_the_suite_env_to_find_chromium() {
        if !node_available() {
            eprintln!("skipping: node is not installed");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let package = fake_package(root.path());
        let browsers = root.path().join("browsers");
        std::fs::create_dir_all(&browsers).unwrap();
        std::fs::write(browsers.join("chromium"), "").unwrap();
        let ctx = RunContext::new(root.path().join("evidence"), RedactorBuilder::new().build());

        let mut suite_env = BTreeMap::new();
        suite_env.insert(
            "PLAYWRIGHT_BROWSERS_PATH".to_owned(),
            browsers.display().to_string(),
        );
        assert!(matches!(
            chromium_probe(&package, &suite_env, None, &ctx).await,
            ChromiumProbe::Ready
        ));
        assert!(matches!(
            chromium_probe(&package, &BTreeMap::new(), None, &ctx).await,
            ChromiumProbe::Missing(_)
        ));
    }

    #[tokio::test]
    async fn probe_stops_when_the_run_is_cancelled() {
        let root = tempfile::tempdir().unwrap();
        let package = fake_package(root.path());
        let ctx = RunContext::new(root.path().join("evidence"), RedactorBuilder::new().build());
        ctx.cancel.cancel();
        assert!(matches!(
            chromium_probe(&package, &BTreeMap::new(), None, &ctx).await,
            ChromiumProbe::Cancelled
        ));
    }
}
