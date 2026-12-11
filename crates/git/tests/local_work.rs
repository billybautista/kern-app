#![allow(clippy::unwrap_used, clippy::expect_used)]

//! What a checkout has that a new worktree would not get, and moving an
//! untouched worktree to a newer base.

use std::path::{Path, PathBuf};
use std::process::Command;

use git::{GitCli, GitConfig, fast_forward_untouched, local_work, read_checkout_state};

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Env {
    dir: tempfile::TempDir,
    repo: PathBuf,
}

/// A repository whose `origin/main` has only a README, like a project whose
/// code was never committed.
fn repo_with_empty_base() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Test"]);
    git_ok(&repo, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo.join("README.md"), "demo\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "initial"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    Env { dir, repo }
}

fn cli(env: &Env) -> GitCli {
    GitCli::new(GitConfig::new(env.dir.path().join("worktrees")))
}

#[tokio::test]
async fn a_clean_pushed_checkout_has_no_local_work() {
    let env = repo_with_empty_base();
    let work = local_work(&cli(&env), &env.repo).await.unwrap();
    assert!(work.is_empty(), "{work:?}");
    assert!(work.on_base_branch());
    assert_eq!(work.base_branch, "main");
}

#[tokio::test]
async fn staged_unstaged_and_new_files_are_local_work() {
    let env = repo_with_empty_base();
    std::fs::write(env.repo.join("package.json"), "{}").unwrap();
    git_ok(&env.repo, &["add", "package.json"]);
    std::fs::write(env.repo.join("README.md"), "changed\n").unwrap();
    std::fs::write(env.repo.join("notes.md"), "new\n").unwrap();

    let state = read_checkout_state(&cli(&env), &env.repo).await.unwrap();
    assert_eq!(state.staged.len(), 1);
    assert_eq!(state.unstaged.len(), 1);
    assert_eq!(state.untracked, vec!["notes.md"]);

    let work = local_work(&cli(&env), &env.repo).await.unwrap();
    assert_eq!(work.uncommitted_files, 3);
    assert_eq!(work.commits_missing, 0);
}

#[tokio::test]
async fn commits_not_pushed_and_other_branches_are_local_work() {
    let env = repo_with_empty_base();
    git_ok(&env.repo, &["switch", "-c", "feature"]);
    std::fs::write(env.repo.join("app.ts"), "export {}\n").unwrap();
    git_ok(&env.repo, &["add", "."]);
    git_ok(&env.repo, &["commit", "-m", "app"]);

    let work = local_work(&cli(&env), &env.repo).await.unwrap();
    assert_eq!(work.commits_missing, 1);
    assert_eq!(work.uncommitted_files, 0);
    assert!(!work.on_base_branch());
    assert_eq!(work.branch.as_deref(), Some("feature"));
}

#[tokio::test]
async fn an_untouched_worktree_moves_to_the_newer_base() {
    let env = repo_with_empty_base();
    let cli = cli(&env);
    let base_sha = git_ok(&env.repo, &["rev-parse", "HEAD"]);
    let worktree = env.dir.path().join("task");
    git_ok(
        &env.repo,
        &[
            "worktree",
            "add",
            "-b",
            "task",
            worktree.to_str().unwrap(),
            &base_sha,
        ],
    );
    assert_eq!(
        fast_forward_untouched(&cli, &worktree, "main", &base_sha)
            .await
            .unwrap(),
        None,
        "the base did not move"
    );

    // The user commits the code and pushes it.
    std::fs::write(env.repo.join("package.json"), "{}").unwrap();
    git_ok(&env.repo, &["add", "."]);
    git_ok(&env.repo, &["commit", "-m", "app"]);
    git_ok(&env.repo, &["push", "origin", "main"]);
    let pushed = git_ok(&env.repo, &["rev-parse", "HEAD"]);

    let moved = fast_forward_untouched(&cli, &worktree, "main", &base_sha)
        .await
        .unwrap();
    assert_eq!(moved.as_deref(), Some(pushed.as_str()));
    assert!(worktree.join("package.json").exists());
    assert_eq!(git_ok(&worktree, &["branch", "--show-current"]), "task");
}

#[tokio::test]
async fn a_worktree_with_work_is_left_to_the_developer() {
    let env = repo_with_empty_base();
    let cli = cli(&env);
    let base_sha = git_ok(&env.repo, &["rev-parse", "HEAD"]);
    let worktree = env.dir.path().join("task");
    git_ok(
        &env.repo,
        &[
            "worktree",
            "add",
            "-b",
            "task",
            worktree.to_str().unwrap(),
            &base_sha,
        ],
    );
    std::fs::write(worktree.join("draft.ts"), "x\n").unwrap();

    std::fs::write(env.repo.join("package.json"), "{}").unwrap();
    git_ok(&env.repo, &["add", "."]);
    git_ok(&env.repo, &["commit", "-m", "app"]);
    git_ok(&env.repo, &["push", "origin", "main"]);

    assert_eq!(
        fast_forward_untouched(&cli, &worktree, "main", &base_sha)
            .await
            .unwrap(),
        None
    );
    assert!(!worktree.join("package.json").exists());
}

#[tokio::test]
async fn publishing_commits_only_the_given_paths_and_pushes_to_the_base() {
    let env = repo_with_empty_base();
    let cli = cli(&env);
    std::fs::write(env.repo.join("package.json"), "{}").unwrap();
    git_ok(&env.repo, &["add", "package.json"]);
    std::fs::write(env.repo.join("app.ts"), "export {}\n").unwrap();
    std::fs::write(env.repo.join(".env"), "TOKEN=x\n").unwrap();
    git_ok(&env.repo, &["add", ".env"]);

    let commit = git::commit_and_push_to_base(
        &cli,
        &env.repo,
        "main",
        &["package.json".to_owned(), "app.ts".to_owned()],
        "Add the app",
    )
    .await
    .unwrap()
    .unwrap();

    let remote = git_ok(&env.repo, &["ls-remote", "origin", "refs/heads/main"]);
    assert!(remote.starts_with(&commit), "{remote}");
    let files = git_ok(&env.repo, &["show", "--name-only", "--format=", &commit]);
    assert_eq!(files, "app.ts\npackage.json");
    // What was left out stays as the user had it.
    let state = read_checkout_state(&cli, &env.repo).await.unwrap();
    assert_eq!(state.staged.len(), 1);
    assert_eq!(state.staged[0].path, ".env");
    let work = local_work(&cli, &env.repo).await.unwrap();
    assert_eq!(work.commits_missing, 0);
}
