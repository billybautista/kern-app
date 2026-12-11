//! Shared passive provider status checks, version normalization, binary lookup
//! and normalized error classification.
//!
//! Raw stdout/stderr from `--version` and login status commands is classified
//! strictly in memory and discarded immediately so no account identity (email,
//! user name, organization, plan or account id) can ever be stored, logged or
//! forwarded.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::contract::{AuthState, ProviderStatus, ProviderStatusNote};
use crate::error::{AgentError, ErrorClass};
use crate::supervisor::{ProcessSupervisor, SpawnSpec};

/// Default timeout applied to passive `--version` and login status checks.
pub const DEFAULT_STATUS_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves a binary name on `PATH` or verifies an explicit path exists as a file.
pub fn resolve_binary_path(binary: &Path) -> Option<PathBuf> {
    resolve_binary_path_in(binary, &std::env::var_os("PATH")?)
}

/// Like [`resolve_binary_path`], searching the folders of `path_var` instead
/// of this process's `PATH`.
pub fn resolve_binary_path_in(binary: &Path, path_var: &std::ffi::OsStr) -> Option<PathBuf> {
    if binary.components().count() > 1 || binary.is_absolute() {
        return binary.is_file().then(|| binary.to_path_buf());
    }
    for dir in std::env::split_paths(path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Extracts the first version-like token matching `\d+(\.\d+)+[-+\w.]*` from
/// raw `--version` output, ensuring arbitrary CLI text can never leak through.
pub fn normalize_version(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i].is_ascii_digit() && is_version_start_boundary(bytes, i) {
            let start = i;
            let mut pos = i;

            // Leading digits `\d+`.
            while pos < len && bytes[pos].is_ascii_digit() {
                pos += 1;
            }

            // One or more `.\d+` numeric components.
            let mut dot_groups = 0usize;
            while pos + 1 < len && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
                pos += 1;
                while pos < len && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                dot_groups += 1;
            }

            if dot_groups >= 1 {
                // Optional suffix `[-+\w.]*`.
                while pos < len && is_version_suffix_byte(bytes[pos]) {
                    pos += 1;
                }

                // Reject email-like tokens such as `1.2@example.com`.
                if pos < len && bytes[pos] == b'@' {
                    i = pos + 1;
                    continue;
                }

                // Trim trailing sentence punctuation or dangling separators.
                let mut end = pos;
                while end > start && matches!(bytes[end - 1], b'.' | b'-' | b'+') {
                    end -= 1;
                }

                if end > start {
                    return Some(raw[start..end].to_owned());
                }
            }

            i = pos;
        } else {
            i += 1;
        }
    }

    None
}

fn is_version_start_boundary(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    if prev == b'v' || prev == b'V' {
        return idx == 1 || !is_word_or_email_byte(bytes[idx - 2]);
    }
    !is_word_or_email_byte(prev) && prev != b'.'
}

fn is_word_or_email_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'@'
}

fn is_version_suffix_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'_' | b'.')
}

/// Classifies the raw stdout/stderr of a passive login status check strictly
/// in memory and returns only [`AuthState`]. The raw string is never stored or logged.
pub fn classify_login_output(exit_ok: bool, raw: &str) -> AuthState {
    let trimmed = raw.trim();

    if trimmed.starts_with('{')
        && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed)
    {
        for key in ["loggedIn", "logged_in", "authenticated"] {
            if let Some(flag) = obj.get(key).and_then(Value::as_bool) {
                return if flag {
                    AuthState::Authenticated
                } else {
                    AuthState::Unauthenticated
                };
            }
        }
    }

    let lower = trimmed.to_ascii_lowercase();

    const UNAUTH_MARKERS: [&str; 13] = [
        "not logged in",
        "not authenticated",
        "not signed in",
        "unauthenticated",
        "unauthorized",
        "login required",
        "please log in",
        "please login",
        "sign in",
        "no active session",
        "logged out",
        "missing api key",
        "no api key",
    ];
    if UNAUTH_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return AuthState::Unauthenticated;
    }

    const AUTH_MARKERS: [&str; 5] = [
        "logged in",
        "authenticated",
        "active session",
        "signed in",
        "using api key",
    ];
    if exit_ok && AUTH_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return AuthState::Authenticated;
    }

    AuthState::Unknown
}

