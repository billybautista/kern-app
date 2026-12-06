//! In-memory Playwright JSON report.
//!
//! The raw report is never written to disk. Text fields are redacted and only
//! image attachments that stay inside the run directory are published, under
//! neutral file names.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use kern_core::Redactor;
use serde_json::Value;

use crate::evidence::{prepare_private_dir, relative_inside};
use crate::types::{CaseResult, CaseStatus, CriterionResult};

pub(crate) struct ParsedReport {
    pub criteria: Vec<CriterionResult>,
    pub untagged: Vec<CaseResult>,
    pub error: Option<String>,
    /// First redacted failure line, when a case result carried an error message.
    pub note: Option<String>,
}

pub(crate) fn parse_playwright_report(
    raw: &str,
    evidence_dir: &Path,
    redactor: &Redactor,
) -> ParsedReport {
    let Some(document) = extract_json(raw) else {
        return invalid();
    };
    let value: Value = match serde_json::from_str(document) {
        Ok(value) => value,
        Err(_) => return invalid(),
    };
    let Some(suites) = value.get("suites").and_then(Value::as_array) else {
        return invalid();
    };

    let mut cases = Vec::new();
    for suite in suites {
        walk_suite(suite, &mut cases);
    }

    let mut seq = 1u32;
    let mut grouped: Vec<(Vec<String>, CaseResult, Option<String>)> = Vec::new();
    for case in cases {
        let mut criteria = criteria_from_text(&case.title);
        for tag in &case.tags {
            if let Some(id) = criterion_from_tag(tag) {
                push_unique(&mut criteria, id);
            }
        }
        let screenshots = publish_screenshots(&case.attachments, evidence_dir, &mut seq);
        grouped.push((
            criteria,
            CaseResult {
                title: redactor.redact(&case.title),
                status: case.status,
                attempts: case.attempts,
                screenshots,
            },
            case.error,
        ));
    }

    let mut criteria: Vec<CriterionResult> = Vec::new();
    let mut untagged = Vec::new();
    let mut note = None;
    for (ids, case_result, error) in grouped {
        if note.is_none() {
            note = error;
        }
        if ids.is_empty() {
            untagged.push(case_result);
            continue;
        }
        for id in ids {
            if let Some(existing) = criteria.iter_mut().find(|item| item.id == id) {
                existing.cases.push(case_result.clone());
            } else {
                criteria.push(CriterionResult {
                    id,
                    cases: vec![case_result.clone()],
                });
            }
        }
    }
    criteria.sort_by_key(|item| ac_number(&item.id));

    ParsedReport {
        criteria,
        untagged,
        error: None,
        note: note.map(|text| redactor.redact(&text)),
    }
}

fn invalid() -> ParsedReport {
    ParsedReport {
        criteria: Vec::new(),
        untagged: Vec::new(),
        error: Some("el reporte de Playwright no es JSON válido".to_owned()),
        note: None,
    }
}

fn extract_json(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end < start {
        return None;
    }
    Some(&raw[start..=end])
}

struct RawAttachment {
    content_type: String,
    path: Option<String>,
    body: Option<String>,
}

struct RawCase {
    title: String,
    tags: Vec<String>,
    status: CaseStatus,
    attempts: u32,
    attachments: Vec<RawAttachment>,
    error: Option<String>,
}

fn walk_suite(suite: &Value, cases: &mut Vec<RawCase>) {
    if let Some(specs) = suite.get("specs").and_then(Value::as_array) {
        for spec in specs {
            if let Some(case) = case_from_spec(spec) {
                cases.push(case);
            }
        }
    }
    if let Some(children) = suite.get("suites").and_then(Value::as_array) {
        for child in children {
            walk_suite(child, cases);
        }
    }
}

