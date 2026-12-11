//! Outer macOS confinement for provider processes and delegated shell commands.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

// Match secret filenames independently of the repositories' configured env paths.
const SECRET_PATHS: &str = r#"(deny file-read* file-map-executable file-write* (regex #"/(\.env($|[./])|[^/]+\.test\.env($|[./]))"))"#;

const GIT_WRITES: &str = r#"(deny file-write* (regex #"/\.git($|/)"))"#;

/// Logins other tools keep in the home directory. Neither agents nor the code
/// they write need them. `.npmrc` and Docker's config stay readable because
/// package managers and test containers fail when they cannot open them.
const HOME_CREDENTIALS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    "Library/Keychains",
    ".config/gh",
    ".config/gcloud",
    ".azure",
    ".kube",
    ".netrc",
    ".git-credentials",
];

/// Logins git and the GitHub CLI need to fetch, push and open pull requests.
/// Agents use git like a developer does, so these stay readable to them. The
/// login keychain holds the tokens of `gh` and of git's `osxkeychain` helper.
const GIT_LOGINS: &[&str] = &[".ssh", ".config/gh"];

/// The files of a checkout's own `.git` that belong to the user's checkout and
/// not to the repository: its branch, its index and an operation in progress.
/// Worktrees keep theirs under `.git/worktrees/`, so agents never need these.
const CHECKOUT_GIT_STATE: &str = r"/\.git/([A-Z_]*HEAD|index|MERGE_MSG|MERGE_MODE|AUTO_MERGE|SQUASH_MSG|COMMIT_EDITMSG|logs/HEAD|(rebase-merge|rebase-apply|sequencer)(/.*)?)(\.lock)?$";

/// Secret files that are not called `.env`. Only the user's checkouts can hold
/// untracked ones: a worktree has only what git tracks, test fixtures included.
const CHECKOUT_SECRET_FILES: &str =
    r#"/(credentials\.json|master\.key|secrets?\.ya?ml|[^/]+\.(pem|key|p12|pfx))$"#;

fn deny_home_credentials(policy: &mut String, action: &str) -> io::Result<()> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    for private in HOME_CREDENTIALS {
        path_rule(policy, action, "subpath", &home.join(private))?;
    }
    Ok(())
}

/// Lets the agent read the logins git and `gh` use.
fn allow_git_logins(policy: &mut String) -> io::Result<()> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    for login in GIT_LOGINS {
        path_rule(policy, "allow file-read*", "subpath", &home.join(login))?;
    }
    let home = home.canonicalize().unwrap_or(home);
    let keychains = home.join("Library/Keychains");
    path_rule(policy, "allow file-read*", "literal", &keychains)?;
    let keychains = path_filter("subpath", &keychains)?;
    let _ = writeln!(
        policy,
        "(allow file-read* (require-all {keychains} (regex #\"/login\\.keychain-db$\")))"
    );
    Ok(())
}

/// Lets a session that writes use git in its repositories: commits, branches,
/// fetches and merges write the shared `.git` of each checkout. The checkout's
/// own branch, index and operations in progress stay closed, so the user's
/// checkout never moves.
fn allow_repository_git(policy: &mut String, checkout_roots: &[PathBuf]) -> io::Result<()> {
    for root in checkout_roots {
        let git = root.join(".git");
        if !git.is_dir() {
            continue;
        }
        path_rule(policy, "allow file-write*", "subpath", &git)?;
        let mut roots = vec![root.clone()];
        if let Ok(canonical) = root.canonicalize()
            && &canonical != root
        {
            roots.push(canonical);
        }
        for root in roots {
            let filter = path_filter("subpath", &root)?;
            let _ = writeln!(
                policy,
                "(deny file-write* (require-all {filter} (regex #\"^{}{CHECKOUT_GIT_STATE}\")))",
                regex_literal(&root)?
            );
        }
    }
    Ok(())
}

/// Escapes a path for a sandbox regular expression.
fn regex_literal(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .filter(|text| !text.chars().any(|c| c.is_control() || c == '"'))
        .ok_or_else(|| io::Error::other("invalid sandbox path"))?;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.^$*+?()[]{}|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    Ok(out)
}