/// Runs passive `--version` and login-status checks for a CLI provider using
/// `supervisor`. Never spawns interactive sessions, MCP servers, hooks or logins,
/// and never stores or logs raw CLI output.
pub async fn run_passive_status(
    binary: &Path,
    supervisor: &ProcessSupervisor,
    version_args: &[&str],
    auth_args: &[&str],
) -> ProviderStatus {
    let Some(resolved) = resolve_binary_path(binary) else {
        return ProviderStatus {
            installed: false,
            version: None,
            authenticated: AuthState::Unknown,
            binary_path: None,
            status_note: Some(ProviderStatusNote::BinaryNotFound),
        };
    };

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/tmp"));
    let program = resolved.to_string_lossy().into_owned();

    let mut version_spec = SpawnSpec::new(program.clone(), &cwd);
    version_spec.args = version_args.iter().map(|a| (*a).to_owned()).collect();

    let (version, version_note) = match supervisor
        .run_to_output(version_spec, DEFAULT_STATUS_CHECK_TIMEOUT)
        .await
    {
        Ok(out) if out.status.success() => {
            let stdout_text = String::from_utf8_lossy(&out.stdout);
            let parsed = normalize_version(&stdout_text).or_else(|| {
                let stderr_text = String::from_utf8_lossy(&out.stderr);
                normalize_version(&stderr_text)
            });
            if parsed.is_some() {
                (parsed, None)
            } else {
                (None, Some(ProviderStatusNote::VersionCheckFailed))
            }
        }
        _ => (None, Some(ProviderStatusNote::VersionCheckFailed)),
    };

    let mut auth_spec = SpawnSpec::new(program, &cwd);
    auth_spec.args = auth_args.iter().map(|a| (*a).to_owned()).collect();

    let (authenticated, auth_note) = match supervisor
        .run_to_output(auth_spec, DEFAULT_STATUS_CHECK_TIMEOUT)
        .await
    {
        Ok(out) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let state = classify_login_output(out.status.success(), &combined);
            // Explicitly drop raw output immediately after classification.
            drop(combined);
            let note = if state == AuthState::Unknown && !out.status.success() {
                Some(ProviderStatusNote::AuthCheckFailed)
            } else {
                None
            };
            (state, note)
        }
        Err(AgentError::Timeout(_)) => (
            AuthState::Unknown,
            Some(ProviderStatusNote::AuthCheckTimedOut),
        ),
        Err(_) => (
            AuthState::Unknown,
            Some(ProviderStatusNote::AuthCheckFailed),
        ),
    };

    ProviderStatus {
        installed: true,
        version,
        authenticated,
        binary_path: Some(resolved),
        status_note: auth_note.or(version_note),
    }
}

