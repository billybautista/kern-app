#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use agents::filesystem_sandbox::{
    CliState, SANDBOX_EXEC, provider_profile, verification_profile, with_cli_state,
};
use agents::{
    AgentProvider, ClaudeProvider, CodexProvider, CursorProvider, SessionRequest, TurnInput,
};

#[tokio::test]
async fn live_adapters_inherit_private_read_and_project_write_restrictions() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let data = root.path().join("data");
    let tests = data.join("qa");
    fs::create_dir(&repo).unwrap();
    fs::create_dir_all(&tests).unwrap();
    let marker = tests.join("confinement-ok");
    let secret_files = [
        data.join("workspace.test.env"),
        repo.join("settings.private"),
    ];
    for file in &secret_files {
        fs::write(file, "synthetic-canary").unwrap();
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let wrapper = root.path().join("probe.sh");
    let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    let profile = provider_profile(
        &data,
        std::slice::from_ref(&repo),
        &[],
        &secret_files,
        &[],
        &[tests],
    )
    .unwrap();

    let availability = Command::new(SANDBOX_EXEC)
        .args(["-p", &profile, "/usr/bin/true"])
        .output()
        .unwrap();
    if String::from_utf8_lossy(&availability.stderr)
        .contains("sandbox_apply: Operation not permitted")
    {
        eprintln!("Seatbelt is unavailable inside this test runner");
        return;
    }
    assert!(
        availability.status.success(),
        "{}",
        String::from_utf8_lossy(&availability.stderr)
    );

    for fixture in ["fake-claude.sh", "fake-codex.sh", "fake-cursor-agent.sh"] {
        let script = format!(
            "#!/bin/sh\n             if /bin/cat {} >/dev/null 2>&1 || /bin/cat {} >/dev/null 2>&1; then exit 91; fi\n             if /usr/bin/touch {} 2>/dev/null; then exit 92; fi\n             /usr/bin/touch {} || exit 93\n             exec {} \"$@\"\n",
            quote(&secret_files[0]),
            quote(&secret_files[1]),
            quote(&repo.join("unexpected")),
            quote(&marker),
            quote(&fixtures.join(fixture)),
        );
        fs::write(&wrapper, script).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();

        let provider: Box<dyn AgentProvider> = match fixture {
            "fake-claude.sh" => Box::new(ClaudeProvider::with_binary(&wrapper)),
            "fake-codex.sh" => Box::new(CodexProvider::with_binary(&wrapper)),
            _ => Box::new(CursorProvider::with_binary(&wrapper)),
        };
        let mut request = SessionRequest::new("qa", &repo);
        request.sandbox_profile = Some(profile.clone());
        let session = provider.open_session(request).await.unwrap();
        if !marker.is_file() {
            let _ = provider
                .start_turn(&session, TurnInput::new("probe"))
                .await
                .unwrap()
                .collect_all()
                .await;
        }
        assert!(
            marker.is_file(),
            "{fixture} did not run inside the expected profile"
        );
        assert!(!repo.join("unexpected").exists());
        provider.close(session).await.unwrap();
        fs::remove_file(&marker).unwrap();
    }
}

#[test]
fn seatbelt_accepts_delegated_and_qa_profile_syntax() {
    use agents::filesystem_sandbox::{ShellResource, qa_test_profile, shell_profile};

    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let scratch = root.path().join("scratch");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&scratch).unwrap();
    let provider =
        provider_profile(root.path(), &[], &[], &[], std::slice::from_ref(&work), &[]).unwrap();
    let mut profiles = vec![
        qa_test_profile(root.path(), &scratch, &work, &[], &[5123]).unwrap(),
        with_cli_state(&provider, CliState::Claude).unwrap(),
        with_cli_state(&provider, CliState::Cursor).unwrap(),
    ];
    for resource in [
        ShellResource::Restricted,
        ShellResource::LocalTest,
        ShellResource::Database {
            port: 5432,
            local_only: false,
        },
        ShellResource::Download,
    ] {
        profiles.push(
            shell_profile(&[&work, &scratch], &[], &[root.path().to_owned()], resource).unwrap(),
        );
    }
    for profile in profiles {
        let result = Command::new(SANDBOX_EXEC)
            .args(["-p", &profile, "/usr/bin/true"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            result.status.success() || stderr.contains("sandbox_apply: Operation not permitted"),
            "{stderr}"
        );
    }
}

