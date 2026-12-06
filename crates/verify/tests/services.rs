#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Service ownership, shutdown and the functional suite.

#[path = "common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use verify::{OutcomeStatus, run_checks, run_functional_tests};

use common::{
    alive, assert_dead, assert_port_free, context, free_port, functional, host_with_unlisted,
    http_status, lock_ports, occupy_ok, python3, read_pid, redactor_with, repo, server_command,
    service, user, write_server,
};

#[tokio::test]
async fn duplicate_ports_are_rejected_before_any_service_starts() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let port = free_port();
    let left = root.path().join("left.started");
    let right = root.path().join("right.started");
    let mut spec = functional("app", &work);
    spec.e2e = Some("printf 'ran\\n'".to_owned());
    spec.services = vec![
        service("web", &work, &format!("touch '{}'", left.display()), port),
        service("api", &work, &format!("touch '{}'", right.display()), port),
    ];
    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains("api"), "{diagnosis}");
    assert!(diagnosis.contains("web"), "{diagnosis}");
    assert!(diagnosis.contains(&port.to_string()), "{diagnosis}");
    assert!(!left.exists());
    assert!(!right.exists());
}

#[tokio::test]
async fn occupied_port_is_not_accepted_as_our_health() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let port = free_port();
    occupy_ok(port).await;
    assert_eq!(http_status(port), Some(200));
    let started = root.path().join("started");
    let mut spec = functional("app", &work);
    spec.e2e = Some("printf 'ran\\n'".to_owned());
    spec.base_service = Some("web".to_owned());
    spec.services = vec![service(
        "web",
        &work,
        &format!("touch '{}'", started.display()),
        port,
    )];
    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains(&port.to_string()), "{diagnosis}");
    assert!(diagnosis.contains("web"), "{diagnosis}");
    assert!(diagnosis.contains("ocupado"), "{diagnosis}");
    assert!(!started.exists());
    assert_eq!(http_status(port), Some(200));
}

#[tokio::test]
async fn partial_start_stops_the_service_that_already_came_up() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let script = write_server(&work);
    let port = free_port();
    let log = root.path().join("requests.log");
    let web_pid = root.path().join("web.pid");
    let api_pid = root.path().join("api.pid");
    let mut spec = functional("app", &work);
    spec.e2e = Some("printf 'ran\\n'".to_owned());
    spec.services = vec![
        service(
            "web",
            &work,
            &server_command(&python3(), &script, port, "0", 200, &log, &web_pid),
            port,
        ),
        service(
            "api",
            &work,
            &format!("echo $$ > '{}'; exit 9", api_pid.display()),
            free_port(),
        ),
    ];
    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains("api"), "{diagnosis}");
    assert!(diagnosis.contains("código 9"), "{diagnosis}");
    assert_dead(read_pid(&web_pid)).await;
    assert_dead(read_pid(&api_pid)).await;
    assert_port_free(port).await;
}

#[tokio::test]
async fn health_timeout_and_premature_exit_free_our_ports() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let script = write_server(&work);
    let slow_port = free_port();
    let slow_log = root.path().join("slow.log");
    let slow_pid = root.path().join("slow.pid");
    let mut slow = functional("app", &work);
    slow.e2e = Some("printf 'ran\\n'".to_owned());
    slow.services = vec![service(
        "web",
        &work,
        &server_command(
            &python3(),
            &script,
            slow_port,
            "0",
            503,
            &slow_log,
            &slow_pid,
        ),
        slow_port,
    )];
    let mut ctx = context(root.path(), redactor_with(&[]));
    ctx.health_timeout = Duration::from_millis(700);
    let report = run_functional_tests(&slow, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains("plazo"), "{diagnosis}");
    assert!(diagnosis.contains("web"), "{diagnosis}");
    assert_dead(read_pid(&slow_pid)).await;
    assert_port_free(slow_port).await;

    let early_pid = root.path().join("early.pid");
    let mut early = functional("app", &work);
    early.e2e = Some("printf 'ran\\n'".to_owned());
    early.services = vec![service(
        "api",
        &work,
        &format!("echo $$ > '{}'; exit 4", early_pid.display()),
        free_port(),
    )];
    let report = run_functional_tests(&early, &ctx).await.unwrap();
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains("código 4"), "{diagnosis}");
    assert!(diagnosis.contains("api"), "{diagnosis}");
    assert_dead(read_pid(&early_pid)).await;
}