fn deny_checkout_secrets(policy: &mut String, checkout_roots: &[PathBuf]) -> io::Result<()> {
    for root in checkout_roots {
        // The sandbox matches resolved paths, so a root behind a symlink
        // (`/var` on macOS) needs its canonical form too.
        let canonical = root.canonicalize().ok().filter(|path| path != root);
        for root in std::iter::once(root).chain(canonical.as_ref()) {
            let filter = path_filter("subpath", root)?;
            let _ = writeln!(
                policy,
                "(deny file-read* (require-all {filter} (regex #\"{CHECKOUT_SECRET_FILES}\")))"
            );
        }
    }
    Ok(())
}
const DYLD_SUPPORT: &str = "/System/Library/Sandbox/Profiles/dyld-support.sb";

fn path_filter(kind: &str, path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other("invalid sandbox path"))?;
    Ok(format!("({kind} {text:?})"))
}

fn path_rule(policy: &mut String, action: &str, kind: &str, path: &Path) -> io::Result<()> {
    let filter = path_filter(kind, path)?;
    let _ = writeln!(policy, "({action} {filter})");
    if let Ok(canonical) = path.canonicalize()
        && canonical != path
    {
        let _ = writeln!(policy, "({action} {})", path_filter(kind, &canonical)?);
    }
    Ok(())
}

/// Lets a process resolve `path` when it lives inside the denied `root`.
/// `realpath` looks at every parent, and only their metadata is needed.
fn allow_parents(policy: &mut String, root: &Path, path: &Path) -> io::Result<()> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    for parent in path
        .ancestors()
        .skip(1)
        .take_while(|parent| parent.starts_with(&root))
    {
        path_rule(policy, "allow file-read-metadata", "literal", parent)?;
    }
    Ok(())
}

fn is_strictly_inside(path: &Path, root: &Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    path != root && path.starts_with(root)
}

const ANTIGRAVITY_LOCAL_SERVER: &str = r#"(allow network-bind network-inbound (local ip "localhost:*"))
(allow network-outbound (remote ip "localhost:*"))
"#;

/// The CLI whose own login and state a session needs, besides the shared rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliState {
    Claude,
    Cursor,
    Antigravity,
}

/// Adds to a [`provider_profile`] the login and state files of one CLI.
///
/// Both keep their login in the macOS login keychain. Only that keychain and the
/// files Security creates next to it to replace it are opened.
pub fn with_cli_state(profile: &str, cli: CliState) -> io::Result<String> {
    let mut policy = format!("{profile}\n");
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(policy);
    };
    let home = home.canonicalize().unwrap_or(home);
    let keychains = home.join("Library/Keychains");
    path_rule(&mut policy, "allow file-read*", "literal", &keychains)?;
    let mut state = vec![
        (keychains.clone(), r"/login\.keychain-db(\.sb-[^/]+)?$"),
        (keychains, r"/\.fl[0-9A-Fa-f]+$"),
    ];
    if cli == CliState::Claude {
        // Claude replaces `~/.claude.json` through sibling lock, backup and temporary files.
        state.push((home.clone(), r"/\.claude\.json(\.[^/]+)?$"));
        use std::os::unix::fs::MetadataExt;
        if let Ok(owner) = home.metadata() {
            path_rule(
                &mut policy,
                "allow file-read* file-write*",
                "subpath",
                &PathBuf::from(format!("/private/tmp/claude-{}", owner.uid())),
            )?;
        }
    }
    if cli == CliState::Antigravity {
        // Login, settings and conversations of `agy`.
        path_rule(
            &mut policy,
            "allow file-read* file-write*",
            "subpath",
            &home.join(".gemini"),
        )?;
        // `agy` talks to a language server of its own on a free localhost
        // port, so it must listen there and connect to it. The port is not
        // known in advance, so localhost opens for these sessions only; kernd
        // still asks for a token the agents never get.
        policy.push_str(ANTIGRAVITY_LOCAL_SERVER);
    }
    for (directory, name) in state {
        let directory = path_filter("subpath", &directory)?;
        let _ = writeln!(
            policy,
            "(allow file-read* file-write* (require-all {directory} (regex #\"{name}\")))"
        );
    }
    Ok(policy)
}

