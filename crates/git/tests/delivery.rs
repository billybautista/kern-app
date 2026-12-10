#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use git::{
    CommitOutcome, Delivery, DeliveryError, GhCli, GitCli, GitConfig, PushOutcome, RELATED_PRS_END,
    RELATED_PRS_START, WorktreeManager, WorktreeSpec,
};
use kern_core::EnvPolicy;

fn fake_gh_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-gh.sh")
}

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo_with_bare_remote(base_dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    let bare = base_dir.join(format!("{name}.git"));
    let repo = base_dir.join(name);
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&repo).unwrap();

    git_ok(&bare, &["init", "--bare", "-b", "main"]);
    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.name", "Kern Tester"]);
    git_ok(&repo, &["config", "user.email", "tester@kern.local"]);
    std::fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "initial commit"]);
    git_ok(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(&repo, &["push", "-u", "origin", "main"]);
    (repo, bare)
}

fn delivery_config(worktrees_root: &Path, gh_state_dir: &Path) -> GitConfig {
    GitConfig::new(worktrees_root)
        .with_gh_bin(fake_gh_path())
        .with_env_policy(EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env(
            "FAKE_GH_STATE_DIR",
            gh_state_dir.to_string_lossy().into_owned(),
        )
}

fn run_fake_gh(cwd: &Path, state_dir: &Path, args: &[&str]) -> String {
    let out = Command::new(fake_gh_path())
        .args(args)
        .current_dir(cwd)
        .env("FAKE_GH_STATE_DIR", state_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "fake-gh {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn delivery_commit_idempotent_push_ff_only_pr_reused_and_cross_linked() {
    let dir = tempfile::tempdir().unwrap();
    let (repo_api, _bare_api) = init_repo_with_bare_remote(dir.path(), "api");
    let (repo_web, bare_web) = init_repo_with_bare_remote(dir.path(), "web");
    let worktrees_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");

    let config = delivery_config(&worktrees_root, &gh_state);
    let cli = GitCli::new(config.clone());
    let manager = WorktreeManager::with_cli(cli.clone());
    let delivery = Delivery::new(cli);

    let wt_api = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-011".to_owned(),
            feature_id: "feat-ulid-11".to_owned(),
            feature_slug: "multi-repo".to_owned(),
            repo_name: "api".to_owned(),
            repo_path: repo_api.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();
    let wt_web = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-011".to_owned(),
            feature_id: "feat-ulid-11".to_owned(),
            feature_slug: "multi-repo".to_owned(),
            repo_name: "web".to_owned(),
            repo_path: repo_web.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();

    // Pre-create an open PR for `api` to verify reuse.
    let gh = GhCli::new(config);
    let pre_existing = gh
        .ensure_pr(
            "api",
            &wt_api.path,
            &wt_api.branch,
            "main",
            "Existing API PR",
            "Existing API body",
        )
        .await
        .unwrap();
    assert!(!pre_existing.reused);

    // Edit files in both worktrees.
    std::fs::write(wt_api.path.join("handler.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(
        wt_web.path.join("page.tsx"),
        "export const Page = () => null;\n",
    )
    .unwrap();

    // First delivery pass.
    delivery.stage_and_scan(&wt_api, &[]).await.unwrap();
    let c_api_1 = delivery
        .commit_once(
            &wt_api,
            "feat-ulid-11",
            "commit/1",
            "feat(api): add handler",
        )
        .await
        .unwrap();
    let sha_api = match c_api_1 {
        CommitOutcome::Created(sha) => sha,
        other => panic!("expected Created, got {other:?}"),
    };
    assert_eq!(
        delivery
            .push_ff_only(&wt_api, &wt_api.branch)
            .await
            .unwrap(),
        PushOutcome::Pushed
    );

    delivery.stage_and_scan(&wt_web, &[]).await.unwrap();
    let c_web_1 = delivery
        .commit_once(&wt_web, "feat-ulid-11", "commit/1", "feat(web): add page")
        .await
        .unwrap();
    let sha_web = match c_web_1 {
        CommitOutcome::Created(sha) => sha,
        other => panic!("expected Created, got {other:?}"),
    };
    assert_eq!(
        delivery
            .push_ff_only(&wt_web, &wt_web.branch)
            .await
            .unwrap(),
        PushOutcome::Pushed
    );

    // Verify trailers on commits.
    let api_msg = git_ok(&wt_api.path, &["log", "-1", "--format=%B"]);
    assert!(api_msg.contains("Kern-Feature: feat-ulid-11"));
    assert!(api_msg.contains("Kern-Step: commit/1"));

    let pr_api_1 = delivery
        .ensure_pr(
            "api",
            &wt_api.path,
            &wt_api.branch,
            "main",
            "feat(api): add handler",
            "API changes",
        )
        .await
        .unwrap();
    assert!(pr_api_1.reused, "pre-existing PR must be reused");
    assert_eq!(pr_api_1.number, pre_existing.number);

    let pr_web_1 = delivery
        .ensure_pr(
            "web",
            &wt_web.path,
            &wt_web.branch,
            "main",
            "feat(web): add page",
            "Web changes",
        )
        .await
        .unwrap();
    assert!(!pr_web_1.reused, "new PR should be created for web");

    delivery
        .link_related_prs(&[pr_api_1.clone(), pr_web_1.clone()])
        .await
        .unwrap();

    // Second delivery pass (idempotent replay).
    delivery.stage_and_scan(&wt_api, &[]).await.unwrap();
    assert_eq!(
        delivery
            .commit_once(
                &wt_api,
                "feat-ulid-11",
                "commit/1",
                "feat(api): add handler"
            )
            .await
            .unwrap(),
        CommitOutcome::Existing(sha_api.clone())
    );
    assert_eq!(
        delivery
            .push_ff_only(&wt_api, &wt_api.branch)
            .await
            .unwrap(),
        PushOutcome::UpToDate
    );

    delivery.stage_and_scan(&wt_web, &[]).await.unwrap();
    assert_eq!(
        delivery
            .commit_once(&wt_web, "feat-ulid-11", "commit/1", "feat(web): add page")
            .await
            .unwrap(),
        CommitOutcome::Existing(sha_web.clone())
    );
    assert_eq!(
        delivery
            .push_ff_only(&wt_web, &wt_web.branch)
            .await
            .unwrap(),
        PushOutcome::UpToDate
    );

    let pr_api_2 = delivery
        .ensure_pr(
            "api",
            &wt_api.path,
            &wt_api.branch,
            "main",
            "feat(api): add handler",
            "API changes",
        )
        .await
        .unwrap();
    let pr_web_2 = delivery
        .ensure_pr(
            "web",
            &wt_web.path,
            &wt_web.branch,
            "main",
            "feat(web): add page",
            "Web changes",
        )
        .await
        .unwrap();
    assert!(pr_api_2.reused);
    assert!(pr_web_2.reused);
    assert_eq!(pr_api_2.number, pr_api_1.number);
    assert_eq!(pr_web_2.number, pr_web_1.number);

    // Link again and verify no duplicate blocks.
    delivery
        .link_related_prs(&[pr_api_2.clone(), pr_web_2.clone()])
        .await
        .unwrap();

    let api_body_json: serde_json::Value = serde_json::from_str(&run_fake_gh(
        &wt_api.path,
        &gh_state,
        &["pr", "view", &pr_api_2.number.to_string(), "--json", "body"],
    ))
    .unwrap();
    let api_body = api_body_json["body"].as_str().unwrap();
    assert!(
        api_body.contains(&pr_web_2.url),
        "api body missing web PR link: {api_body}"
    );
    assert_eq!(api_body.matches(RELATED_PRS_START).count(), 1);
    assert_eq!(api_body.matches(RELATED_PRS_END).count(), 1);

    let web_body_json: serde_json::Value = serde_json::from_str(&run_fake_gh(
        &wt_web.path,
        &gh_state,
        &["pr", "view", &pr_web_2.number.to_string(), "--json", "body"],
    ))
    .unwrap();
    let web_body = web_body_json["body"].as_str().unwrap();
    assert!(
        web_body.contains(&pr_api_2.url),
        "web body missing api PR link: {web_body}"
    );
    assert_eq!(web_body.matches(RELATED_PRS_START).count(), 1);

    // Exactly 1 commit ahead of base_sha in each repo.
    assert_eq!(
        git_ok(
            &wt_api.path,
            &["rev-list", "--count", &format!("{}..HEAD", wt_api.base_sha)]
        ),
        "1"
    );
    assert_eq!(
        git_ok(
            &wt_web.path,
            &["rev-list", "--count", &format!("{}..HEAD", wt_web.base_sha)]
        ),
        "1"
    );

    // Verify diverged remote fails push_ff_only without forcing.
    let diverger = dir.path().join("diverger");
    git_ok(
        dir.path(),
        &[
            "clone",
            bare_web.to_str().unwrap(),
            diverger.to_str().unwrap(),
        ],
    );
    git_ok(&diverger, &["config", "user.name", "Other"]);
    git_ok(&diverger, &["config", "user.email", "other@kern.local"]);
    git_ok(&diverger, &["checkout", &wt_web.branch]);
    std::fs::write(diverger.join("remote_conflict.txt"), "remote commit\n").unwrap();
    git_ok(&diverger, &["add", "."]);
    git_ok(&diverger, &["commit", "-m", "remote advance"]);
    git_ok(&diverger, &["push", "origin", &wt_web.branch]);
    let remote_sha_before = git_ok(&diverger, &["rev-parse", "HEAD"]);

    // Local worktree makes a conflicting commit on the same branch.
    std::fs::write(wt_web.path.join("local_conflict.txt"), "local commit\n").unwrap();
    git_ok(&wt_web.path, &["add", "."]);
    git_ok(&wt_web.path, &["commit", "-m", "local advance"]);

    let err = delivery
        .push_ff_only(&wt_web, &wt_web.branch)
        .await
        .unwrap_err();
    assert!(
        matches!(err, DeliveryError::RemoteDiverged { .. }),
        "expected RemoteDiverged, got {err:?}"
    );
    // Remote tip was NOT overwritten (no force push!).
    let remote_tip = git_ok(
        &wt_web.path,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/{}", wt_web.branch),
        ],
    );
    assert!(remote_tip.starts_with(&remote_sha_before));
}

#[tokio::test]
async fn pr_is_needed_only_for_an_open_pr_or_commits_not_yet_merged() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _bare) = init_repo_with_bare_remote(dir.path(), "service");
    let gh_state = dir.path().join("gh-state");
    let cli = GitCli::new(delivery_config(&dir.path().join("worktrees"), &gh_state));
    let delivery = Delivery::new(cli.clone());
    let wt = WorktreeManager::with_cli(cli)
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-013".to_owned(),
            feature_id: "feat-ulid-13".to_owned(),
            feature_slug: "needs-pr".to_owned(),
            repo_name: "service".to_owned(),
            repo_path: repo,
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();
    let needs_pr = || delivery.needs_pr(&wt.path, &wt.branch, &wt.base_sha);
    let commit_and_push = async |file: &str| {
        std::fs::write(wt.path.join(file), "x\n").unwrap();
        git_ok(&wt.path, &["add", "."]);
        git_ok(&wt.path, &["commit", "-m", file]);
        delivery.push_ff_only(&wt, &wt.branch).await.unwrap();
    };
    assert!(!needs_pr().await.unwrap());

    commit_and_push("first.txt").await;
    assert!(needs_pr().await.unwrap());
    delivery
        .ensure_pr("service", &wt.path, &wt.branch, "main", "First", "Body")
        .await
        .unwrap();
    assert!(needs_pr().await.unwrap());

    // A squash merge leaves the branch ahead of its base with nothing new to deliver.
    let state_file = std::fs::read_dir(&gh_state)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    state["prs"][0]["state"] = serde_json::json!("merged");
    std::fs::write(&state_file, state.to_string()).unwrap();
    assert!(!needs_pr().await.unwrap());

    commit_and_push("second.txt").await;
    assert!(needs_pr().await.unwrap());
}