#[tokio::test]
async fn cancel_during_health_stops_our_group_and_leaves_the_foreign_listener() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let script = write_server(&work);
    let port = free_port();
    let foreign = free_port();
    occupy_ok(foreign).await;
    let log = root.path().join("requests.log");
    let pidfile = root.path().join("web.pid");
    let marker = root.path().join("e2e.ran");
    let mut spec = functional("app", &work);
    spec.e2e = Some(format!("touch '{}'", marker.display()));
    spec.services = vec![service(
        "web",
        &work,
        &server_command(&python3(), &script, port, "30", 200, &log, &pidfile),
        port,
    )];
    let mut ctx = context(root.path(), redactor_with(&[]));
    ctx.health_timeout = Duration::from_secs(5);
    let cancel = ctx.cancel.clone();
    let watch = pidfile.clone();
    tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !watch.exists() {
            if Instant::now() > deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    let diagnosis = report.diagnosis.unwrap();
    assert!(diagnosis.contains("cancelada"), "{diagnosis}");
    assert!(!marker.exists(), "e2e ran after a cancelled health check");
    assert_dead(read_pid(&pidfile)).await;
    assert_port_free(port).await;
    assert_eq!(http_status(foreign), Some(200));
}

#[tokio::test]
async fn missing_e2e_does_not_start_services() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let started = root.path().join("started");
    let mut spec = functional("app", &work);
    spec.services = vec![service(
        "web",
        &work,
        &format!("touch '{}'", started.display()),
        free_port(),
    )];
    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::NotRun);
    assert!(report.log.is_none());
    assert!(report.diagnosis.is_none());
    assert!(!started.exists());

    spec.e2e = Some("  \n".to_owned());
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::NotRun);
    assert!(!started.exists());
}

#[tokio::test]
async fn e2e_failure_stops_the_service_and_keeps_the_log() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let script = write_server(&work);
    let port = free_port();
    let log = root.path().join("requests.log");
    let pidfile = root.path().join("web.pid");
    let mut spec = functional("app", &work);
    spec.e2e = Some("printf 'e2e-failed\\n'; exit 7".to_owned());
    spec.base_service = Some("web".to_owned());
    spec.services = vec![service(
        "web",
        &work,
        &server_command(&python3(), &script, port, "0", 200, &log, &pidfile),
        port,
    )];
    let ctx = context(root.path(), redactor_with(&[]));
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(report.status, OutcomeStatus::Failed);
    assert_eq!(report.exit_code, Some(7));
    let text = std::fs::read_to_string(ctx.evidence_dir.join(report.log.unwrap())).unwrap();
    assert!(text.contains("e2e-failed"), "{text}");
    assert_dead(read_pid(&pidfile)).await;
    assert_port_free(port).await;
    assert!(!alive(read_pid(&pidfile)));
}