/// `readable_roots` reopen directories inside `data_dir`, such as the working
/// directory of a chat without a repository. Other paths are already readable.
pub fn provider_profile(
    data_dir: &Path,
    checkout_roots: &[PathBuf],
    worktree_roots: &[PathBuf],
    env_files: &[PathBuf],
    readable_roots: &[PathBuf],
    writable_roots: &[PathBuf],
) -> io::Result<String> {
    let mut policy = "(version 1)\n(allow default)\n(deny file-write*)\n".to_owned();
    policy.push_str("(allow file-write* (literal \"/dev/null\"))\n");
    path_rule(
        &mut policy,
        "allow file-write*",
        "subpath",
        &std::env::temp_dir(),
    )?;
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        // The CLI records its session history and refreshes its own login here.
        for state in [
            ".codex",
            ".claude",
            ".cursor",
            "Library/Caches/com.openai.codex",
        ] {
            path_rule(
                &mut policy,
                "allow file-write*",
                "subpath",
                &home.join(state),
            )?;
        }
    }
    deny_home_credentials(&mut policy, "deny file-read* file-write*")?;
    allow_git_logins(&mut policy)?;
    policy.push_str(
        r#"(deny network-inbound)
        (deny network-outbound (remote ip "localhost:*"))"#,
    );
    policy.push('\n');
    for root in checkout_roots.iter().chain(worktree_roots) {
        path_rule(&mut policy, "deny file-write*", "subpath", root)?;
    }
    path_rule(
        &mut policy,
        "deny file-read* file-write*",
        "subpath",
        data_dir,
    )?;
    // Deny the data directory by default. A session may use its own QA/chat
    // directory without access to the database, logs or other sessions' files.
    for root in readable_roots
        .iter()
        .filter(|root| is_strictly_inside(root, data_dir))
    {
        path_rule(&mut policy, "allow file-read*", "subpath", root)?;
        allow_parents(&mut policy, data_dir, root)?;
    }
    for root in writable_roots {
        path_rule(&mut policy, "allow file-read* file-write*", "subpath", root)?;
        allow_parents(&mut policy, data_dir, root)?;
    }
    for path in env_files {
        path_rule(&mut policy, "deny file-read* file-write*", "literal", path)?;
    }
    deny_checkout_secrets(&mut policy, checkout_roots)?;
    policy.push_str(SECRET_PATHS);
    policy.push_str(GIT_WRITES);
    policy.push('\n');
    if !writable_roots.is_empty() {
        allow_repository_git(&mut policy, checkout_roots)?;
    }
    Ok(policy)
}

/// Checks, services and browser suites run code the agents wrote, outside the
/// provider sandbox. They may write their worktrees and reach the network, but
/// not read secrets, Kern's data or write the user's checkouts.
pub fn verification_profile(
    data_dir: &Path,
    evidence: &Path,
    checkout_roots: &[PathBuf],
    worktree_roots: &[PathBuf],
    env_files: &[PathBuf],
) -> io::Result<String> {
    let mut policy = "(version 1)\n(allow default)\n".to_owned();
    path_rule(
        &mut policy,
        "deny file-read* file-write*",
        "subpath",
        data_dir,
    )?;
    for path in [
        data_dir.join("tools"),
        data_dir.join("browsers"),
        data_dir.join("browser"),
    ] {
        path_rule(&mut policy, "allow file-read*", "subpath", &path)?;
        allow_parents(&mut policy, data_dir, &path)?;
    }
    // Before the worktrees, which may live inside a checkout.
    for root in checkout_roots {
        path_rule(&mut policy, "deny file-write*", "subpath", root)?;
    }
    for root in worktree_roots
        .iter()
        .map(PathBuf::as_path)
        .chain([evidence])
    {
        path_rule(&mut policy, "allow file-read* file-write*", "subpath", root)?;
        allow_parents(&mut policy, data_dir, root)?;
    }
    deny_home_credentials(&mut policy, "deny file-read* file-write*")?;
    for path in env_files {
        path_rule(&mut policy, "deny file-read* file-write*", "literal", path)?;
    }
    deny_checkout_secrets(&mut policy, checkout_roots)?;
    policy.push_str(SECRET_PATHS);
    Ok(policy)
}

/// QA-generated code runs after the provider has exited, in a separate profile.
pub fn qa_test_profile(
    data_dir: &Path,
    writable: &Path,
    tests: &Path,
    env_files: &[PathBuf],
    ports: &[u16],
) -> io::Result<String> {
    let mut policy = "(version 1)\n(allow default)\n(deny file-write* network*)\n".to_owned();
    path_rule(&mut policy, "deny file-read*", "subpath", data_dir)?;
    for path in [
        data_dir.join("browsers"),
        data_dir.join("browser"),
        tests.to_owned(),
    ] {
        path_rule(&mut policy, "allow file-read*", "subpath", &path)?;
        allow_parents(&mut policy, data_dir, &path)?;
    }
    path_rule(
        &mut policy,
        "allow file-read* file-write*",
        "subpath",
        writable,
    )?;
    allow_parents(&mut policy, data_dir, writable)?;
    path_rule(
        &mut policy,
        "allow file-write*",
        "literal",
        Path::new("/dev/null"),
    )?;
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for private in [".codex", ".claude", ".cursor"] {
            path_rule(
                &mut policy,
                "deny file-read*",
                "subpath",
                &home.join(private),
            )?;
        }
    }
    deny_home_credentials(&mut policy, "deny file-read*")?;
    for path in env_files {
        path_rule(&mut policy, "deny file-read*", "literal", path)?;
    }
    for port in ports {
        let _ = writeln!(
            policy,
            "(allow network-outbound (remote tcp \"localhost:{port}\"))"
        );
    }
    policy.push_str(SECRET_PATHS);
    Ok(policy)
}

