#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use git::{CleanupResult, FileChangeStatus, GitConfig, WorktreeManager, WorktreeSpec};

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: stdout={} stderr={}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct TempRepoWithRemote {
    _dir: tempfile::TempDir,
    bare_path: PathBuf,
    repo_path: PathBuf,
    worktrees_root: PathBuf,
}

fn setup_repo_with_bare_remote() -> TempRepoWithRemote {
    let dir = tempfile::tempdir().unwrap();
    let bare_path = dir.path().join("origin.git");
    let repo_path = dir.path().join("repo");
    let worktrees_root = dir.path().join("worktrees");

    std::fs::create_dir_all(&bare_path).unwrap();
    std::fs::create_dir_all(&repo_path).unwrap();
    git_ok(&bare_path, &["init", "--bare", "-b", "main"]);

    git_ok(&repo_path, &["init", "-b", "main"]);
    git_ok(&repo_path, &["config", "user.name", "Test User"]);
    git_ok(&repo_path, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo_path.join("README.md"), "hello\nworld\n").unwrap();
    std::fs::write(
        repo_path.join("package.json"),
        r#"{"name":"demo","version":"1.0.0"}"#,
    )
    .unwrap();
    git_ok(&repo_path, &["add", "."]);
    git_ok(&repo_path, &["commit", "-m", "initial commit"]);
    git_ok(
        &repo_path,
        &["remote", "add", "origin", bare_path.to_str().unwrap()],
    );
    git_ok(&repo_path, &["push", "-u", "origin", "main"]);

    TempRepoWithRemote {
        _dir: dir,
        bare_path,
        repo_path,
        worktrees_root,
    }
}

#[tokio::test]
async fn worktree_lifecycle_install_changes_reinstall_and_cancel_cleanup() {
    let env = setup_repo_with_bare_remote();

    // Push a newer commit to bare remote from a separate clone so origin/main is ahead of local main.
    let remote_pusher = env._dir.path().join("pusher");
    git_ok(
        env._dir.path(),
        &[
            "clone",
            env.bare_path.to_str().unwrap(),
            remote_pusher.to_str().unwrap(),
        ],
    );
    git_ok(&remote_pusher, &["config", "user.name", "Remote Bot"]);
    git_ok(&remote_pusher, &["config", "user.email", "bot@example.com"]);
    std::fs::write(remote_pusher.join("upstream.txt"), "from remote\n").unwrap();
    git_ok(&remote_pusher, &["add", "."]);
    git_ok(&remote_pusher, &["commit", "-m", "upstream advance"]);
    git_ok(&remote_pusher, &["push", "origin", "main"]);
    let expected_base_sha = git_ok(&remote_pusher, &["rev-parse", "HEAD"]);
    let local_main_before = git_ok(&env.repo_path, &["rev-parse", "refs/heads/main"]);
    assert_ne!(local_main_before, expected_base_sha);

    let install_log = env._dir.path().join("install.log");
    let install_cmd = format!("echo installed >> '{}'", install_log.display());

    let manager = WorktreeManager::new(GitConfig::new(&env.worktrees_root));

    let spec = WorktreeSpec {
        workspace_slug: "My Workspace".to_owned(),
        feature_readable_id: "FEAT-007".to_owned(),
        feature_id: "01ULID".to_owned(),
        feature_slug: "Add Billing API".to_owned(),
        repo_name: "api".to_owned(),
        repo_path: env.repo_path.clone(),
        install_cmd: Some(install_cmd.clone()),
        branch_template: None,
    };

    let mut wt = manager.ensure(spec.clone()).await.unwrap();
    assert_eq!(
        wt.path,
        env.worktrees_root
            .join("my-workspace")
            .join("FEAT-007")
            .join("api")
    );
    assert_eq!(wt.branch, "kern/feat-007-add-billing-api");
    assert_eq!(wt.base_branch, "main");
    assert_eq!(wt.base_sha, expected_base_sha);
    assert!(wt.installed);
    assert!(wt.path.join("upstream.txt").exists());
    // Local main in user checkout was NOT moved!
    assert_eq!(
        git_ok(&env.repo_path, &["rev-parse", "refs/heads/main"]),
        local_main_before
    );

    // Install ran exactly once.
    let runs = std::fs::read_to_string(&install_log)
        .unwrap()
        .lines()
        .count();
    assert_eq!(runs, 1);

    // Calling ensure again reuses the existing worktree and does NOT re-run install.
    let reused = manager.ensure(spec).await.unwrap();
    assert_eq!(reused.path, wt.path);
    assert!(!reused.installed);
    let runs_after_reuse = std::fs::read_to_string(&install_log)
        .unwrap()
        .lines()
        .count();
    assert_eq!(runs_after_reuse, 1);

    // Modify tracked file and create untracked file (non-manifest): reinstall does NOT run.
    std::fs::write(wt.path.join("README.md"), "hello\nupdated\nextra\n").unwrap();
    std::fs::write(wt.path.join("new_file.txt"), "line1\nline2\n").unwrap();

    let reinstalled_non_manifest = manager
        .reinstall_if_manifests_changed(&mut wt, Some(&install_cmd))
        .await
        .unwrap();
    assert!(!reinstalled_non_manifest);
    assert_eq!(
        std::fs::read_to_string(&install_log)
            .unwrap()
            .lines()
            .count(),
        1
    );

    // Detect changes from git status & git diff.
    let changes = manager.changes(&wt).await.unwrap();
    let readme = changes
        .files
        .iter()
        .find(|f| f.path == "README.md")
        .expect("README.md change missing");
    assert_eq!(readme.status, FileChangeStatus::Modified);
    assert_eq!(readme.additions, 2);
    assert_eq!(readme.deletions, 1);

    let new_file = changes
        .files
        .iter()
        .find(|f| f.path == "new_file.txt")
        .expect("new_file.txt change missing");
    assert_eq!(new_file.status, FileChangeStatus::Untracked);
    assert_eq!(new_file.additions, 2);

    // Change manifest (package.json): reinstall runs again!
    std::fs::write(
        wt.path.join("package.json"),
        r#"{"name":"demo","version":"1.1.0"}"#,
    )
    .unwrap();
    let reinstalled_manifest = manager
        .reinstall_if_manifests_changed(&mut wt, Some(&install_cmd))
        .await
        .unwrap();
    assert!(reinstalled_manifest);
    assert_eq!(
        std::fs::read_to_string(&install_log)
            .unwrap()
            .lines()
            .count(),
        2
    );

    // Create a second, clean worktree for another feature to test cancel cleanup.
    let clean_wt = manager
        .ensure(WorktreeSpec {
            workspace_slug: "My Workspace".to_owned(),
            feature_readable_id: "FEAT-008".to_owned(),
            feature_id: "02ULID".to_owned(),
            feature_slug: "Clean Cancel".to_owned(),
            repo_name: "api".to_owned(),
            repo_path: env.repo_path.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();
    assert!(clean_wt.path.exists());

    let cleanup = manager
        .cleanup_on_cancel(&[wt.clone(), clean_wt.clone()])
        .await
        .unwrap();
    assert_eq!(cleanup.len(), 2);
    assert!(
        matches!(cleanup[0].1, CleanupResult::Kept { .. }),
        "dirty worktree should be kept: {:?}",
        cleanup[0]
    );
    assert_eq!(cleanup[1].1, CleanupResult::Removed);
    assert!(wt.path.exists(), "dirty worktree must remain on disk");
    assert!(!clean_wt.path.exists(), "clean worktree must be removed");

    // Clean branch was deleted since it had no commits ahead and was not pushed.
    let branch_exists = Command::new("git")
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{}", clean_wt.branch),
        ])
        .current_dir(&env.repo_path)
        .status()
        .unwrap()
        .success();
    assert!(
        !branch_exists,
        "clean unpushed kern branch should be deleted"
    );
}