#[tokio::test]
async fn delivery_blocks_staged_dotenv_secret_and_retries_after_crash_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _bare) = init_repo_with_bare_remote(dir.path(), "service");
    let worktrees_root = dir.path().join("worktrees");
    let gh_state = dir.path().join("gh-state");

    // Secret assembled strictly at runtime by concatenating parts.
    let runtime_secret = ["kern_", "live_secret_", "9876543210"].concat();
    let gh_token = ["ghp_", "0123456789abcdefghij", "KLMNOPQRST"].concat();

    // Put a real .env in the original repo so its values are known to the scanner too.
    std::fs::write(repo.join(".env"), format!("API_KEY={runtime_secret}\n")).unwrap();

    let config = delivery_config(&worktrees_root, &gh_state);
    let cli = GitCli::new(config);
    let manager = WorktreeManager::with_cli(cli.clone());
    let delivery = Delivery::new(cli);

    let wt = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-012".to_owned(),
            feature_id: "feat-ulid-12".to_owned(),
            feature_slug: "secret-guard".to_owned(),
            repo_name: "service".to_owned(),
            repo_path: repo.clone(),
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();

    // 1. Place a `.env` file with a runtime-built secret inside the worktree.
    std::fs::write(wt.path.join(".env"), format!("SECRET={runtime_secret}\n")).unwrap();
    std::fs::write(wt.path.join("code.rs"), "pub fn clean() {}\n").unwrap();

    let err = delivery
        .stage_and_scan(&wt, std::slice::from_ref(&runtime_secret))
        .await
        .unwrap_err();
    let msg = err.to_string();
    match &err {
        DeliveryError::SecretsStaged { files } => {
            assert!(files.iter().any(|f| f == ".env"), "files: {files:?}");
        }
        other => panic!("expected SecretsStaged, got {other:?}"),
    }
    assert!(msg.contains(".env"), "message should name .env: {msg}");
    assert!(
        msg.contains("secretos"),
        "message should explain Kern never commits secrets: {msg}"
    );
    assert!(
        !msg.contains(&runtime_secret),
        "error message leaked secret value!"
    );

    // Nothing left staged in index!
    let staged = git_ok(&wt.path, &["diff", "--cached", "--name-only"]);
    assert!(
        staged.is_empty(),
        "index must be reset after secret block: {staged}"
    );

    // 2. Remove `.env`, but leak a GitHub token inside a regular source file.
    std::fs::remove_file(wt.path.join(".env")).unwrap();
    std::fs::write(
        wt.path.join("code.rs"),
        format!("pub const TOKEN: &str = \"{gh_token}\";\n"),
    )
    .unwrap();
    let err2 = delivery.stage_and_scan(&wt, &[]).await.unwrap_err();
    assert!(
        matches!(err2, DeliveryError::SecretsStaged { ref files } if files.contains(&"code.rs".to_owned()))
    );
    assert!(!err2.to_string().contains(&gh_token));
    assert!(git_ok(&wt.path, &["diff", "--cached", "--name-only"]).is_empty());

    // 3. Clean up the source file, commit + push, simulate crash BEFORE PR creation, then retry full delivery.
    std::fs::write(wt.path.join("code.rs"), "pub fn clean() -> bool { true }\n").unwrap();

    delivery.stage_and_scan(&wt, &[]).await.unwrap();
    let first_commit = delivery
        .commit_once(
            &wt,
            "feat-ulid-12",
            "commit/1",
            "feat: clean implementation",
        )
        .await
        .unwrap();
    let commit_sha = match first_commit {
        CommitOutcome::Created(sha) => sha,
        other => panic!("expected Created, got {other:?}"),
    };
    assert_eq!(
        delivery.push_ff_only(&wt, &wt.branch).await.unwrap(),
        PushOutcome::Pushed
    );

    // --- Simulated crash here (before ensure_pr) ---
    // Retry full delivery sequence from scratch:
    delivery.stage_and_scan(&wt, &[]).await.unwrap();
    assert_eq!(
        delivery
            .commit_once(
                &wt,
                "feat-ulid-12",
                "commit/1",
                "feat: clean implementation"
            )
            .await
            .unwrap(),
        CommitOutcome::Existing(commit_sha)
    );
    assert_eq!(
        delivery.push_ff_only(&wt, &wt.branch).await.unwrap(),
        PushOutcome::UpToDate
    );
    let pr1 = delivery
        .ensure_pr(
            "service",
            &wt.path,
            &wt.branch,
            "main",
            "feat: clean implementation",
            "Body",
        )
        .await
        .unwrap();
    assert!(!pr1.reused);

    // Retrying once more still produces zero duplicate commits and zero duplicate PRs.
    let pr2 = delivery
        .ensure_pr(
            "service",
            &wt.path,
            &wt.branch,
            "main",
            "feat: clean implementation",
            "Body",
        )
        .await
        .unwrap();
    assert!(pr2.reused);
    assert_eq!(pr1.number, pr2.number);
    assert_eq!(
        git_ok(
            &wt.path,
            &["rev-list", "--count", &format!("{}..HEAD", wt.base_sha)]
        ),
        "1"
    );
}