/// A one-shot user decision can authorize external setup destinations.
pub fn approved_setup_profile(data_dir: &Path, worktrees: &Path, cwd: &Path) -> io::Result<String> {
    let mut policy = "(version 1)\n(allow default)\n".to_owned();
    path_rule(
        &mut policy,
        "deny file-read* file-write*",
        "subpath",
        data_dir,
    )?;
    path_rule(&mut policy, "deny file-write*", "subpath", worktrees)?;
    path_rule(&mut policy, "allow file-read* file-write*", "subpath", cwd)?;
    allow_parents(&mut policy, data_dir, cwd)?;
    policy.push_str(SECRET_PATHS);
    Ok(policy)
}

/// Toolchain directories outside the worktree that a command may read.
const TOOL_PATHS: &[&str] = &[
    ".bun/bin",
    ".cache/node/corepack",
    ".local/bin",
    ".local/share/mise/installs",
    ".local/share/uv",
    ".nvm/versions/node",
    ".pyenv/versions",
    ".volta/tools",
    "Library/pnpm",
    "go/pkg/mod",
];

/// Where macOS records the developer directory the user selected. Only root writes it.
const XCODE_SELECT_LINK: &str = "/private/var/db/xcode_select_link";

/// The selected Xcode when it has another name or place than `/Applications/Xcode.app`,
/// such as a beta. Anything that is not an app bundle stays closed.
fn selected_xcode(link: &Path) -> Option<PathBuf> {
    let developer = std::fs::read_link(link).ok()?;
    if !developer.is_absolute() || !developer.ends_with("Contents/Developer") {
        return None;
    }
    developer
        .ancestors()
        .nth(2)
        .filter(|bundle| bundle.extension().is_some_and(|name| name == "app"))
        .map(Path::to_owned)
}

fn tool_home(variable: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(default)))
}

pub fn rustup_home() -> Option<PathBuf> {
    tool_home("RUSTUP_HOME", ".rustup")
}

fn cargo_home() -> Option<PathBuf> {
    tool_home("CARGO_HOME", ".cargo")
}

/// Points the toolchains at the real installations when `HOME` is `scratch`.
///
/// Cargo gets its own home with writable locks. The downloaded crates are links
/// to the user's cache, which the profile keeps read-only, and the registry
/// credentials stay out.
pub fn toolchain_env(scratch: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    let mut set = |name: &str, path: &Path| {
        env.insert(name.to_owned(), path.to_string_lossy().into_owned());
    };
    if let Some(rustup) = rustup_home().filter(|path| path.is_dir()) {
        set("RUSTUP_HOME", &rustup);
    }
    if let Some(real) = cargo_home().filter(|path| path.is_dir()) {
        let private = scratch.join("cargo-home");
        std::fs::create_dir_all(&private)?;
        for name in ["registry", "git", "config.toml", "config"] {
            let link = private.join(name);
            if real.join(name).exists() && link.symlink_metadata().is_err() {
                std::os::unix::fs::symlink(real.join(name), link)?;
            }
        }
        set("CARGO_HOME", &private);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for (name, path) in [
            ("COREPACK_HOME", ".cache/node/corepack"),
            ("GOMODCACHE", "go/pkg/mod"),
        ] {
            let path = home.join(path);
            if path.is_dir() {
                set(name, &path);
            }
        }
    }
    Ok(env)
}

#[derive(Debug, Clone, Copy)]
pub enum ShellResource {
    Restricted,
    /// What a local test needs and an agent's sandbox blocks: a terminal, ports
    /// on this machine and temporary keychains. No access to other hosts.
    LocalTest,
    Database {
        port: u16,
        local_only: bool,
    },
    Download,
}

