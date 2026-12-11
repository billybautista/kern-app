//! The user's login-shell `PATH` for a daemon launched from the Dock.
//!
//! An app opened from the Dock inherits launchd's bare `PATH`
//! (`/usr/bin:/bin:/usr/sbin:/sbin`), so the CLIs the user installed with
//! npm, Homebrew or `~/.local/bin` are "not found" for agents and commands.
//! At startup `kernd` asks the user's login shell for its `PATH` once, merges
//! it with its own and re-executes itself with the result, so every child
//! process (agents, setup, terminals, git) inherits it. Re-executing avoids
//! `std::env::set_var`, which is `unsafe` in edition 2024.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Set on the re-executed daemon; its value says where the `PATH` came from.
pub const MARKER: &str = "KERND_LOGIN_PATH";

/// How long the login shell may take to print its `PATH`.
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(3);

/// launchd's own `PATH`: never ahead of the login shell's folders.
const SYSTEM_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

const START: &str = "__KERN_PATH_START__";
const END: &str = "__KERN_PATH_END__";

/// Where the merged `PATH` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSource {
    /// The login shell answered.
    Shell,
    /// The shell failed or timed out: only well-known folders were added.
    Fallback,
    /// Nothing was missing from the inherited `PATH`.
    Unchanged,
}

impl PathSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Fallback => "fallback",
            Self::Unchanged => "unchanged",
        }
    }
}

/// Re-executes the daemon with the login-shell `PATH` when it lacks folders
/// from it. Returns without doing anything once the marker is set, when
/// nothing changes, or when re-executing fails (the daemon goes on with the
/// `PATH` it has).
#[cfg(unix)]
pub fn adopt_login_path() {
    use std::os::unix::process::CommandExt;

    if std::env::var_os(MARKER).is_some() {
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let shell = std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .map_or_else(|| PathBuf::from("/bin/zsh"), PathBuf::from);
    let login = read_login_path(&shell, SHELL_TIMEOUT);
    let extra = home.as_deref().map(well_known_dirs).unwrap_or_default();
    let merged = merge_paths(login.as_deref(), &current, &extra);
    let source = if merged == current {
        PathSource::Unchanged
    } else if login.is_some() {
        PathSource::Shell
    } else {
        PathSource::Fallback
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args = std::env::args_os();
    let arg0 = args.next().unwrap_or_else(|| exe.clone().into_os_string());
    // On success `exec` does not return; on failure the daemon keeps going.
    let _error = Command::new(&exe)
        .arg0(arg0)
        .args(args)
        .env("PATH", &merged)
        .env(MARKER, source.as_str())
        .exec();
}

#[cfg(not(unix))]
pub fn adopt_login_path() {}

/// Where the running daemon's `PATH` came from, for the startup log.
pub fn adopted_source() -> Option<String> {
    std::env::var(MARKER).ok()
}

/// Runs the login shell once and returns the `PATH` it prints, or `None`
/// when it fails, prints nothing usable or takes longer than `timeout`.
pub fn read_login_path(shell: &Path, timeout: Duration) -> Option<String> {
    let mut child = Command::new(shell)
        .arg("-ilc")
        .arg(print_path_command(shell))
        // From launchd's PATH, so the answer holds only what the user's own
        // startup files add, never the folders of whoever launched kernd.
        .env("PATH", SYSTEM_DIRS.join(":"))
        .env_remove("KERND_TOKEN")
        .env_remove(MARKER)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    // A process the shell's startup files leave in the background may keep
    // the pipe open, so the reader answers as soon as the end marker shows
    // up instead of waiting for end of file.
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    seen.extend_from_slice(&chunk[..read]);
                    if parse_shell_output(&String::from_utf8_lossy(&seen)).is_some() {
                        break;
                    }
                }
            }
        }
        let _sent = tx.send(String::from_utf8_lossy(&seen).into_owned());
    });
    let output = rx.recv_timeout(timeout).ok();
    // Only the shell this function launched is stopped, by its own handle.
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _killed = child.kill();
    }
    let _status = child.wait();
    output.as_deref().and_then(parse_shell_output)
}