#[tokio::test]
async fn delivery_pushes_the_approved_commit_when_the_local_branch_moves() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, bare) = init_repo_with_bare_remote(dir.path(), "app");
    let cli = GitCli::new(GitConfig::new(dir.path().join("worktrees")));
    let worktree = WorktreeManager::with_cli(cli.clone())
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-001".to_owned(),
            feature_id: "feat-ulid-1".to_owned(),
            feature_slug: "approved-commit".to_owned(),
            repo_name: "app".to_owned(),
            repo_path: repo,
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();
    git_ok(
        &worktree.path,
        &["commit", "--allow-empty", "-m", "Approved"],
    );
    let approved = git_ok(&worktree.path, &["rev-parse", "HEAD"]);
    git_ok(
        &worktree.path,
        &["commit", "--allow-empty", "-m", "New change"],
    );

    let delivery = Delivery::new(cli);
    assert_eq!(
        delivery
            .push_commit_ff_only(&worktree, &worktree.branch, &approved)
            .await
            .unwrap(),
        PushOutcome::Pushed,
    );
    assert_eq!(
        git_ok(
            &bare,
            &["rev-parse", &format!("refs/heads/{}", worktree.branch)]
        ),
        approved,
    );
    assert_ne!(git_ok(&worktree.path, &["rev-parse", "HEAD"]), approved);
}