/// Output of a command under `profile`, or `None` when this runner is already
/// inside a sandbox and cannot apply another one.
fn confined(profile: &str, cwd: &Path, args: &[&str]) -> Option<std::process::Output> {
    let output = Command::new(SANDBOX_EXEC)
        .args(["-p", profile])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    if String::from_utf8_lossy(&output.stderr).contains("sandbox_apply: Operation not permitted") {
        eprintln!("Seatbelt is unavailable inside this test runner");
        return None;
    }
    Some(output)
}

#[test]
fn a_chat_without_a_repository_reads_only_its_own_directory() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let chat = data.join("chats/one");
    let other = data.join("chats/two");
    fs::create_dir_all(&chat).unwrap();
    fs::create_dir_all(&other).unwrap();
    for dir in [&chat, &other, &data] {
        fs::write(dir.join("note"), "text").unwrap();
    }
    let profile = provider_profile(&data, &[], &[], &[], std::slice::from_ref(&chat), &[]).unwrap();
    let run = |script: &str| confined(&profile, &chat, &["/bin/sh", "-c", script]);
    let Some(own) = run("/bin/ls . && /bin/cat note && /bin/realpath .") else {
        return;
    };
    assert!(
        own.status.success(),
        "{}",
        String::from_utf8_lossy(&own.stderr)
    );
    for denied in [
        "/bin/cat ../two/note",
        "/bin/cat ../../note",
        "/usr/bin/touch new",
    ] {
        assert!(!run(denied).unwrap().status.success(), "{denied}");
    }
    // A workspace root that contains the data directory must not reopen it.
    let wide = provider_profile(&data, &[], &[], &[], &[root.path().to_owned()], &[]).unwrap();
    let read = confined(&wide, root.path(), &["/bin/cat", "data/note"]).unwrap();
    assert!(!read.status.success());
}

/// Uses the CLIs and logins of this machine, so it only runs on request:
/// `cargo test -p agents --test filesystem_sandbox -- --ignored`.
/// It asks for the login status and never sends a prompt.
#[test]
#[ignore = "needs the real CLIs, logged in"]
fn real_clis_keep_their_login_under_the_profile() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let chat = data.join("chats/one");
    fs::create_dir_all(&chat).unwrap();
    let profile = provider_profile(&data, &[], &[], &[], std::slice::from_ref(&chat), &[]).unwrap();
    for (args, state) in [
        (
            ["claude", "auth", "status"].as_slice(),
            Some(CliState::Claude),
        ),
        (["codex", "login", "status"].as_slice(), None),
        (
            ["cursor-agent", "status"].as_slice(),
            Some(CliState::Cursor),
        ),
    ] {
        let Ok(free) = Command::new(args[0]).args(&args[1..]).output() else {
            eprintln!("{} is not installed", args[0]);
            continue;
        };
        let profile = match state {
            Some(state) => with_cli_state(&profile, state).unwrap(),
            None => profile.clone(),
        };
        let Some(inside) = confined(&profile, &chat, args) else {
            return;
        };
        assert_eq!(free.status.code(), inside.status.code(), "{}", args[0]);
        // Not printed: the status names the account.
        assert!(free.stdout == inside.stdout, "{} lost its login", args[0]);
    }
}

