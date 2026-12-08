#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use agents::{LedgerEntry, ProcessIdentity, ProcessLedger, ReapOutcome};

fn sleeper() -> Child {
    Command::new("sleep")
        .arg("300")
        .process_group(0)
        .spawn()
        .unwrap()
}

fn dead_owner() -> Option<ProcessIdentity> {
    Some(ProcessIdentity {
        pid: u32::MAX - 1,
        pgid: u32::MAX - 1,
        started_at: "gone".to_owned(),
    })
}

#[test]
fn identity_of_a_live_process_is_readable_and_stable() {
    let mut child = sleeper();
    let first = ProcessIdentity::read(child.id()).unwrap();
    assert_eq!(first.pgid, child.id());
    assert_eq!(ProcessIdentity::read(child.id()), Some(first));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ProcessIdentity::read(child.id()).is_none());
}

#[test]
fn a_matching_orphan_is_stopped_and_its_entry_removed() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path()).unwrap();
    let mut child = sleeper();
    ledger.record_entry(&LedgerEntry {
        group: ProcessIdentity::read(child.id()).unwrap(),
        owner: dead_owner(),
        label: "sleep".to_owned(),
    });
    let report = ledger.reap_orphans();
    assert_eq!(report.stopped(), vec![child.id()]);
    assert!(child.wait().unwrap().code().is_none(), "ended by a signal");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn a_mismatched_identity_is_never_signalled() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path()).unwrap();
    let mut child = sleeper();
    let mut group = ProcessIdentity::read(child.id()).unwrap();
    group.started_at = "Mon Jan  1 00:00:00 2001".to_owned();
    ledger.record_entry(&LedgerEntry {
        group,
        owner: dead_owner(),
        label: "sleep".to_owned(),
    });
    let report = ledger.reap_orphans();
    assert_eq!(
        report.entries,
        vec![(child.id(), ReapOutcome::IdentityMismatch)]
    );
    assert!(child.try_wait().unwrap().is_none(), "still running");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_group_whose_launcher_is_alive_is_left_alone_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path()).unwrap();
    let mut child = sleeper();
    let mut owner = sleeper();
    ledger.record_entry(&LedgerEntry {
        group: ProcessIdentity::read(child.id()).unwrap(),
        owner: ProcessIdentity::read(owner.id()),
        label: "sleep".to_owned(),
    });
    let report = ledger.reap_orphans();
    assert_eq!(report.entries[0].1, ReapOutcome::OwnerAlive);
    assert!(child.try_wait().unwrap().is_none());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    for process in [&mut child, &mut owner] {
        process.kill().unwrap();
        process.wait().unwrap();
    }
}

#[test]
fn a_recorded_process_that_is_gone_is_dropped_without_signals() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path()).unwrap();
    let mut child = sleeper();
    let group = ProcessIdentity::read(child.id()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    ledger.record_entry(&LedgerEntry {
        group,
        owner: dead_owner(),
        label: "sleep".to_owned(),
    });
    let report = ledger.reap_orphans();
    assert_eq!(report.entries[0].1, ReapOutcome::Gone);
}

#[test]
fn record_and_forget_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path()).unwrap();
    let mut child = sleeper();
    ledger.record(child.id(), "sleep");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    ledger.forget(child.id());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    child.kill().unwrap();
    child.wait().unwrap();
}
