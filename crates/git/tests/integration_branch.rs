#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use git::{
    GitCli, GitConfig, MergeOutcome, ensure_integration_worktree, merge_task, task_changed_files,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn task_branch(repo: &Path, branch: &str, file: &str, text: &str) {
    git(repo, &["switch", "-c", branch, "main"]);
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", branch]);
    git(repo, &["switch", "main"]);
}

#[tokio::test]
async fn tasks_join_one_at_a_time_and_a_conflict_leaves_the_branch_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Kern Test"]);
    git(&repo, &["config", "user.email", "test@kern.local"]);
    std::fs::write(repo.join("shared.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    task_branch(&repo, "one", "shared.txt", "one\n");
    task_branch(&repo, "two", "two.txt", "two\n");
    task_branch(&repo, "clash", "shared.txt", "clash\n");
    let user_head = git(&repo, &["rev-parse", "HEAD"]);

    let cli = GitCli::new(GitConfig::new(dir.path().join("worktrees")));
    let worktree = dir.path().join("integration");
    for _ in 0..2 {
        ensure_integration_worktree(&cli, &repo, &worktree, "kern/session", "main")
            .await
            .unwrap();
    }
    for task in ["one", "two"] {
        let merged = merge_task(&cli, &worktree, task).await.unwrap();
        assert!(matches!(merged, MergeOutcome::Merged { .. }), "{merged:?}");
    }
    let before = git(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(
        task_changed_files(&cli, &worktree, "clash").await.unwrap(),
        ["shared.txt"]
    );
    assert_eq!(
        merge_task(&cli, &worktree, "clash").await.unwrap(),
        MergeOutcome::Conflict {
            files: vec!["shared.txt".to_owned()]
        }
    );
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
    assert!(worktree.join("two.txt").exists());
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), user_head);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
}