#[tokio::test]
async fn worktree_rejects_preexisting_branch_not_owned_by_worktree() {
    let env = setup_repo_with_bare_remote();
    git_ok(&env.repo_path, &["branch", "kern/feat-009-collision"]);

    let manager = WorktreeManager::new(GitConfig::new(&env.worktrees_root));
    let err = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-009".to_owned(),
            feature_id: "id9".to_owned(),
            feature_slug: "collision".to_owned(),
            repo_name: "repo".to_owned(),
            repo_path: env.repo_path.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("already exists"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn a_branch_template_names_the_branch_and_a_clash_gets_a_suffix() {
    let env = setup_repo_with_bare_remote();
    let manager = WorktreeManager::new(GitConfig::new(&env.worktrees_root));
    let spec = |readable: &str| WorktreeSpec {
        workspace_slug: "ws".to_owned(),
        feature_readable_id: readable.to_owned(),
        feature_id: format!("id-{readable}"),
        feature_slug: "Add Billing API".to_owned(),
        repo_name: "api".to_owned(),
        repo_path: env.repo_path.clone(),
        install_cmd: None,
        branch_template: Some("feat/{task}".to_owned()),
    };

    let first = manager.ensure_checkout(spec("FEAT-1")).await.unwrap();
    assert_eq!(first.branch, "feat/add-billing-api");
    // The same task again keeps its branch.
    let again = manager.ensure_checkout(spec("FEAT-1")).await.unwrap();
    assert_eq!(again.branch, first.branch);
    // Another task with the same title does not collide with it.
    let second = manager.ensure_checkout(spec("FEAT-2")).await.unwrap();
    assert_eq!(second.branch, "feat/add-billing-api-2");
}

#[tokio::test]
async fn concurrent_features_on_one_repo_all_get_a_worktree_from_the_same_base() {
    let env = setup_repo_with_bare_remote();
    let base = git_ok(&env.repo_path, &["rev-parse", "HEAD"]);

    let mut tasks = Vec::new();
    for n in 0..6 {
        let manager = WorktreeManager::new(GitConfig::new(&env.worktrees_root));
        let repo_path = env.repo_path.clone();
        tasks.push(tokio::spawn(async move {
            manager
                .ensure_checkout(WorktreeSpec {
                    workspace_slug: "demo".to_owned(),
                    feature_readable_id: format!("FEAT-{n}"),
                    feature_id: format!("feature-{n}"),
                    feature_slug: format!("parallel {n}"),
                    repo_name: "repo".to_owned(),
                    repo_path,
                    install_cmd: None,
                    branch_template: None,
                })
                .await
        }));
    }

    for task in tasks {
        let info = task.await.unwrap().unwrap();
        assert_eq!(info.base_sha, base);
        assert!(info.path.exists());
    }
}
