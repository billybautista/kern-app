#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Playwright mapping, missing Chromium, and the real local browser when it is installed.

#[path = "common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use verify::{BrowserSpec, CaseStatus, OutcomeStatus, run_browser_tests};

use common::{
    assert_dead, assert_port_free, context, executable, free_port, lock_ports, python3, read_pid,
    redactor_with, server_command, service, write_server,
};

#[tokio::test]
async fn missing_chromium_is_blocked_without_running_an_installer() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let cases = root.path().join("cases");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&cases).unwrap();
    let script = write_server(&work);
    let port = free_port();
    let log = root.path().join("requests.log");
    let pidfile = root.path().join("web.pid");
    let argv = root.path().join("argv.txt");
    let runner = root.path().join("playwright");
    std::fs::write(
        &runner,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho \"Executable doesn't exist at /missing/chromium\" >&2\necho \"npx playwright install\" >&2\nexit 1\n",
            argv.display()
        ),
    )
    .unwrap();
    executable(&runner);

    let mut spec = BrowserSpec {
        repo_id: "app".to_owned(),
        worktree: work.clone(),
        tests_dir: cases,
        only_criteria: Vec::new(),
        playwright_bin: runner,
        sandbox_profile: None,
        playwright_package: None,
        env: Default::default(),
        base_service: "web".to_owned(),
        api_service: None,
        test_users: Vec::new(),
        services: vec![service(
            "web",
            &work,
            &server_command(&python3(), &script, port, "0", 200, &log, &pidfile),
            port,
        )],
    };
    spec.only_criteria = vec!["AC-2".to_owned(), "AC-5".to_owned()];
    spec.env
        .insert("KERN_ARGV_FILE".to_owned(), argv.display().to_string());
    let mut ctx = context(root.path(), redactor_with(&[]));
    // The default 3 s health window is too tight for a cold python3 start
    // while the rest of `cargo test --workspace` loads the CI runner.
    ctx.health_timeout = Duration::from_secs(10);
    let report = run_browser_tests(&spec, &ctx).await.unwrap();
    assert_eq!(
        report.status,
        OutcomeStatus::Blocked,
        "{:?}",
        report.diagnosis
    );
    let diagnosis = report.diagnosis.unwrap();
    assert!(
        diagnosis.contains("Chromium"),
        "diagnosis should name Chromium, got {diagnosis}"
    );
    assert!(
        report.criteria.is_empty(),
        "invalid run must not invent criteria"
    );
    let recorded = std::fs::read_to_string(&argv).unwrap();
    assert!(
        recorded.contains("--grep\n@(AC-2|AC-5)\\b\n"),
        "only the chosen criteria run: {recorded}"
    );
    assert!(
        !recorded.split_whitespace().any(|token| token == "install"),
        "runner arguments included an installer: {recorded}"
    );
    assert!(recorded.lines().any(|line| line == "test"), "{recorded}");
    assert_dead(read_pid(&pidfile)).await;
    assert_port_free(port).await;
}