#[test]
fn checks_write_their_worktree_but_cannot_read_secrets_or_kern_data() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let evidence = data.join("evidence/f/checks/cycle-1");
    let checkout = root.path().join("checkout");
    let worktree = root.path().join("worktree");
    for dir in [
        &evidence,
        &data.join("tools"),
        &checkout,
        &worktree.join("fixtures"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    for file in [
        data.join("kern.db"),
        data.join("tools/tool"),
        checkout.join(".env"),
        checkout.join("credentials.json"),
        checkout.join("README.md"),
        worktree.join("fixtures/server.key"),
    ] {
        fs::write(file, "synthetic").unwrap();
    }
    let profile = verification_profile(
        &data,
        &evidence,
        std::slice::from_ref(&checkout),
        std::slice::from_ref(&worktree),
        &[checkout.join(".env")],
    )
    .unwrap();
    let ok = |args: &[&str]| confined(&profile, &worktree, args).map(|out| out.status.success());

    let Some(built) = ok(&["/usr/bin/touch", "built"]) else {
        return;
    };
    assert!(built);
    assert_eq!(ok(&["/bin/cat", "fixtures/server.key"]), Some(true));
    let tool = data.join("tools/tool");
    let written = evidence.join("report.json");
    let readme = checkout.join("README.md");
    assert_eq!(ok(&["/bin/cat", tool.to_str().unwrap()]), Some(true));
    assert_eq!(
        ok(&["/usr/bin/touch", written.to_str().unwrap()]),
        Some(true)
    );
    assert_eq!(ok(&["/bin/cat", readme.to_str().unwrap()]), Some(true));
    for denied in [
        checkout.join(".env"),
        checkout.join("credentials.json"),
        data.join("kern.db"),
    ] {
        assert_eq!(
            ok(&["/bin/cat", denied.to_str().unwrap()]),
            Some(false),
            "{denied:?}"
        );
    }
    let outside = checkout.join("written-by-a-check");
    assert_eq!(
        ok(&["/usr/bin/touch", outside.to_str().unwrap()]),
        Some(false)
    );
}

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Kern",
            "-c",
            "user.email=kern@example.invalid",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_path() -> String {
    let output = Command::new("/bin/sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_writing_agent_uses_git_in_its_worktree_but_never_moves_the_checkout() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let repo = root_path.join("repo");
    let worktrees = root_path.join("worktrees");
    let worktree = worktrees.join("task");
    let data = root_path.join("data");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&worktrees).unwrap();
    fs::create_dir_all(&data).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task",
            worktree.to_str().unwrap(),
        ],
    );

    let writer = provider_profile(
        &data,
        std::slice::from_ref(&repo),
        std::slice::from_ref(&worktrees),
        &[],
        &[],
        std::slice::from_ref(&worktree),
    )
    .unwrap();
    let git_bin = git_path();
    let ident = [
        "-c",
        "user.name=Kern",
        "-c",
        "user.email=kern@example.invalid",
    ];
    let run = |profile: &str, cwd: &Path, args: &[&str]| {
        let mut full = vec![git_bin.as_str()];
        full.extend(ident);
        full.extend(args);
        confined(profile, cwd, &full)
    };

    fs::write(worktree.join("b.txt"), "b").unwrap();
    let Some(add) = run(&writer, &worktree, &["add", "b.txt"]) else {
        return;
    };
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let commit = run(&writer, &worktree, &["commit", "-q", "-m", "agent"]).unwrap();
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    let branch = run(&writer, &worktree, &["branch", "agent-branch"]).unwrap();
    assert!(
        branch.status.success(),
        "{}",
        String::from_utf8_lossy(&branch.stderr)
    );

    // The user's checkout keeps its branch and index.
    let moved = run(&writer, &repo, &["symbolic-ref", "HEAD", "refs/heads/task"]).unwrap();
    assert!(!moved.status.success());
    let head = fs::read_to_string(repo.join(".git/HEAD")).unwrap();
    assert_eq!(head.trim(), "ref: refs/heads/main");

    // A read-only role writes nothing, not even in git.
    let reader = provider_profile(
        &data,
        std::slice::from_ref(&repo),
        std::slice::from_ref(&worktrees),
        &[],
        &[],
        &[],
    )
    .unwrap();
    let denied = run(&reader, &worktree, &["branch", "reader-branch"]).unwrap();
    assert!(!denied.status.success());
    let log = run(&reader, &worktree, &["log", "--oneline"]).unwrap();
    assert!(
        log.status.success(),
        "{}",
        String::from_utf8_lossy(&log.stderr)
    );
    assert!(String::from_utf8_lossy(&log.stdout).contains("agent"));
}