fn case_from_spec(spec: &Value) -> Option<RawCase> {
    let title = spec.get("title")?.as_str()?.to_owned();
    let tags = spec
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let tests = spec.get("tests").and_then(Value::as_array)?;
    // One spec can list a project entry. Chromium is forced, so publish each
    // entry; a single-project run has one.
    let test = tests.first()?;
    let results = test
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let attempts = u32::try_from(results.len()).unwrap_or(u32::MAX);
    let status = results
        .last()
        .and_then(|result| result.get("status"))
        .and_then(Value::as_str)
        .map(case_status_from_result)
        .or_else(|| {
            test.get("status")
                .and_then(Value::as_str)
                .map(case_status_from_outcome)
        })
        .unwrap_or(CaseStatus::Unknown);
    let mut attachments = Vec::new();
    let mut error = None;
    for result in &results {
        if error.is_none() {
            error = result_error(result);
        }
        let Some(items) = result.get("attachments").and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            attachments.push(RawAttachment {
                content_type: item
                    .get("contentType")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                path: item.get("path").and_then(Value::as_str).map(str::to_owned),
                body: item.get("body").and_then(Value::as_str).map(str::to_owned),
            });
        }
    }
    Some(RawCase {
        title,
        tags,
        status,
        attempts,
        attachments,
        error,
    })
}

fn case_status_from_result(status: &str) -> CaseStatus {
    match status {
        "passed" => CaseStatus::Passed,
        "failed" => CaseStatus::Failed,
        "skipped" => CaseStatus::Skipped,
        "timedOut" => CaseStatus::TimedOut,
        "interrupted" => CaseStatus::Interrupted,
        _ => CaseStatus::Unknown,
    }
}

fn case_status_from_outcome(status: &str) -> CaseStatus {
    match status {
        "expected" => CaseStatus::Passed,
        "unexpected" => CaseStatus::Failed,
        "flaky" => CaseStatus::Passed,
        "skipped" => CaseStatus::Skipped,
        _ => CaseStatus::Unknown,
    }
}

fn result_error(result: &Value) -> Option<String> {
    let direct = result
        .get("error")
        .and_then(|value| value.get("message"))
        .and_then(Value::as_str);
    if let Some(message) = direct {
        return Some(diagnostic_line(message));
    }
    let errors = result.get("errors").and_then(Value::as_array)?;
    for err in errors {
        if let Some(message) = err.get("message").and_then(Value::as_str) {
            return Some(diagnostic_line(message));
        }
    }
    None
}

fn diagnostic_line(message: &str) -> String {
    let preferred = message.lines().map(str::trim).find(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("bootstrap_check_in")
            || lower.contains("mach_port_rendezvous")
            || lower.contains("executable doesn't exist")
            || lower.contains("fatal:")
    });
    let line = preferred.unwrap_or_else(|| message.lines().next().unwrap_or("").trim());
    let mut chars = line.chars();
    let short: String = chars.by_ref().take(500).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

fn publish_screenshots(
    attachments: &[RawAttachment],
    evidence_dir: &Path,
    seq: &mut u32,
) -> Vec<String> {
    let mut published = Vec::new();
    for attachment in attachments {
        let Some(ext) = attachment_extension(&attachment.content_type, attachment.path.as_deref())
        else {
            continue;
        };
        let saved = if let Some(path) = attachment.path.as_deref() {
            copy_contained_image(Path::new(path), evidence_dir, ext, seq)
        } else if let Some(body) = attachment.body.as_deref() {
            write_image_body(body, ext, evidence_dir, seq)
        } else {
            None
        };
        if let Some(relative) = saved {
            published.push(relative);
        }
    }
    published
}

fn copy_contained_image(
    source: &Path,
    evidence_dir: &Path,
    ext: &str,
    seq: &mut u32,
) -> Option<String> {
    relative_inside(evidence_dir, source)?;
    let destination = screenshot_path(evidence_dir, ext, seq)?;
    fs::copy(source, &destination).ok()?;
    let _ = fs::set_permissions(&destination, fs::Permissions::from_mode(0o600));
    if source.canonicalize().ok() != destination.canonicalize().ok() {
        let _ = fs::remove_file(source);
    }
    relative_inside(evidence_dir, &destination)
}

fn write_image_body(body: &str, ext: &str, evidence_dir: &Path, seq: &mut u32) -> Option<String> {
    if body.len() > 8_000_000 {
        return None;
    }
    let bytes = decode_base64(body)?;
    if !matches_extension(&bytes, ext) {
        return None;
    }
    let destination = screenshot_path(evidence_dir, ext, seq)?;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&destination)
        .ok()?;
    file.write_all(&bytes).ok()?;
    relative_inside(evidence_dir, &destination)
}

