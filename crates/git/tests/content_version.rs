#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The code version follows the files of the worktree, not its commits.

use std::path::Path;
use std::process::Command;

use git::{GitCli, GitConfig, content_version};

fn git_ok(cwd: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn any_edit_changes_the_version_and_a_commit_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Git Test"]);
    git_ok(&repo, &["config", "user.email", "git@kern.local"]);
    std::fs::write(repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(repo.join("app.txt"), "one\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "init"]);
    let worktree = dir.path().join("worktree");
    git_ok(
        &repo,
        &["worktree", "add", "-b", "feat", worktree.to_str().unwrap()],
    );

    let cli = GitCli::new(GitConfig::new(dir.path().join("worktrees")));
    let version = async || content_version(&cli, &worktree).await.unwrap();

    let first = version().await;
    assert_eq!(version().await, first);

    // Same size, right after the checkout wrote the index.
    std::fs::write(worktree.join("app.txt"), "two\n").unwrap();
    let edited = version().await;
    assert_ne!(edited, first);

    std::fs::write(worktree.join("new.txt"), "untracked\n").unwrap();
    let untracked = version().await;
    assert_ne!(untracked, edited);
    std::fs::write(worktree.join("new.txt"), "changed!!\n").unwrap();
    let final_code = version().await;
    assert_ne!(final_code, untracked);

    std::fs::create_dir_all(worktree.join("build")).unwrap();
    std::fs::write(worktree.join("build/out.txt"), "ignored\n").unwrap();
    assert_eq!(version().await, final_code);

    // Measuring neither stages nor stores anything.
    assert_eq!(
        git_ok(&worktree, &["diff", "--cached", "--name-only"]),
        "",
        "the index of the worktree stays as it was"
    );
    assert!(
        Command::new("git")
            .args(["cat-file", "-e", &final_code])
            .current_dir(&worktree)
            .output()
            .is_ok_and(|out| !out.status.success()),
        "no object was written to the repository"
    );

    git_ok(&worktree, &["add", "."]);
    git_ok(&worktree, &["commit", "-m", "feature"]);
    assert_eq!(version().await, final_code);
}
