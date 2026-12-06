#![allow(clippy::unwrap_used, clippy::expect_used)]

//! AC-1 and the check half of AC-3 / AC-5.

#[path = "common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use verify::{CheckKind, OutcomeStatus, run_checks};

use common::{alive, assert_dead, context, read_pid, redactor_with, repo};

#[tokio::test]
async fn checks_cover_pass_fail_blocked_and_not_run_without_stopping_early() {
    let root = tempfile::tempdir().unwrap();
    let left = root.path().join("left");
    let right = root.path().join("right");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();

    let mut first = repo("left", &left);
    first.lint = Some("printf 'lint-ok\\n'".to_owned());
    first.typecheck = Some("printf 'type-failed\\n'; exit 4".to_owned());
    first.test = Some("kern-missing-tool-9912".to_owned());
    first.build = Some("printf 'ab' && printf 'cd\\n'".to_owned());

    let mut second = repo("right", &right);
    second.lint = Some("printf 'still-ran\\n'".to_owned());
    second.typecheck = Some("   ".to_owned());

    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_checks(&[first, second], &ctx).await.unwrap();
    assert!(report.diagnosis.is_none());
    assert_eq!(report.repos.len(), 2);

    let left_report = &report.repos[0];
    assert_eq!(left_report.checks.len(), 4);
    let lint = &left_report.checks[0];
    assert_eq!(lint.kind, CheckKind::Lint);
    assert_eq!(lint.status, OutcomeStatus::Passed);
    assert_eq!(lint.exit_code, Some(0));
    let lint_log =
        std::fs::read_to_string(ctx.evidence_dir.join(lint.log.as_ref().unwrap())).unwrap();
    assert!(lint_log.contains("lint-ok"), "{lint_log}");

    let typecheck = &left_report.checks[1];
    assert_eq!(typecheck.status, OutcomeStatus::Failed);
    assert_eq!(typecheck.exit_code, Some(4));
    assert!(typecheck.diagnosis.is_none());
    let type_log =
        std::fs::read_to_string(ctx.evidence_dir.join(typecheck.log.as_ref().unwrap())).unwrap();
    assert!(type_log.contains("type-failed"), "{type_log}");

    let test = &left_report.checks[2];
    assert_eq!(test.kind, CheckKind::Test);
    assert_eq!(test.status, OutcomeStatus::Blocked);
    let diagnosis = test.diagnosis.as_deref().unwrap();
    assert!(
        diagnosis.contains("command not found"),
        "blocked diagnosis should be the tool line, got {diagnosis}"
    );
    let test_log =
        std::fs::read_to_string(ctx.evidence_dir.join(test.log.as_ref().unwrap())).unwrap();
    assert!(test_log.contains(diagnosis), "{test_log}");

    let build = &left_report.checks[3];
    assert_eq!(build.status, OutcomeStatus::Passed);
    let build_log =
        std::fs::read_to_string(ctx.evidence_dir.join(build.log.as_ref().unwrap())).unwrap();
    assert!(build_log.contains("abcd"), "{build_log}");

    let right_report = &report.repos[1];
    assert_eq!(right_report.checks[0].status, OutcomeStatus::Passed);
    assert_eq!(right_report.checks[1].status, OutcomeStatus::NotRun);
    assert!(right_report.checks[1].log.is_none());
    assert!(right_report.checks[1].diagnosis.is_none());
    assert_eq!(right_report.checks[2].status, OutcomeStatus::NotRun);
    assert_eq!(right_report.checks[3].status, OutcomeStatus::NotRun);
}

#[tokio::test]
async fn cancel_stops_remaining_checks_and_kills_the_leader() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let pidfile = root.path().join("leader.pid");
    let mut spec = repo("app", &work);
    spec.lint = Some(format!("echo $$ > '{}'; sleep 30", pidfile.display()));
    spec.typecheck = Some("printf 'should-not-run\\n'".to_owned());

    let ctx = context(root.path(), redactor_with(&[]));
    let cancel = ctx.cancel.clone();
    let pid_watch = pidfile.clone();
    tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !pid_watch.exists() {
            if Instant::now() > deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.cancel();
    });

    let report = run_checks(std::slice::from_ref(&spec), &ctx).await.unwrap();
    let checks = &report.repos[0].checks;
    assert_eq!(checks[0].status, OutcomeStatus::Failed);
    assert_eq!(checks[0].diagnosis.as_deref(), Some("operación cancelada"));
    assert!(checks[0].log.is_some());
    assert_eq!(checks[1].status, OutcomeStatus::NotRun);
    assert_eq!(checks[1].diagnosis.as_deref(), Some("operación cancelada"));
    assert!(report.diagnosis.as_deref().unwrap().contains("cancelada"));
    assert_dead(read_pid(&pidfile)).await;
}

#[tokio::test]
async fn timeout_kills_a_descendant_that_ignores_sigint() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let grand = root.path().join("grand.pid");
    let mut spec = repo("app", &work);
    spec.lint = Some(format!(
        "(trap '' INT TERM; sleep 60) & echo $! > '{}'; wait",
        grand.display()
    ));
    let mut ctx = context(root.path(), redactor_with(&[]));
    ctx.command_timeout = Duration::from_millis(400);

    let started = Instant::now();
    let report = run_checks(std::slice::from_ref(&spec), &ctx).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "timeout did not return"
    );
    let lint = &report.repos[0].checks[0];
    assert_eq!(lint.status, OutcomeStatus::Failed);
    assert_eq!(
        lint.diagnosis.as_deref(),
        Some("el comando superó el plazo")
    );
    let grandchild = read_pid(&grand);
    assert_dead(grandchild).await;
    assert!(!alive(grandchild));
}