/// The command that makes `shell` print its `PATH` between markers, so text
/// its startup files print around it is ignored.
fn print_path_command(shell: &Path) -> String {
    let is_fish = shell
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name == "fish");
    if is_fish {
        format!("printf '%s%s%s' '{START}' (string join : $PATH) '{END}'")
    } else {
        format!("printf '%s%s%s' '{START}' \"$PATH\" '{END}'")
    }
}

/// The `PATH` between the last pair of markers, if it is not empty.
pub fn parse_shell_output(output: &str) -> Option<String> {
    let start = output.rfind(START)? + START.len();
    let rest = &output[start..];
    let end = rest.find(END)?;
    let path = rest[..end].trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// Folders where the usual installers put CLIs, under `home` or system-wide.
pub fn well_known_dirs(home: &Path) -> Vec<PathBuf> {
    let system = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"]
        .into_iter()
        .map(PathBuf::from);
    let user = [
        ".local/bin",
        ".cargo/bin",
        ".bun/bin",
        ".volta/bin",
        ".deno/bin",
        ".npm-global/bin",
        "Library/pnpm",
        ".local/share/mise/shims",
        ".asdf/shims",
    ]
    .into_iter()
    .map(|dir| home.join(dir));
    system.chain(user).collect()
}

/// The `PATH` the daemon runs with:
/// 1. folders of `current` the login shell does not have, other than the
///    system ones (whoever launched the daemon put them there on purpose,
///    like a test's fake binaries);
/// 2. the login shell's `PATH`, in its order;
/// 3. the rest of `current`;
/// 4. the folders of `extra` that exist.
///
/// Repeated, empty and relative folders are dropped.
pub fn merge_paths(login: Option<&str>, current: &OsStr, extra: &[PathBuf]) -> OsString {
    let login: Vec<PathBuf> = login
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    let current: Vec<PathBuf> = std::env::split_paths(current).collect();
    let launcher_only = current.iter().filter(|dir| {
        !login.contains(dir)
            && !SYSTEM_DIRS
                .iter()
                .any(|system| dir.as_path() == Path::new(system))
    });
    let ordered = launcher_only
        .chain(login.iter())
        .chain(current.iter())
        .cloned()
        .chain(extra.iter().filter(|dir| dir.is_dir()).cloned());
    let mut seen: Vec<PathBuf> = Vec::new();
    for dir in ordered {
        if dir.as_os_str().is_empty() || dir.is_relative() || seen.contains(&dir) {
            continue;
        }
        seen.push(dir);
    }
    std::env::join_paths(seen).unwrap_or_else(|_| current_os(&current))
}

fn current_os(current: &[PathBuf]) -> OsString {
    std::env::join_paths(current).unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    use super::*;

    fn write_shell(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-shell");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn parse_takes_the_path_between_the_last_markers() {
        let output = format!(
            "Welcome!\n{START}/decoy{END}\nmotd {START}/opt/homebrew/bin:/usr/bin{END}trailing"
        );
        assert_eq!(
            parse_shell_output(&output).as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
    }

    #[test]
    fn parse_refuses_missing_or_empty_paths() {
        assert_eq!(parse_shell_output("no markers here"), None);
        assert_eq!(parse_shell_output(&format!("{START}/usr/bin")), None);
        assert_eq!(parse_shell_output(&format!("{START}  {END}")), None);
    }

    #[test]
    fn merge_puts_the_login_path_first_and_keeps_launcher_folders_ahead() {
        let tmp = tempfile::tempdir().unwrap();
        let existing = tmp.path().join("bin");
        std::fs::create_dir(&existing).unwrap();
        let missing = tmp.path().join("nope");
        let merged = merge_paths(
            Some("/opt/homebrew/bin:/usr/bin:/bin"),
            OsStr::new("/test/fakes:/usr/bin:/bin:/usr/sbin"),
            &[existing.clone(), missing, PathBuf::from("/usr/bin")],
        );
        let expected = format!(
            "/test/fakes:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:{}",
            existing.display()
        );
        assert_eq!(merged, OsString::from(expected));
    }

    #[test]
    fn merge_drops_empty_relative_and_repeated_folders() {
        let merged = merge_paths(Some("/a::relative:/a:/b"), OsStr::new("/b:/a"), &[]);
        assert_eq!(merged, OsString::from("/a:/b"));
    }

    #[test]
    fn merge_without_a_shell_answer_adds_only_existing_extra_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let merged = merge_paths(None, OsStr::new("/usr/bin:/bin"), &[tmp.path().into()]);
        assert_eq!(
            merged,
            OsString::from(format!("/usr/bin:/bin:{}", tmp.path().display()))
        );
    }

    #[test]
    fn merge_is_unchanged_when_nothing_is_missing() {
        let merged = merge_paths(Some("/usr/bin:/bin"), OsStr::new("/usr/bin:/bin"), &[]);
        assert_eq!(merged, OsString::from("/usr/bin:/bin"));
    }

    #[test]
    fn well_known_dirs_cover_homebrew_and_user_bins() {
        let dirs = well_known_dirs(Path::new("/Users/dev"));
        assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
        assert!(dirs.contains(&PathBuf::from("/Users/dev/.local/bin")));
        assert!(dirs.contains(&PathBuf::from("/Users/dev/.npm-global/bin")));
    }

    #[test]
    fn read_login_path_runs_the_shell_command_and_ignores_noise() {
        let tmp = tempfile::tempdir().unwrap();
        // A shell that prints a banner and then runs the `-c` command with a
        // known PATH.
        let shell = write_shell(
            tmp.path(),
            "echo 'banner from rc'\nPATH=/from/login:/usr/bin\nexport PATH\nshift\nexec /bin/sh -c \"$1\"",
        );
        assert_eq!(
            read_login_path(&shell, Duration::from_secs(5)).as_deref(),
            Some("/from/login:/usr/bin")
        );
    }

    #[test]
    fn read_login_path_starts_the_shell_from_the_system_path() {
        let tmp = tempfile::tempdir().unwrap();
        // A shell whose startup files only prepend, like most do.
        let shell = write_shell(
            tmp.path(),
            "PATH=/from/rc:$PATH\nexport PATH\nexec /bin/sh -c \"$2\"",
        );
        assert_eq!(
            read_login_path(&shell, Duration::from_secs(5)).as_deref(),
            Some("/from/rc:/usr/bin:/bin:/usr/sbin:/sbin")
        );
    }

    #[test]
    fn read_login_path_answers_before_a_background_process_closes_the_pipe() {
        let tmp = tempfile::tempdir().unwrap();
        let shell = write_shell(
            tmp.path(),
            "PATH=/from/login:/usr/bin\nexport PATH\n/bin/sh -c \"$2\"\nexec sleep 30",
        );
        let started = Instant::now();
        assert_eq!(
            read_login_path(&shell, Duration::from_secs(10)).as_deref(),
            Some("/from/login:/usr/bin")
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn read_login_path_gives_up_after_the_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let shell = write_shell(tmp.path(), "exec sleep 30");
        let started = Instant::now();
        assert_eq!(read_login_path(&shell, Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn read_login_path_is_none_for_a_missing_or_failing_shell() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            read_login_path(&tmp.path().join("no-shell"), Duration::from_secs(1)),
            None
        );
        let shell = write_shell(tmp.path(), "exit 1");
        assert_eq!(read_login_path(&shell, Duration::from_secs(5)), None);
    }

    #[test]
    fn fish_gets_a_command_that_joins_its_path_list() {
        assert!(print_path_command(Path::new("/opt/homebrew/bin/fish")).contains("string join"));
        assert!(print_path_command(Path::new("/bin/zsh")).contains("\"$PATH\""));
    }
}