/// Classifies provider CLI error text/codes into a normalized [`ErrorClass`]
/// and extracts an ISO-8601/RFC3339 reset timestamp when present.
pub fn classify_provider_error(
    message: &str,
    code: Option<&str>,
    explicit_reset_at: Option<String>,
) -> (ErrorClass, Option<String>) {
    let combined = match code {
        Some(c) => format!("{c} {message}").to_ascii_lowercase(),
        None => message.to_ascii_lowercase(),
    };

    if combined.contains("rate_limit")
        || combined.contains("rate limit")
        || combined.contains("too many requests")
        || combined.contains("429")
        || combined.contains("quota exceeded")
        || combined.contains("usage limit")
        || combined.contains("usagelimit")
        || combined.contains("limit reached")
        || combined.contains("resource_exhausted")
        || combined.contains("resource exhausted")
    {
        let reset = explicit_reset_at.or_else(|| extract_iso_timestamp(message));
        return (ErrorClass::RateLimit, reset);
    }

    if combined.contains("unauthenticated")
        || combined.contains("unauthorized")
        || combined.contains("not logged in")
        || combined.contains("authentication")
        || combined.contains("auth_error")
        || combined.contains("invalid api key")
        || combined.contains("login required")
        || combined.contains("expired token")
        || combined.contains("401")
    {
        return (ErrorClass::Auth, None);
    }

    if combined.contains("timed out")
        || combined.contains("timeout")
        || combined.contains("temporarily unavailable")
        || combined.contains("overloaded")
        || combined.contains("connection reset")
        || combined.contains("502")
        || combined.contains("503")
    {
        return (ErrorClass::Transient, None);
    }

    if combined.contains("command not found")
        || combined.contains("no such file")
        || combined.contains("permission denied")
    {
        return (ErrorClass::Environment, None);
    }

    (ErrorClass::Agent, explicit_reset_at)
}

/// Finds an ISO-8601 / RFC3339 timestamp like `2026-12-03T05:00:00Z` inside an error message.
pub fn extract_iso_timestamp(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    for i in 0..=bytes.len() - 20 {
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
            && (bytes[i + 10] == b'T' || bytes[i + 10] == b't')
            && bytes[i + 11..i + 13].iter().all(u8::is_ascii_digit)
            && bytes[i + 13] == b':'
            && bytes[i + 14..i + 16].iter().all(u8::is_ascii_digit)
            && bytes[i + 16] == b':'
            && bytes[i + 17..i + 19].iter().all(u8::is_ascii_digit)
        {
            let mut end = i + 19;
            if end < bytes.len() && bytes[end] == b'.' {
                end += 1;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
            }
            if end < bytes.len() && (bytes[end] == b'Z' || bytes[end] == b'z') {
                end += 1;
                return Some(text[i..end].to_owned());
            }
            if end + 6 <= bytes.len()
                && (bytes[end] == b'+' || bytes[end] == b'-')
                && bytes[end + 1..end + 3].iter().all(u8::is_ascii_digit)
                && bytes[end + 3] == b':'
                && bytes[end + 4..end + 6].iter().all(u8::is_ascii_digit)
            {
                end += 6;
                return Some(text[i..end].to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn normalize_version_extracts_clean_tokens_only() {
        assert_eq!(
            normalize_version("cursor-agent 0.99.0-fixture\n"),
            Some("0.99.0-fixture".to_owned())
        );
        assert_eq!(
            normalize_version("1.2.3 (Claude Code)"),
            Some("1.2.3".to_owned())
        );
        assert_eq!(
            normalize_version("codex-cli v0.42.1-beta.2+build9 (org acme)"),
            Some("0.42.1-beta.2+build9".to_owned())
        );
        assert_eq!(
            normalize_version("Version 2.10.4."),
            Some("2.10.4".to_owned())
        );
        assert_eq!(normalize_version("no version present"), None);
        assert_eq!(normalize_version("build 42 only"), None);
        assert_eq!(normalize_version("user1.2@example.com"), None);
    }

    #[test]
    fn classify_login_output_handles_text_and_json_without_retaining_account_data() {
        assert_eq!(
            classify_login_output(true, "Logged in as dev@acme.test (Dev, org Acme)"),
            AuthState::Authenticated
        );
        assert_eq!(
            classify_login_output(true, r#"{"loggedIn": true, "email": "dev@acme.test"}"#),
            AuthState::Authenticated
        );
        assert_eq!(
            classify_login_output(false, r#"{"loggedIn": false}"#),
            AuthState::Unauthenticated
        );
        assert_eq!(
            classify_login_output(false, "Not logged in. Run `codex login`."),
            AuthState::Unauthenticated
        );
        assert_eq!(
            classify_login_output(true, "Not logged in"),
            AuthState::Unauthenticated
        );
        assert_eq!(
            classify_login_output(false, "unexpected crash"),
            AuthState::Unknown
        );
    }
}