/// Denies everything except the toolchains, `readable` and `writable`.
/// A root that lives inside a protected directory stays open.
pub fn shell_profile(
    writable: &[&Path],
    readable: &[&Path],
    protected_paths: &[PathBuf],
    resource: ShellResource,
) -> io::Result<String> {
    const READ: &str = "allow file-read* file-map-executable file-test-existence";
    const WRITE: &str = "allow file-read* file-map-executable file-test-existence file-write*";
    const DENY: &str = "deny file-read* file-map-executable file-write*";
    let mut policy = "(version 1)\n(deny default)\n".to_owned();
    // macOS ships the bootstrap rules for the dyld shared cache with the OS.
    // Older releases load it from the standard system paths below.
    if Path::new(DYLD_SUPPORT).is_file() {
        let _ = writeln!(policy, "(import \"{DYLD_SUPPORT}\")");
    }
    policy.push_str(
        "(allow process-fork process-exec sysctl-read)\n\
        (allow signal process-info* (target same-sandbox))\n\
        (allow ipc-posix-sem)\n\
        (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\"))\n\
        (allow file-read-metadata)\n\
        (allow file-read* file-map-executable file-test-existence \
        (subpath \"/System/Library\") (subpath \"/private/var/db/dyld\") (subpath \"/usr\") \
        (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/opt/homebrew\") \
        (subpath \"/Library/Apple/System/Library\") \
        (subpath \"/Library/Developer\") (subpath \"/Applications/Xcode.app\") \
        (subpath \"/Library/Frameworks\"))\n\
        (allow file-read* (literal \"/\") \
        (literal \"/private/etc/hosts\") (literal \"/private/etc/resolv.conf\") \
        (literal \"/private/etc/localtime\") (literal \"/private/etc/passwd\") \
        (subpath \"/private/etc/ssl\") (subpath \"/private/var/db/timezone\") \
        (subpath \"/private/var/select\") (literal \"/private/var/db/xcode_select_link\") \
        (literal \"/Library/Preferences/com.apple.dt.Xcode.plist\") \
        (literal \"/dev/urandom\") (literal \"/dev/random\"))\n\
        (allow file-read* file-write* (literal \"/dev/null\") (literal \"/dev/zero\"))\n",
    );
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for tool_path in TOOL_PATHS {
            path_rule(&mut policy, READ, "subpath", &home.join(tool_path))?;
        }
    }
    if let Some(xcode) = selected_xcode(Path::new(XCODE_SELECT_LINK)) {
        path_rule(&mut policy, READ, "subpath", &xcode)?;
    }
    if let Some(rustup) = rustup_home() {
        path_rule(&mut policy, READ, "subpath", &rustup)?;
    }
    if let Some(cargo) = cargo_home() {
        for name in ["bin", "registry", "git", "config.toml", "config"] {
            path_rule(&mut policy, READ, "subpath", &cargo.join(name))?;
        }
    }
    for path in protected_paths {
        path_rule(&mut policy, DENY, "subpath", path)?;
    }
    for (action, roots) in [(READ, readable), (WRITE, writable)] {
        for root in roots {
            path_rule(&mut policy, action, "subpath", root)?;
            for protected in protected_paths {
                allow_parents(&mut policy, protected, root)?;
            }
        }
    }
    for path in protected_paths.iter().filter(|path| {
        !writable
            .iter()
            .chain(readable)
            .any(|root| is_strictly_inside(root, path))
    }) {
        path_rule(&mut policy, DENY, "subpath", path)?;
    }
    policy.push_str(SECRET_PATHS);
    policy.push('\n');
    policy.push_str(GIT_WRITES);
    policy.push('\n');
    match resource {
        ShellResource::LocalTest => {
            policy.push_str(
                r#"(allow pseudo-tty)
                (allow file-read* file-write* file-ioctl (regex #"^/dev/(ptmx|ttys[0-9]+|tty)$"))
                (allow network-bind network-inbound (local ip "localhost:*"))
                (allow network-outbound (remote ip "localhost:*"))
                (allow mach-lookup (global-name "com.apple.SecurityServer"))"#,
            );
            policy.push('\n');
            for root in writable {
                path_rule(
                    &mut policy,
                    "allow network-bind network-inbound network-outbound",
                    "subpath",
                    root,
                )?;
            }
        }
        ShellResource::Restricted => {}
        ShellResource::Database { port, local_only } => {
            // Seatbelt accepts only localhost and wildcard hosts in this filter.
            let host = if local_only { "localhost" } else { "*" };
            let _ = writeln!(
                policy,
                "(allow network-outbound (remote tcp \"{host}:{port}\"))"
            );
            policy.push_str(
                r#"(allow mach-lookup (global-name "com.apple.mDNSResponder"))
                (allow network-outbound (literal "/private/var/run/mDNSResponder"))"#,
            );
        }
        // Certificate checks go through the system trust service.
        ShellResource::Download => policy.push_str(
            r#"(allow network-outbound (remote tcp "*:443"))
               (allow network-outbound (literal "/private/var/run/mDNSResponder"))
               (allow file-read* (subpath "/Library/Keychains"))
               (allow mach-lookup (global-name "com.apple.mDNSResponder")
                 (global-name "com.apple.SecurityServer")
                 (global-name "com.apple.SystemConfiguration.configd")
                 (global-name "com.apple.trustd")
                 (global-name "com.apple.trustd.agent"))"#,
        ),
    }
    Ok(policy)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_a_selected_app_bundle_opens_besides_the_default_xcode() {
        let dir = tempfile::tempdir().unwrap();
        for (index, (target, expected)) in [
            (
                "/Applications/Xcode_26.6.app/Contents/Developer",
                Some("/Applications/Xcode_26.6.app"),
            ),
            ("/Library/Developer/CommandLineTools", None),
            ("/Users/someone/Contents/Developer", None),
            ("Xcode.app/Contents/Developer", None),
            ("/", None),
        ]
        .into_iter()
        .enumerate()
        {
            let link = dir.path().join(index.to_string());
            std::os::unix::fs::symlink(target, &link).unwrap();
            assert_eq!(
                selected_xcode(&link),
                expected.map(PathBuf::from),
                "{target}"
            );
        }
        assert_eq!(selected_xcode(&dir.path().join("missing")), None);
    }

    /// A writer that is told to work in its worktree must not be able to write
    /// to the user's checkout, not even through an absolute path in a shell
    /// command that nothing asks about.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_shell_in_a_worktree_cannot_write_to_the_checkout() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let checkout = root.path().join("checkout");
        let worktrees = root.path().join("worktrees");
        let worktree = worktrees.join("ws/F-1/app");
        for dir in [&data, &checkout, &worktree] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let profile = provider_profile(
            &data,
            std::slice::from_ref(&checkout),
            std::slice::from_ref(&worktrees),
            &[],
            std::slice::from_ref(&worktree),
            std::slice::from_ref(&worktree),
        )
        .unwrap();
        let write = |target: &Path| {
            std::process::Command::new(SANDBOX_EXEC)
                .arg("-p")
                .arg(&profile)
                .arg("/bin/sh")
                .arg("-c")
                .arg(format!("echo x > '{}'", target.join("f.txt").display()))
                .current_dir(&worktree)
                .status()
                .unwrap()
                .success()
        };
        assert!(write(&worktree), "the worktree must stay writable");
        assert!(!write(&checkout), "the checkout must not be writable");
        assert!(!checkout.join("f.txt").exists());
    }

    /// Antigravity starts a language server on a free localhost port and
    /// connects to it; other CLIs keep localhost closed.
    #[cfg(target_os = "macos")]
    #[test]
    fn only_antigravity_may_listen_on_localhost() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let worktree = root.path().join("worktrees/ws/F-1/app");
        for dir in [&data, &worktree] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let profile = provider_profile(
            &data,
            &[],
            &[root.path().join("worktrees")],
            &[],
            std::slice::from_ref(&worktree),
            std::slice::from_ref(&worktree),
        )
        .unwrap();
        let serves = |policy: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .arg("-p")
                .arg(policy)
                .arg("/usr/bin/perl")
                .arg("-MIO::Socket::INET")
                .arg("-e")
                .arg(
                    "$s = IO::Socket::INET->new(Listen => 1, LocalAddr => '127.0.0.1', LocalPort => 0) or exit 1; \
                     IO::Socket::INET->new(PeerAddr => '127.0.0.1', PeerPort => $s->sockport) or exit 2; exit 0",
                )
                .current_dir(&worktree)
                .status()
                .unwrap()
                .success()
        };
        assert!(!serves(&profile), "localhost stays closed by default");
        assert!(!serves(
            &with_cli_state(&profile, CliState::Claude).unwrap()
        ));
        assert!(serves(
            &with_cli_state(&profile, CliState::Antigravity).unwrap()
        ));
    }
}
