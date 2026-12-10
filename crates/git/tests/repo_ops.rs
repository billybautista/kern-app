#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use git::{GitCli, GitConfig, list_branches, switch_branch};

fn git_ok(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo(dir: &Path) {
    git_ok(dir, &["init", "-b", "main"]);
    git_ok(dir, &["config", "user.name", "Dev"]);
    git_ok(dir, &["config", "user.email", "dev@example.com"]);
    std::fs::write(dir.join("a.txt"), "1\n").unwrap();
    git_ok(dir, &["add", "."]);
    git_ok(dir, &["commit", "-m", "init"]);
}

#[tokio::test]
async fn lists_creates_and_switches_branches() {
    let dir = tempfile::tempdir().unwrap();
    repo(dir.path());
    let cli = GitCli::new(GitConfig::new(dir.path().join("wt")));

    let before = list_branches(&cli, dir.path()).await.unwrap();
    assert_eq!(before.current.as_deref(), Some("main"));
    assert!(!before.dirty);

    switch_branch(&cli, dir.path(), "feat/x", true)
        .await
        .unwrap();
    let after = list_branches(&cli, dir.path()).await.unwrap();
    assert_eq!(after.current.as_deref(), Some("feat/x"));
    assert_eq!(after.branches, vec!["feat/x".to_owned(), "main".to_owned()]);

    switch_branch(&cli, dir.path(), "main", false)
        .await
        .unwrap();
    assert_eq!(
        list_branches(&cli, dir.path())
            .await
            .unwrap()
            .current
            .as_deref(),
        Some("main")
    );
}

#[tokio::test]
async fn never_switches_over_uncommitted_work_or_a_bad_name() {
    let dir = tempfile::tempdir().unwrap();
    repo(dir.path());
    let cli = GitCli::new(GitConfig::new(dir.path().join("wt")));

    for bad in ["", "-f", "a b", "x..y"] {
        assert!(
            switch_branch(&cli, dir.path(), bad, true).await.is_err(),
            "{bad}"
        );
    }
    std::fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
    let err = switch_branch(&cli, dir.path(), "feat/y", true).await;
    assert!(err.is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "changed\n"
    );
    assert!(list_branches(&cli, dir.path()).await.unwrap().dirty);
}
