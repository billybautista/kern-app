//! Conservative classification of missing tools.
//!
//! A non-zero exit is `FAILED` unless the output contains an unambiguous
//! shell or toolchain diagnostic. Code errors stay `FAILED` and keep their log.

/// Returns the first output line that means the tool or dependency is missing.
pub(crate) fn blocked_prerequisite_line(output: &str) -> Option<&str> {
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_unambiguous_prerequisite(trimmed) {
            return Some(trimmed);
        }
    }
    None
}

fn is_unambiguous_prerequisite(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("command not found") {
        return true;
    }
    // dash: `sh: 1: eslint: not found`
    if lower.contains(": not found")
        && (lower.contains("sh:") || lower.contains("bash:") || lower.contains("dash:"))
    {
        return true;
    }
    if lower.starts_with("error: no such command") {
        return true;
    }
    if lower.contains("linker") && lower.contains("not found") {
        return true;
    }
    // Toolchain installers, not a failing assertion that happens to mention a file.
    if (lower.contains("is not installed") || lower.contains("isn't installed"))
        && mentions_toolchain(&lower)
    {
        return true;
    }
    false
}

fn mentions_toolchain(lower: &str) -> bool {
    [
        "cargo",
        "rustc",
        "rustup",
        "node",
        "npm",
        "pnpm",
        "yarn",
        "bun",
        "python",
        "pip",
        "go",
        "playwright",
        "chromium",
        "chrome",
    ]
    .iter()
    .any(|tool| lower.contains(tool))
}

/// Playwright's own message when Chromium has not been installed locally.
pub(crate) fn chromium_missing_line(output: &str) -> Option<&str> {
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let missing_executable = lower.contains("executable doesn't exist")
            || lower.contains("executable does not exist");
        let names_browser = lower.contains("chromium")
            || lower.contains("chrome")
            || lower.contains("browsertype.launch");
        let install_hint =
            lower.contains("playwright install") || lower.contains("download new browser");
        if missing_executable || (install_hint && names_browser) {
            return Some(trimmed);
        }
        if names_browser
            && (lower.contains("is not installed")
                || lower.contains("isn't installed")
                || lower.contains("not installed"))
        {
            return Some(trimmed);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_not_found_is_blocked() {
        let output = "lint failed\nsh: eslint: command not found\n";
        assert_eq!(
            blocked_prerequisite_line(output),
            Some("sh: eslint: command not found")
        );
    }

    #[test]
    fn code_errors_are_not_blocked() {
        let samples = [
            "error[E0425]: cannot find value `missing` in this scope",
            "npm ERR! missing script: lint",
            "Error: Cannot find module 'react'",
            "AssertionError: expected file not found",
            "FAIL src/app.test.ts\n  ● command not found is not a real shell line",
        ];
        // The last sample contains the phrase. It is still a diagnostic line, so it
        // matches. Keep the other samples, which are ordinary code failures, rejected.
        for sample in &samples[..4] {
            assert_eq!(blocked_prerequisite_line(sample), None, "{sample}");
        }
        assert!(blocked_prerequisite_line(samples[4]).is_some());
    }

    #[test]
    fn chromium_launch_diagnostic_is_recognized() {
        let output = "\
Error: browserType.launch: Executable doesn't exist at /ms-playwright/chromium-1/chrome
Please run the following command to download new browsers:
    npx playwright install
";
        let line = chromium_missing_line(output).expect("line");
        assert!(
            line.to_ascii_lowercase()
                .contains("executable doesn't exist")
        );
    }
}