#[tokio::test]
async fn check_service_and_e2e_receive_only_their_own_environment() {
    let _guard = lock_ports().await;
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let script = write_server(&work);
    let secret = "kern-verify-secret-split-9912";
    let (left, right) = secret.split_at(8);
    let password = "pw-kern-verify-user-4410";
    let redactor = redactor_with(&[secret, password]);

    let mut check = repo("app", &work);
    check
        .env
        .insert("CHECK_TOKEN".to_owned(), "check-value".to_owned());
    check.lint = Some(format!(
        "printf '%s' '{left}'; sleep 0.2; printf '%s\\n' '{right}'; printf 'token=%s\\n' \"$CHECK_TOKEN\"; if [ -n \"$UNLISTED_HOST_SECRET\" ]; then echo LEAKED_HOST; fi; if [ -n \"$SERVICE_TOKEN\" ]; then echo LEAKED_SERVICE; fi"
    ));
    let mut ctx = context(root.path(), redactor);
    ctx.host_env = Some(host_with_unlisted(secret));
    let checks = run_checks(std::slice::from_ref(&check), &ctx)
        .await
        .unwrap();
    let lint_log = std::fs::read_to_string(
        ctx.evidence_dir
            .join(checks.repos[0].checks[0].log.as_ref().unwrap()),
    )
    .unwrap();
    assert!(!lint_log.contains(secret), "{lint_log}");
    assert!(lint_log.contains("[REDACTED]"), "{lint_log}");
    assert!(lint_log.contains("token=check-value"), "{lint_log}");
    assert!(!lint_log.contains("LEAKED_HOST"), "{lint_log}");
    assert!(!lint_log.contains("LEAKED_SERVICE"), "{lint_log}");

    let web_port = free_port();
    let api_port = free_port();
    let web_log = root.path().join("web.requests");
    let api_log = root.path().join("api.requests");
    let web_pid = root.path().join("web.pid");
    let api_pid = root.path().join("api.pid");
    let mut web = service(
        "web",
        &work,
        &format!(
            "printf '%s' '{left}'; sleep 0.2; printf '%s\\n' '{right}'; printf 'service=%s\\n' \"$SERVICE_TOKEN\"; if [ -n \"$CHECK_TOKEN\" ]; then echo LEAKED_CHECK; fi; if [ -n \"$SUITE_TOKEN\" ]; then echo LEAKED_SUITE; fi; if [ -n \"$UNLISTED_HOST_SECRET\" ]; then echo LEAKED_HOST; fi; {}",
            server_command(
                &python3(),
                &script,
                web_port,
                "0.4",
                200,
                &web_log,
                &web_pid
            )
        ),
        web_port,
    );
    web.env
        .insert("SERVICE_TOKEN".to_owned(), "service-value".to_owned());
    let api = service(
        "api",
        &work,
        &server_command(&python3(), &script, api_port, "0", 200, &api_log, &api_pid),
        api_port,
    );
    let mut spec = functional("app", &work);
    spec.env
        .insert("SUITE_TOKEN".to_owned(), "suite-value".to_owned());
    spec.e2e = Some(format!(
        "printf 'BASE=%s\\n' \"$BASE_URL\"; printf 'API=%s\\n' \"$API_URL\"; printf 'USER=%s\\n' \"$TEST_USER\"; printf 'SUITE=%s\\n' \"$SUITE_TOKEN\"; printf '%s' '{left}'; sleep 0.2; printf '%s\\n' '{right}'; if [ -n \"$SERVICE_TOKEN\" ]; then echo LEAKED_SERVICE; fi; if [ -n \"$CHECK_TOKEN\" ]; then echo LEAKED_CHECK; fi; if [ -n \"$UNLISTED_HOST_SECRET\" ]; then echo LEAKED_HOST; fi"
    ));
    spec.base_service = Some("web".to_owned());
    spec.api_service = Some("api".to_owned());
    spec.test_users = vec![user("TEST_USER", password)];
    spec.services = vec![web, api];
    ctx.health_timeout = Duration::from_secs(5);
    let report = run_functional_tests(&spec, &ctx).await.unwrap();
    assert_eq!(
        report.status,
        OutcomeStatus::Passed,
        "{:?}",
        report.diagnosis
    );
    let e2e_log = std::fs::read_to_string(ctx.evidence_dir.join(report.log.unwrap())).unwrap();
    assert!(
        e2e_log.contains(&format!("BASE=http://127.0.0.1:{web_port}")),
        "{e2e_log}"
    );
    assert!(
        e2e_log.contains(&format!("API=http://127.0.0.1:{api_port}")),
        "{e2e_log}"
    );
    assert!(e2e_log.contains("SUITE=suite-value"), "{e2e_log}");
    assert!(e2e_log.contains("[REDACTED]"), "{e2e_log}");
    assert!(!e2e_log.contains(password), "{e2e_log}");
    assert!(!e2e_log.contains(secret), "{e2e_log}");
    assert!(!e2e_log.contains("LEAKED_SERVICE"), "{e2e_log}");
    assert!(!e2e_log.contains("LEAKED_CHECK"), "{e2e_log}");
    assert!(!e2e_log.contains("LEAKED_HOST"), "{e2e_log}");
    assert!(!e2e_log.contains("service-value"), "{e2e_log}");
    assert!(!e2e_log.contains("check-value"), "{e2e_log}");

    let service_log =
        std::fs::read_to_string(ctx.evidence_dir.join("services").join("0-web.log")).unwrap();
    assert!(
        service_log.contains("service=service-value"),
        "{service_log}"
    );
    assert!(service_log.contains("[REDACTED]"), "{service_log}");
    assert!(!service_log.contains(secret), "{service_log}");
    assert!(!service_log.contains("LEAKED_CHECK"), "{service_log}");
    assert!(!service_log.contains("LEAKED_SUITE"), "{service_log}");
    assert!(!service_log.contains("LEAKED_HOST"), "{service_log}");
    assert!(!service_log.contains(password), "{service_log}");
    assert!(!service_log.contains("suite-value"), "{service_log}");

    let requests = std::fs::read_to_string(&web_log).unwrap();
    let first_503 = requests.lines().position(|line| line == "/health 503");
    let first_200 = requests.lines().position(|line| line == "/health 200");
    assert!(
        first_503.is_some() && first_200.is_some() && first_503 < first_200,
        "{requests}"
    );

    assert_dead(read_pid(&web_pid)).await;
    assert_dead(read_pid(&api_pid)).await;
    assert_port_free(web_port).await;
    assert_port_free(api_port).await;
}