fn screenshot_path(evidence_dir: &Path, ext: &str, seq: &mut u32) -> Option<PathBuf> {
    let dir = evidence_dir.join("browser").join("screenshots");
    prepare_private_dir(&dir).ok()?;
    let path = dir.join(format!("{seq}.{ext}"));
    *seq = seq.saturating_add(1);
    Some(path)
}

fn attachment_extension(content_type: &str, path: Option<&str>) -> Option<&'static str> {
    if let Some(ext) = extension_for_type(content_type) {
        return Some(ext);
    }
    if !content_type.trim().is_empty() {
        return None;
    }
    let path = path?;
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    extension_for_type(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "",
    })
}

fn extension_for_type(content_type: &str) -> Option<&'static str> {
    let lower = content_type.to_ascii_lowercase();
    let lower = lower.split(';').next().unwrap_or("").trim();
    match lower {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

fn matches_extension(bytes: &[u8], ext: &str) -> bool {
    match ext {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "jpg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "gif" => bytes.starts_with(b"GIF8"),
        "webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

fn criteria_from_text(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = 0usize;
    while let Some(rel) = text[rest..].find("@AC-") {
        let at = rest + rel;
        let digits_at = at + 4;
        let tail = text.get(digits_at..).unwrap_or("");
        let digits: String = tail.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let after = digits_at + digits.len();
            let boundary = match text.as_bytes().get(after) {
                None => true,
                Some(byte) => !byte.is_ascii_alphanumeric() && *byte != b'_',
            };
            if boundary {
                push_unique(&mut ids, format!("AC-{digits}"));
            }
        }
        rest = digits_at.min(text.len());
    }
    ids
}

fn criterion_from_tag(tag: &str) -> Option<String> {
    let bare = tag.trim().strip_prefix('@').unwrap_or(tag.trim());
    let number = bare.strip_prefix("AC-")?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(format!("AC-{number}"))
}

fn push_unique(ids: &mut Vec<String>, id: String) {
    if !ids.iter().any(|existing| existing == &id) {
        ids.push(id);
    }
}

fn ac_number(id: &str) -> u64 {
    id.trim_start_matches("AC-").parse().unwrap_or(u64::MAX)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|byte| **byte == b'=').count();
        if pad > 2 || chunk[..4 - pad].contains(&b'=') {
            return None;
        }
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        let c = if pad < 2 { value(chunk[2])? } else { 0 };
        let d = if pad < 1 { value(chunk[3])? } else { 0 };
        out.push((a << 2) | (b >> 4));
        if pad < 2 {
            out.push((b << 4) | (c >> 2));
        }
        if pad < 1 {
            out.push((c << 6) | d);
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::Redactor;

    use super::*;

    fn png_bytes() -> &'static [u8] {
        &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x00,
        ]
    }

    #[test]
    fn maps_complete_tags_retries_skips_and_rejects_invalid_reports() {
        let evidence = tempfile::tempdir().unwrap();
        let shot_dir = evidence
            .path()
            .join("browser")
            .join("output")
            .join("secret-title");
        std::fs::create_dir_all(&shot_dir).unwrap();
        let shot = shot_dir.join("shot.png");
        std::fs::write(&shot, png_bytes()).unwrap();
        let outside = evidence.path().join("..");
        // A file that is not inside the run directory.
        let outside_dir = tempfile::tempdir().unwrap();
        let outside_shot = outside_dir.path().join("outside.png");
        std::fs::write(&outside_shot, png_bytes()).unwrap();
        let _ = outside;

        let inline = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let report = serde_json::json!({
            "suites": [{
                "title": "root",
                "specs": [
                    {
                        "title": "two tags",
                        "tags": ["AC-1", "AC-10"],
                        "tests": [{
                            "status": "expected",
                            "results": [{
                                "status": "passed",
                                "attachments": [
                                    {"name": "screenshot", "contentType": "image/png", "path": shot.to_str().unwrap()},
                                    {"name": "elsewhere", "contentType": "image/png", "path": outside_shot.to_str().unwrap()}
                                ]
                            }]
                        }]
                    },
                    {
                        "title": "omitted",
                        "tags": ["AC-2"],
                        "tests": [{
                            "status": "skipped",
                            "results": [{"status": "skipped", "attachments": []}]
                        }]
                    },
                    {
                        "title": "plain visit",
                        "tags": [],
                        "tests": [{
                            "status": "unexpected",
                            "results": [{"status": "failed"}]
                        }]
                    },
                    {
                        "title": "retried @AC-3",
                        "tags": ["AC-3"],
                        "tests": [{
                            "status": "flaky",
                            "results": [
                                {"status": "failed"},
                                {"status": "passed", "attachments": [{"contentType": "image/png", "body": inline}]}
                            ]
                        }]
                    },
                    {
                        "title": "see @AC-10 only",
                        "tags": [],
                        "tests": [{
                            "status": "expected",
                            "results": [{"status": "passed"}]
                        }]
                    },
                    {
                        "title": "prefix @AC-1b no",
                        "tags": ["AC-1b"],
                        "tests": [{
                            "status": "expected",
                            "results": [{"status": "passed"}]
                        }]
                    }
                ]
            }]
        });

        let parsed =
            parse_playwright_report(&report.to_string(), evidence.path(), &Redactor::new());
        assert!(parsed.error.is_none());
        let ac1 = parsed
            .criteria
            .iter()
            .find(|item| item.id == "AC-1")
            .unwrap();
        assert_eq!(ac1.cases.len(), 1);
        assert_eq!(ac1.cases[0].status, CaseStatus::Passed);
        assert_eq!(ac1.cases[0].attempts, 1);
        assert_eq!(ac1.cases[0].screenshots.len(), 1);
        let published = evidence.path().join(&ac1.cases[0].screenshots[0]);
        assert!(published.is_file());
        assert!(!ac1.cases[0].screenshots[0].contains("secret-title"));
        assert!(!shot.exists(), "original sensitive path should be removed");

        let ac10 = parsed
            .criteria
            .iter()
            .find(|item| item.id == "AC-10")
            .unwrap();
        assert!(ac10.cases.iter().any(|case| case.title == "two tags"));
        assert!(
            ac10.cases
                .iter()
                .any(|case| case.title == "see @AC-10 only")
        );
        assert!(ac1.cases.iter().all(|case| case.title != "see @AC-10 only"));

        let ac2 = parsed
            .criteria
            .iter()
            .find(|item| item.id == "AC-2")
            .unwrap();
        assert_eq!(ac2.cases[0].status, CaseStatus::Skipped);

        let ac3 = parsed
            .criteria
            .iter()
            .find(|item| item.id == "AC-3")
            .unwrap();
        assert_eq!(ac3.cases[0].attempts, 2);
        assert_eq!(ac3.cases[0].status, CaseStatus::Passed);
        assert_eq!(ac3.cases[0].screenshots.len(), 1);
        let inline_bytes =
            std::fs::read(evidence.path().join(&ac3.cases[0].screenshots[0])).unwrap();
        assert!(inline_bytes.starts_with(&[0x89, b'P', b'N', b'G']));

        assert!(
            parsed
                .untagged
                .iter()
                .any(|case| case.title == "plain visit")
        );
        assert!(
            parsed
                .untagged
                .iter()
                .any(|case| case.title == "prefix @AC-1b no")
        );
        assert!(parsed.criteria.iter().all(|item| item.id != "AC-1b"));

        let invalid = parse_playwright_report("not json @AC-1", evidence.path(), &Redactor::new());
        assert!(invalid.error.is_some());
        assert!(invalid.criteria.is_empty());
        assert!(invalid.untagged.is_empty());

        let shape = parse_playwright_report("[1, 2, 3]", evidence.path(), &Redactor::new());
        assert!(shape.criteria.is_empty());
    }

    #[test]
    fn title_match_does_not_treat_ac_10_as_ac_1() {
        let ids = criteria_from_text("see @AC-10 and @AC-1.");
        assert_eq!(ids, vec!["AC-10".to_owned(), "AC-1".to_owned()]);
        assert!(criterion_from_tag("AC-10").is_some());
        assert!(criterion_from_tag("@AC-2").is_some());
        assert!(criterion_from_tag("AC-1b").is_none());
    }
}