#[tokio::test]
async fn commits_the_agent_made_itself_are_what_ships() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _bare) = init_repo_with_bare_remote(dir.path(), "api");
    let config = delivery_config(&dir.path().join("worktrees"), &dir.path().join("gh-state"));
    let cli = GitCli::new(config);
    let manager = WorktreeManager::with_cli(cli.clone());
    let delivery = Delivery::new(cli);
    let wt = manager
        .ensure(WorktreeSpec {
            workspace_slug: "ws".to_owned(),
            feature_readable_id: "FEAT-012".to_owned(),
            feature_id: "feat-ulid-12".to_owned(),
            feature_slug: "agent-commits".to_owned(),
            repo_name: "api".to_owned(),
            repo_path: repo,
            install_cmd: None,
            branch_template: None,
        })
        .await
        .unwrap();

    // Nothing changed yet: nothing to ship.
    delivery.stage_and_scan(&wt, &[]).await.unwrap();
    assert_eq!(
        delivery
            .commit_once(&wt, "feat-ulid-12", "commit/1", "feat: x")
            .await
            .unwrap(),
        CommitOutcome::NothingToCommit
    );

    std::fs::write(wt.path.join("agent.rs"), "pub fn agent() {}\n").unwrap();
    git_ok(&wt.path, &["add", "agent.rs"]);
    git_ok(&wt.path, &["commit", "-q", "-m", "agent work"]);
    let head = git_ok(&wt.path, &["rev-parse", "HEAD"]).trim().to_owned();

    delivery.stage_and_scan(&wt, &[]).await.unwrap();
    assert_eq!(
        delivery
            .commit_once(&wt, "feat-ulid-12", "commit/1", "feat: x")
            .await
            .unwrap(),
        CommitOutcome::Existing(head)
    );
}