#[tokio::test]
async fn browser_suite_maps_criteria_when_local_chromium_is_installed() {
    let Some((cli, package)) = discover_playwright() else {
        eprintln!(
            "AC-2 omitido: no hay Playwright Test en ~/Library/Application Support/kern/browser"
        );
        return;
    };

    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let cases = work.join("cases");
    std::fs::create_dir_all(&cases).unwrap();
    std::fs::write(cases.join("ready.spec.js"), PLAYWRIGHT_SPEC).unwrap();
    let script = write_server(&work);
    let port = free_port();
    let log = root.path().join("requests.log");
    let pidfile = root.path().join("web.pid");
    let spec = BrowserSpec {
        repo_id: "app".to_owned(),
        worktree: work.clone(),
        tests_dir: cases,
        only_criteria: Vec::new(),
        playwright_bin: cli,
        sandbox_profile: None,
        playwright_package: Some(package),
        env: Default::default(),
        base_service: "web".to_owned(),
        api_service: None,
        test_users: Vec::new(),
        services: vec![service(
            "web",
            &work,
            &server_command(&python3(), &script, port, "0.5", 200, &log, &pidfile),
            port,
        )],
    };
    let mut ctx = context(root.path(), redactor_with(&[]));
    ctx.command_timeout = Duration::from_secs(90);
    ctx.health_timeout = Duration::from_secs(8);
    let report = run_browser_tests(&spec, &ctx).await.unwrap();

    if report.status == OutcomeStatus::Blocked {
        let diagnosis = report.diagnosis.clone().unwrap_or_default();
        if diagnosis.to_ascii_lowercase().contains("chromium") {
            eprintln!("AC-2 omitido: {diagnosis}");
            if pidfile.exists() {
                assert_dead(read_pid(&pidfile)).await;
                assert_port_free(port).await;
            }
            return;
        }
    }

    if report.status != OutcomeStatus::Passed {
        let diagnosis = report.diagnosis.clone().unwrap_or_default();
        let lower = diagnosis.to_ascii_lowercase();
        if lower.contains("bootstrap_check_in")
            || lower.contains("mach_port_rendezvous")
            || lower.contains("executable doesn't exist")
        {
            eprintln!("AC-2 omitido: Chromium no pudo arrancar en este entorno: {diagnosis}");
            assert!(
                report.criteria.iter().any(|item| item.id == "AC-1"),
                "el reporte real no mapeó AC-1: {:?}",
                report.criteria
            );
            assert!(
                report.criteria.iter().any(|item| item.id == "AC-10"),
                "el reporte real no mapeó AC-10: {:?}",
                report.criteria
            );
            let ac1 = report
                .criteria
                .iter()
                .find(|item| item.id == "AC-1")
                .unwrap();
            assert!(
                ac1.cases
                    .iter()
                    .any(|case| case.status == CaseStatus::Failed),
                "{:?}",
                ac1.cases
            );
            assert!(
                report
                    .untagged
                    .iter()
                    .any(|case| case.status == CaseStatus::Failed),
                "el caso sin etiqueta no quedó en el resultado general: {:?}",
                report.untagged
            );
            let requests = std::fs::read_to_string(&log).unwrap();
            let first_503 = requests.lines().position(|line| line == "/health 503");
            let first_200 = requests.lines().position(|line| line == "/health 200");
            assert!(
                first_503.is_some() && first_200.is_some() && first_503 < first_200,
                "{requests}"
            );
            assert_no_raw_report(&ctx.evidence_dir);
            if pidfile.exists() {
                assert_dead(read_pid(&pidfile)).await;
                assert_port_free(port).await;
            }
            return;
        }
    }

    let runner_log = report
        .log
        .as_ref()
        .map(|path| std::fs::read_to_string(ctx.evidence_dir.join(path)).unwrap_or_default())
        .unwrap_or_default();
    assert_eq!(
        report.status,
        OutcomeStatus::Passed,
        "diagnosis={:?}\n{runner_log}",
        report.diagnosis
    );
    let ac1 = report
        .criteria
        .iter()
        .find(|item| item.id == "AC-1")
        .unwrap_or_else(|| panic!("missing AC-1 in {:?}", report.criteria));
    assert!(ac1.cases.len() >= 2, "{:?}", ac1.cases);
    let ac10 = report
        .criteria
        .iter()
        .find(|item| item.id == "AC-10")
        .unwrap_or_else(|| panic!("missing AC-10 in {:?}", report.criteria));
    assert!(
        ac1.cases
            .iter()
            .any(|case| case.title.contains("@AC-1") && case.title.contains("@AC-10")),
        "el caso con @AC-1 y @AC-10 también pertenece a AC-1: {:?}",
        ac1.cases
    );
    assert!(
        ac10.cases
            .iter()
            .any(|case| case.title.contains("@AC-1") && case.title.contains("@AC-10")),
        "el caso con @AC-1 y @AC-10 también pertenece a AC-10: {:?}",
        ac10.cases
    );
    assert!(
        ac10.cases.iter().all(|case| case.title.contains("@AC-10")),
        "un caso que solo tiene @AC-1 no es AC-10: {:?}",
        ac10.cases
    );
    let ac2 = report
        .criteria
        .iter()
        .find(|item| item.id == "AC-2")
        .unwrap_or_else(|| panic!("missing AC-2 in {:?}", report.criteria));
    assert_eq!(ac2.cases[0].status, CaseStatus::Skipped);
    assert!(!report.untagged.is_empty(), "untagged case was dropped");

    let mut saw_image = false;
    for case in ac1.cases.iter().chain(ac10.cases.iter()) {
        for relative in &case.screenshots {
            assert!(relative.starts_with("browser/screenshots/"), "{relative}");
            let path = ctx.evidence_dir.join(relative);
            let bytes = std::fs::read(&path).unwrap_or_else(|_| panic!("missing {relative}"));
            assert!(bytes.len() > 8, "{relative} is empty");
            assert!(
                bytes.starts_with(&[0x89, b'P', b'N', b'G'])
                    || bytes.starts_with(&[0xff, 0xd8, 0xff]),
                "{relative} is not an image"
            );
            saw_image = true;
        }
    }
    assert!(saw_image, "no screenshots were published");
    assert_no_raw_report(&ctx.evidence_dir);

    let requests = std::fs::read_to_string(&log).unwrap();
    let first_503 = requests.lines().position(|line| line == "/health 503");
    let first_200 = requests.lines().position(|line| line == "/health 200");
    let first_page = requests.lines().position(|line| line.starts_with("/ "));
    assert!(
        first_503.is_some() && first_200.is_some() && first_503 < first_200,
        "{requests}"
    );
    assert!(first_200 < first_page, "{requests}");
    assert_dead(read_pid(&pidfile)).await;
    assert_port_free(port).await;
}

fn discover_playwright() -> Option<(PathBuf, PathBuf)> {
    let home = std::env::var_os("HOME")?;
    let cli = PathBuf::from(home)
        .join("Library/Application Support/kern/browser/node_modules/@playwright/test/cli.js");
    if !cli.is_file() {
        return None;
    }
    let package = cli.parent()?.to_path_buf();
    Some((cli, package))
}

fn assert_no_raw_report(dir: &Path) {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if child.is_dir() {
                pending.push(child);
                continue;
            }
            let text = std::fs::read_to_string(&child).unwrap_or_default();
            assert!(
                !text.contains("\"suites\""),
                "raw Playwright report persisted at {}",
                child.display()
            );
        }
    }
}

const PLAYWRIGHT_SPEC: &str = r#"
const { test, expect } = require(process.env.KERN_PLAYWRIGHT_PACKAGE);

test("home @AC-1", async ({ page }) => {
  const response = await page.goto("/");
  expect(response.status()).toBe(200);
  await expect(page.locator("h1")).toHaveText("ready");
});

test("both @AC-1 @AC-10", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("h1")).toHaveText("ready");
});

test("skipped @AC-2", async () => {
  test.skip(true, "omitted");
});

test("untagged visit", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("h1")).toHaveText("ready");
});
"#;
