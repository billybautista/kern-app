//! Pure secret redactor with streaming support.
//!
//! Replaces `.env` values (held in memory only), test user credentials and
//! common secret formats (GitHub tokens, AWS keys, JWTs, PEM private keys and
//! URLs with embedded passwords) with `[REDACTED]`, including values split
//! across multiple stream chunks.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, RwLock};

use serde_json::{Map, Value};

/// Replacement marker emitted in place of any secret.
pub const REDACTED: &str = "[REDACTED]";

/// Minimum byte length for literal `.env` / test-user values to be registered
/// automatically (avoids corrupting normal text with short flags like `1` or `true`).
pub const MIN_LITERAL_SECRET_LEN: usize = 4;

/// Maximum tail window held back by [`StreamRedactor`] for non-PEM patterns.
const MAX_PATTERN_TAIL_BYTES: usize = 4_096;

/// Maximum bytes buffered for an unclosed PEM private key block before forcing a flush.
const MAX_PEM_BUFFER_BYTES: usize = 65_536;

/// Maximum length of a trailing bare URI scheme candidate held back in streaming mode
/// before `:` arrives (e.g. `postgres`, `mongodb+srv`).
const MAX_URI_SCHEME_LEN: usize = 32;

const PEM_BEGIN_PREFIX: &str = "-----BEGIN ";
const PEM_END_PREFIX: &str = "-----END ";
const PEM_DASHES: &str = "-----";

const GITHUB_PREFIXES: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
const AWS_KEY_ID_PREFIXES: [&str; 8] = [
    "AKIA", "ASIA", "AIDA", "AROA", "AGPA", "ANPA", "ANVA", "APKA",
];
const AWS_SECRET_LABEL: &str = "aws_secret_access_key";

/// Parses `KEY=VALUE` entries from `.env`-formatted text in memory.
pub fn parse_dotenv_values(content: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .or_else(|| line.strip_prefix("export\t"))
            .map_or(line, str::trim_start);

        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }
        let value = parse_dotenv_value(raw_value.trim());
        entries.push((key.to_owned(), value));
    }
    entries
}

fn parse_dotenv_value(raw: &str) -> String {
    if let Some(after_open) = raw.strip_prefix('"') {
        let mut out = String::with_capacity(after_open.len());
        let mut chars = after_open.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => break,
                },
                '"' => break,
                other => out.push(other),
            }
        }
        return out;
    }

    if let Some(after_open) = raw.strip_prefix('\'') {
        if let Some((inner, _)) = after_open.split_once('\'') {
            return inner.to_owned();
        }
        return after_open.to_owned();
    }

    // Unquoted value: strip inline comment preceded by whitespace.
    let mut prev_ws = false;
    for (idx, ch) in raw.char_indices() {
        if ch == '#' && prev_ws {
            return raw[..idx].trim_end().to_owned();
        }
        prev_ws = ch.is_whitespace();
    }
    raw.trim().to_owned()
}

/// Builder for constructing a [`Redactor`].
#[derive(Default)]
pub struct RedactorBuilder {
    literals: BTreeSet<String>,
}

impl fmt::Debug for RedactorBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactorBuilder")
            .field("literal_count", &self.literals.len())
            .finish()
    }
}

impl RedactorBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a literal secret value (ignored if shorter than [`MIN_LITERAL_SECRET_LEN`]).
    pub fn add_secret(&mut self, value: &str) -> &mut Self {
        if value.len() >= MIN_LITERAL_SECRET_LEN {
            self.literals.insert(value.to_owned());
        }
        self
    }

    /// Parses `.env` content in memory and registers the values that are secrets.
    ///
    /// A value is a secret when its name says so (`*_TOKEN`, `*_PASSWORD`, `*_KEY`…)
    /// or when it looks generated (letters mixed with digits or symbols, or very
    /// long). Plain configuration such as `events`, `development` or a public URL
    /// is skipped: hiding it would turn ordinary words of the code into
    /// `[REDACTED]` and stop commits that only use them. Trivial values (`true`,
    /// `localhost`, ports, anything under 4 bytes) are never registered.
    pub fn add_dotenv_content(&mut self, content: &str) -> &mut Self {
        for (key, value) in parse_dotenv_values(content) {
            if !is_trivial_dotenv_value(&value)
                && (is_secret_dotenv_name(&key) || looks_generated(&value))
            {
                self.add_secret(&value);
            }
        }
        self
    }

    /// Registers test user credentials (identifier and password) in memory.
    pub fn add_test_user(&mut self, identifier: &str, password: &str) -> &mut Self {
        self.add_secret(identifier);
        self.add_secret(password);
        self
    }

    pub fn build(&self) -> Redactor {
        let mut literals: Vec<String> = self.literals.iter().cloned().collect();
        // Match longest literals first so substrings never leave partial leaks.
        literals.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        let max_len = literals.first().map_or(0, String::len);
        Redactor {
            literals: Arc::new(RwLock::new(Arc::new(LiteralSet {
                values: literals,
                max_len,
            }))),
        }
    }
}

#[derive(Default)]
struct LiteralSet {
    /// Longest first, so substrings never leave partial leaks.
    values: Vec<String>,
    max_len: usize,
}

/// Secret redactor that never serializes or prints its registered secret values.
///
/// Clones share their literals: [`Redactor::replace_literals`] on one clone
/// reaches every holder, so long-lived services see secrets registered later.
#[derive(Clone, Default)]
pub struct Redactor {
    literals: Arc<RwLock<Arc<LiteralSet>>>,
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("literal_count", &self.literal_count())
            .finish()
    }
}

impl Redactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn literal_count(&self) -> usize {
        self.current().values.len()
    }

    fn current(&self) -> Arc<LiteralSet> {
        match self.literals.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// Makes this redactor and every clone of it match `source`'s literals from now on.
    pub fn replace_literals(&self, source: &Redactor) {
        let next = source.current();
        match self.literals.write() {
            Ok(mut guard) => *guard = next,
            Err(poisoned) => *poisoned.into_inner() = next,
        }
    }

    /// Returns a new, independent redactor covering every literal in `self` and `other`.
    pub fn merged_with(&self, other: &Redactor) -> Redactor {
        let (mine, theirs) = (self.current(), other.current());
        let mut builder = RedactorBuilder::new();
        for secret in mine.values.iter().chain(theirs.values.iter()) {
            builder.add_secret(secret);
        }
        builder.build()
    }

    /// Redacts all registered secrets and built-in secret patterns in `input`.
    pub fn redact(&self, input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        let spans = find_all_spans(&self.current(), input);
        apply_spans(input, &spans)
    }

    /// Recursively redacts all `Value::String` values within a JSON tree while
    /// preserving object keys and JSON structure intact.
    pub fn redact_json(&self, value: &Value) -> Value {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
            Value::String(s) => Value::String(self.redact(s)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.redact_json(v)).collect())
            }
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (k, v) in map {
                    out.insert(k.clone(), self.redact_json(v));
                }
                Value::Object(out)
            }
        }
    }

    /// Creates a stateful streaming redactor that catches secrets split across chunks.
    pub fn stream(&self) -> StreamRedactor {
        StreamRedactor {
            redactor: self.clone(),
            pending: String::new(),
            emitted: 0,
        }
    }
}

fn find_all_spans(literals: &LiteralSet, text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();

    // 1. Registered literal secrets.
    for literal in &literals.values {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(literal.as_str()) {
            let start = search_from + rel;
            let end = start + literal.len();
            spans.push((start, end));
            search_from = end;
        }
    }

    // 2. Built-in patterns.
    find_pem_private_key_spans(text, &mut spans);
    find_github_token_spans(text, &mut spans);
    find_aws_key_spans(text, &mut spans);
    find_jwt_spans(text, &mut spans);
    find_url_password_spans(text, &mut spans);

    merge_spans(spans)
}

/// Stateful streaming redactor for chunked stdout/stderr/agent streams.
pub struct StreamRedactor {
    redactor: Redactor,
    pending: String,
    /// Bytes at the front of `pending` that [`StreamRedactor::pause`] already
    /// emitted and are kept only so a later match can still see them.
    emitted: usize,
}

impl fmt::Debug for StreamRedactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamRedactor")
            .field("redactor", &self.redactor)
            .field("pending_len", &self.pending.len())
            .finish()
    }
}

impl StreamRedactor {
    /// Feeds the next chunk and returns the portion that is guaranteed safe to emit now.
    pub fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        self.pending.push_str(chunk);

        let literals = self.redactor.current();
        let spans = find_all_spans(&literals, &self.pending);
        let flush_end = self.flush_boundary(&literals, &spans, true);
        if flush_end == 0 {
            return String::new();
        }
        let out = self.render(&spans, flush_end);
        self.pending.drain(..flush_end);
        self.emitted = self.emitted.saturating_sub(flush_end);
        out
    }

    /// Releases what can be shown while the stream is interrupted by something
    /// else, without ending it. A trailing word that is only held because it could
    /// be a URL scheme is emitted and remembered, so `://user:password@` arriving
    /// later is still redacted. Anything that could be part of a secret stays.
    pub fn pause(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let literals = self.redactor.current();
        let spans = find_all_spans(&literals, &self.pending);
        let flush_end = self.flush_boundary(&literals, &spans, false);
        if flush_end <= self.emitted {
            return String::new();
        }
        let out = self.render(&spans, flush_end);
        let keep_from = find_bare_scheme_tail(&self.pending[..flush_end], 0).unwrap_or(flush_end);
        self.pending.drain(..keep_from);
        self.emitted = flush_end - keep_from;
        out
    }

    /// Flushes and redacts any remaining buffered tail at end-of-stream.
    pub fn finish(self) -> String {
        let spans = find_all_spans(&self.redactor.current(), &self.pending);
        self.render(&spans, self.pending.len())
    }

    fn flush_boundary(
        &self,
        literals: &LiteralSet,
        spans: &[(usize, usize)],
        hold_bare_scheme: bool,
    ) -> usize {
        let mut flush_end = self.compute_safe_flush_end(literals, hold_bare_scheme);
        // Ensure we never split an already-matched span across the flush boundary.
        for &(start, end) in spans {
            if start < flush_end && end > flush_end {
                flush_end = start;
            }
            // If a match reaches the very end of `pending`, keep it buffered in case
            // more characters of the same token arrive in the next chunk.
            if end == self.pending.len() && start < flush_end {
                flush_end = start;
            }
        }
        flush_end
    }

    /// The not yet emitted part of `pending[..end]`, redacted.
    fn render(&self, spans: &[(usize, usize)], end: usize) -> String {
        if end <= self.emitted {
            return String::new();
        }
        let from = self.emitted;
        let visible: Vec<(usize, usize)> = spans
            .iter()
            .filter(|&&(start, stop)| stop <= end && stop > from && start < stop)
            .map(|&(start, stop)| (start.saturating_sub(from), stop - from))
            .collect();
        apply_spans(&self.pending[from..end], &visible)
    }

    fn compute_safe_flush_end(&self, literals: &LiteralSet, hold_bare_scheme: bool) -> usize {
        let text = &self.pending;
        let len = text.len();
        let mut hold_from = len;

        // 1. Hold back any suffix that is a prefix of a registered literal secret.
        if literals.max_len > 1 {
            let scan_start = floor_char_boundary(text, len.saturating_sub(literals.max_len - 1));
            for (rel_idx, _) in text[scan_start..].char_indices() {
                let candidate_start = scan_start + rel_idx;
                let suffix = &text[candidate_start..];
                if literals
                    .values
                    .iter()
                    .any(|lit| lit.len() > suffix.len() && lit.starts_with(suffix))
                {
                    hold_from = hold_from.min(candidate_start);
                    break;
                }
            }
        }

        // 2. Hold back an unclosed PEM private key block (up to MAX_PEM_BUFFER_BYTES).
        if let Some(unclosed_start) = find_unclosed_pem_start(text)
            && len - unclosed_start <= MAX_PEM_BUFFER_BYTES
        {
            hold_from = hold_from.min(unclosed_start);
        }

        // 3. Hold back a partial `-----BEGIN ` prefix right at the tail.
        if let Some(partial_pem) = find_partial_pem_prefix_tail(text) {
            hold_from = hold_from.min(partial_pem);
        }

        // 4. Hold back the active tail token if it could still become a pattern secret
        //    (GitHub token, AWS key, JWT, URL with password, or labeled AWS secret).
        if let Some(pattern_hold) = find_potential_pattern_tail(text, hold_bare_scheme) {
            hold_from = hold_from.min(pattern_hold);
        }

        floor_char_boundary(text, hold_from)
    }
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn merge_spans(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if spans.is_empty() {
        return spans;
    }
    spans.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        if start >= end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

fn apply_spans(text: &str, spans: &[(usize, usize)]) -> String {
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for &(start, end) in spans {
        if start > cursor {
            out.push_str(&text[cursor..start]);
        }
        out.push_str(REDACTED);
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    out
}

fn is_token_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_base64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn is_aws_secret_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'/' || b == b'+' || b == b'='
}

fn is_scheme_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.'
}

fn is_url_userinfo_char(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !matches!(
            b,
            b'/' | b'@' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'`'
        )
}

fn find_github_token_spans(text: &str, spans: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    for prefix in GITHUB_PREFIXES {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(prefix) {
            let start = search_from + rel;
            let boundary_ok = start == 0 || !is_token_word_byte(bytes[start - 1]);
            let body_start = start + prefix.len();
            let mut end = body_start;
            while end < bytes.len() && is_token_word_byte(bytes[end]) {
                end += 1;
            }
            if boundary_ok && end - body_start >= 20 {
                spans.push((start, end));
                search_from = end;
            } else {
                search_from = body_start;
            }
        }
    }
}

fn find_aws_key_spans(text: &str, spans: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();

    // 1. AWS Access Key IDs (e.g. AKIA + 16 uppercase alphanumeric characters).
    for prefix in AWS_KEY_ID_PREFIXES {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(prefix) {
            let start = search_from + rel;
            let end = start + 20;
            let before_ok = start == 0 || !is_token_word_byte(bytes[start - 1]);
            let after_ok =
                end == bytes.len() || (end < bytes.len() && !is_token_word_byte(bytes[end]));
            if before_ok
                && end <= bytes.len()
                && after_ok
                && bytes[start + 4..end]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                spans.push((start, end));
                search_from = end;
            } else {
                search_from = start + 4;
            }
        }
    }

    // 2. Labeled AWS Secret Access Keys (`aws_secret_access_key=...` / `: ...`).
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(AWS_SECRET_LABEL) {
        let label_end = search_from + rel + AWS_SECRET_LABEL.len();
        let mut idx = label_end;
        // Skip optional closing quote/spaces around separator.
        while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t' | b'"' | b'\'') {
            idx += 1;
        }
        if idx < bytes.len() && matches!(bytes[idx], b'=' | b':') {
            idx += 1;
            while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t' | b'"' | b'\'') {
                idx += 1;
            }
            let val_start = idx;
            while idx < bytes.len() && is_aws_secret_byte(bytes[idx]) {
                idx += 1;
            }
            if idx - val_start == 40 {
                spans.push((val_start, idx));
            }
        }
        search_from = label_end;
    }
}

/// Words that make a variable a secret by its name alone.
const SECRET_NAME_WORDS: [&str; 14] = [
    "SECRET",
    "TOKEN",
    "KEY",
    "PASS",
    "PWD",
    "CREDENTIAL",
    "AUTH",
    "PRIVATE",
    "SALT",
    "SIGNING",
    "CERT",
    "COOKIE",
    "SESSION",
    "DSN",
];

/// Values this long are treated as secrets whatever they contain.
const LONG_DOTENV_VALUE: usize = 32;

fn is_secret_dotenv_name(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SECRET_NAME_WORDS.iter().any(|word| upper.contains(word))
}

/// Whether a value looks like a generated credential rather than a word: letters
/// with digits, symbols beyond the separators of names and URLs, or a long run.
fn looks_generated(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let public_url =
        (value.starts_with("http://") || value.starts_with("https://")) && !value.contains('@');
    if public_url {
        return false;
    }
    if value.len() >= LONG_DOTENV_VALUE {
        return true;
    }
    let letters = value.chars().any(|c| c.is_ascii_alphabetic());
    let digits = value.chars().any(|c| c.is_ascii_digit());
    let symbols = value
        .chars()
        .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | ':'));
    (letters && digits) || symbols
}

fn is_trivial_dotenv_value(value: &str) -> bool {
    if value.len() < MIN_LITERAL_SECRET_LEN {
        return true;
    }
    if value.len() <= 5 && value.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "none" | "undefined" | "localhost"
    )
}

fn is_jwt_before_boundary(b: u8) -> bool {
    !b.is_ascii_alphanumeric() && b != b'_' && b != b'.'
}

fn find_jwt_spans(text: &str, spans: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("eyJ") {
        let start = search_from + rel;
        let before_ok = start == 0 || is_jwt_before_boundary(bytes[start - 1]);
        if !before_ok {
            search_from = start + 3;
            continue;
        }

        let mut i = start;
        while i < bytes.len() && is_base64url_byte(bytes[i]) {
            i += 1;
        }
        let seg1_len = i - start;
        if seg1_len < 8 || i >= bytes.len() || bytes[i] != b'.' {
            search_from = start + 3;
            continue;
        }
        i += 1;

        let seg2_start = i;
        while i < bytes.len() && is_base64url_byte(bytes[i]) {
            i += 1;
        }
        let seg2_len = i - seg2_start;
        if seg2_len < 8 || i >= bytes.len() || bytes[i] != b'.' {
            search_from = start + 3;
            continue;
        }
        i += 1;

        let seg3_start = i;
        while i < bytes.len() && is_base64url_byte(bytes[i]) {
            i += 1;
        }
        let seg3_len = i - seg3_start;
        let after_ok = i == bytes.len() || (bytes[i] != b'.' && !is_base64url_byte(bytes[i]));
        if seg3_len >= 8 && after_ok {
            spans.push((start, i));
            search_from = i;
        } else {
            search_from = start + 3;
        }
    }
}

fn find_pem_private_key_spans(text: &str, spans: &mut Vec<(usize, usize)>) {
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(PEM_BEGIN_PREFIX) {
        let start = search_from + rel;
        let after_prefix = start + PEM_BEGIN_PREFIX.len();
        let Some(header_close_rel) = text[after_prefix..].find(PEM_DASHES) else {
            break;
        };
        let label = &text[after_prefix..after_prefix + header_close_rel];
        let header_end = after_prefix + header_close_rel + PEM_DASHES.len();

        // Only match valid single-line PRIVATE KEY headers.
        if label.contains('\n') || !label.contains("PRIVATE KEY") {
            search_from = header_end;
            continue;
        }

        // Look for the matching `-----END ... PRIVATE KEY...-----` footer.
        let mut end_search = header_end;
        let mut found_end = None;
        while let Some(end_rel) = text[end_search..].find(PEM_END_PREFIX) {
            let footer_start = end_search + end_rel;
            let footer_label_start = footer_start + PEM_END_PREFIX.len();
            let Some(footer_close_rel) = text[footer_label_start..].find(PEM_DASHES) else {
                break;
            };
            let footer_label = &text[footer_label_start..footer_label_start + footer_close_rel];
            let footer_end = footer_label_start + footer_close_rel + PEM_DASHES.len();
            if !footer_label.contains('\n') && footer_label.contains("PRIVATE KEY") {
                found_end = Some(footer_end);
                break;
            }
            end_search = footer_end;
        }

        if let Some(end) = found_end {
            spans.push((start, end));
            search_from = end;
        } else {
            // Unclosed private key block at end of text: redact through end of text.
            spans.push((start, text.len()));
            break;
        }
    }
}

fn find_url_password_spans(text: &str, spans: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("://") {
        let sep = search_from + rel;
        // Walk backwards to verify a valid URI scheme before `://`.
        let mut scheme_start = sep;
        while scheme_start > 0 && is_scheme_char(bytes[scheme_start - 1]) {
            scheme_start -= 1;
        }
        if scheme_start == sep || !bytes[scheme_start].is_ascii_alphabetic() {
            search_from = sep + 3;
            continue;
        }

        let authority_start = sep + 3;
        let mut idx = authority_start;
        let mut first_colon = None;
        let mut at_pos = None;
        while idx < bytes.len() {
            let b = bytes[idx];
            if b == b'@' {
                at_pos = Some(idx);
                break;
            }
            if !is_url_userinfo_char(b) {
                break;
            }
            if b == b':' && first_colon.is_none() {
                first_colon = Some(idx);
            }
            idx += 1;
        }

        if let (Some(colon), Some(at)) = (first_colon, at_pos) {
            let pass_start = colon + 1;
            if pass_start < at {
                spans.push((pass_start, at));
                search_from = at + 1;
                continue;
            }
        }
        search_from = sep + 3;
    }
}

fn find_unclosed_pem_start(text: &str) -> Option<usize> {
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(PEM_BEGIN_PREFIX) {
        let start = search_from + rel;
        let after_prefix = start + PEM_BEGIN_PREFIX.len();
        let Some(header_close_rel) = text[after_prefix..].find(PEM_DASHES) else {
            // Header line itself is still incomplete (no newline yet).
            if !text[after_prefix..].contains('\n') {
                return Some(start);
            }
            search_from = after_prefix;
            continue;
        };
        let label = &text[after_prefix..after_prefix + header_close_rel];
        let header_end = after_prefix + header_close_rel + PEM_DASHES.len();
        if label.contains('\n') || !label.contains("PRIVATE KEY") {
            search_from = header_end;
            continue;
        }

        // Check if a matching footer already exists.
        let mut end_search = header_end;
        let mut closed = false;
        while let Some(end_rel) = text[end_search..].find(PEM_END_PREFIX) {
            let footer_label_start = end_search + end_rel + PEM_END_PREFIX.len();
            let Some(footer_close_rel) = text[footer_label_start..].find(PEM_DASHES) else {
                return Some(start);
            };
            let footer_label = &text[footer_label_start..footer_label_start + footer_close_rel];
            let footer_end = footer_label_start + footer_close_rel + PEM_DASHES.len();
            if !footer_label.contains('\n') && footer_label.contains("PRIVATE KEY") {
                search_from = footer_end;
                closed = true;
                break;
            }
            end_search = footer_end;
        }
        if !closed {
            return Some(start);
        }
    }
    None
}

fn find_partial_pem_prefix_tail(text: &str) -> Option<usize> {
    let max_check = PEM_BEGIN_PREFIX.len().min(text.len());
    for len in (1..=max_check).rev() {
        let start = text.len() - len;
        if text.is_char_boundary(start) && PEM_BEGIN_PREFIX.starts_with(&text[start..]) {
            return Some(start);
        }
    }
    None
}

fn find_potential_pattern_tail(text: &str, hold_bare_scheme: bool) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return None;
    }

    let lower_bound = floor_char_boundary(text, len.saturating_sub(MAX_PATTERN_TAIL_BYTES));
    let mut hold: Option<usize> = None;
    let mut consider = |pos: usize| {
        hold = Some(hold.map_or(pos, |current| current.min(pos)));
    };

    // 1. GitHub tokens & AWS Access Key IDs: both consist exclusively of `[A-Za-z0-9_]`
    //    and may begin after any non-word delimiter (`/`, `.`, `-`, `@`, `:`, `=`, space, etc.).
    let mut word_start = len;
    while word_start > lower_bound && is_token_word_byte(bytes[word_start - 1]) {
        word_start -= 1;
    }
    if word_start < len {
        let word = &text[word_start..];
        if GITHUB_PREFIXES
            .iter()
            .any(|p| word.starts_with(p) || p.starts_with(word))
        {
            consider(word_start);
        }
        if word.len() <= 20
            && AWS_KEY_ID_PREFIXES.iter().any(|p| {
                p.starts_with(word)
                    || (word.starts_with(p)
                        && word[4..]
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
            })
        {
            consider(word_start);
        }
    }

    // 2. Labeled AWS Secret Access Key (`aws_secret_access_key` + separator + 40-char value).
    let aws_scan_start = floor_char_boundary(text, len.saturating_sub(128));
    let tail_lower = text[aws_scan_start..].to_ascii_lowercase();
    if let Some(rel) = tail_lower.rfind(AWS_SECRET_LABEL) {
        let abs = aws_scan_start + rel;
        let after = &text[abs + AWS_SECRET_LABEL.len()..];
        if !after.contains('\n') && !after.contains('\r') && after.len() <= 80 {
            consider(abs);
        }
    } else {
        let max_check = (AWS_SECRET_LABEL.len() - 1).min(tail_lower.len());
        for prefix_len in (1..=max_check).rev() {
            let rel_start = tail_lower.len() - prefix_len;
            if tail_lower.is_char_boundary(rel_start)
                && AWS_SECRET_LABEL.starts_with(&tail_lower[rel_start..])
            {
                consider(len - prefix_len);
                break;
            }
        }
    }

    // 3. JWTs (`eyJ... . ... . ...`) starting after any JWT boundary (`/`, `.` excluded, `-`, `:`, `=`, etc.).
    let mut jwt_run_start = len;
    while jwt_run_start > lower_bound
        && (is_base64url_byte(bytes[jwt_run_start - 1]) || bytes[jwt_run_start - 1] == b'.')
    {
        jwt_run_start -= 1;
    }
    if jwt_run_start < len {
        for pos in jwt_run_start..len {
            if !text.is_char_boundary(pos) {
                continue;
            }
            if pos > 0 && !is_jwt_before_boundary(bytes[pos - 1]) {
                continue;
            }
            let cand = &text[pos..];
            if could_be_jwt_prefix(cand) {
                consider(pos);
                break;
            }
        }
    }

    // 4. URLs with embedded password (`scheme://user:password@host`) before `@` arrives,
    //    including a trailing bare URI scheme right before `:` arrives in the next chunk.
    if let Some(url_hold) = find_potential_url_tail(text, lower_bound, hold_bare_scheme) {
        consider(url_hold);
    }

    hold
}

fn could_be_jwt_prefix(cand: &str) -> bool {
    if cand.is_empty() {
        return false;
    }
    if cand.len() < 3 {
        return "eyJ".starts_with(cand);
    }
    if !cand.starts_with("eyJ") {
        return false;
    }
    let mut parts = cand.split('.');
    let seg1 = parts.next().unwrap_or("");
    let Some(seg2) = parts.next() else {
        return true;
    };
    if seg1.len() < 8 {
        return false;
    }
    let Some(_seg3) = parts.next() else {
        return true;
    };
    if seg2.len() < 8 {
        return false;
    }
    // Reject if there is a 4th dot-separated segment.
    parts.next().is_none()
}

fn find_potential_url_tail(
    text: &str,
    lower_bound: usize,
    hold_bare_scheme: bool,
) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();

    // Case A: `scheme://userinfo` where `@` has not arrived yet.
    let mut userinfo_start = len;
    while userinfo_start > lower_bound && is_url_userinfo_char(bytes[userinfo_start - 1]) {
        userinfo_start -= 1;
    }
    if userinfo_start >= 3 && text[..userinfo_start].ends_with("://") {
        let sep = userinfo_start - 3;
        if let Some(scheme_start) = walk_back_valid_scheme(bytes, sep, lower_bound) {
            return Some(scheme_start);
        }
    }

    // Case B: ends with `scheme://`, `scheme:/`, or `scheme:`.
    for suffix in ["://", ":/", ":"] {
        if let Some(prefix) = text.strip_suffix(suffix)
            && let Some(scheme_start) = walk_back_valid_scheme(bytes, prefix.len(), lower_bound)
        {
            return Some(scheme_start);
        }
    }

    // Case C: ends with a bare URI scheme candidate (e.g. `postgres`, `https`) right before `:`.
    if hold_bare_scheme {
        return find_bare_scheme_tail(text, lower_bound);
    }
    None
}

fn find_bare_scheme_tail(text: &str, lower_bound: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let scheme_floor = len.saturating_sub(MAX_URI_SCHEME_LEN).max(lower_bound);
    let mut s = len;
    while s > scheme_floor && is_scheme_char(bytes[s - 1]) {
        s -= 1;
    }
    // Only treat as a scheme candidate if the entire run up to `len` starts at a non-scheme
    // boundary (otherwise the run is longer than MAX_URI_SCHEME_LEN and not a scheme).
    if s < len && (s == 0 || !is_scheme_char(bytes[s - 1])) && bytes[s].is_ascii_alphabetic() {
        return Some(s);
    }

    None
}

fn walk_back_valid_scheme(bytes: &[u8], sep: usize, lower_bound: usize) -> Option<usize> {
    let mut scheme_start = sep;
    while scheme_start > lower_bound && is_scheme_char(bytes[scheme_start - 1]) {
        scheme_start -= 1;
    }
    if scheme_start < sep && bytes[scheme_start].is_ascii_alphabetic() {
        Some(scheme_start)
    } else {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn clones_taken_before_a_secret_is_registered_still_hide_it() {
        let shared = RedactorBuilder::new().build();
        let early = shared.clone();
        let mut stream = shared.stream();
        let mut builder = RedactorBuilder::new();
        builder.add_secret("late-registered-value");
        shared.replace_literals(&builder.build());

        assert_eq!(early.redact("x late-registered-value"), "x [REDACTED]");
        let streamed = stream.push("late-registered-value tail") + &stream.finish();
        assert_eq!(streamed, "[REDACTED] tail");
        assert_eq!(early.merged_with(&Redactor::new()).literal_count(), 1);
    }

    #[test]
    fn a_paused_stream_shows_plain_words_and_still_hides_what_comes_after() {
        let password = ["Pw", "Split", "7788"].concat();
        let mut builder = RedactorBuilder::new();
        builder.add_secret(&["literal-", "value-9"].concat());
        let redactor = builder.build();

        let mut stream = redactor.stream();
        let mut shown = stream.push("connect with postgres");
        shown.push_str(&stream.pause());
        assert_eq!(shown, "connect with postgres");
        shown.push_str(&stream.push(&format!("://admin:{password}@db.local and literal-")));
        shown.push_str(&stream.pause());
        assert!(!shown.contains("literal-"), "{shown}");
        shown.push_str(&stream.push("value-9 end"));
        shown.push_str(&stream.finish());

        assert_eq!(
            shown,
            format!("connect with postgres://admin:{REDACTED}@db.local and {REDACTED} end")
        );
    }

    // Construct every secret fixture at runtime by concatenating short parts so
    // no complete token literal ever appears in the repository source.
    fn runtime_github_token() -> String {
        [
            "gh",
            "p_",
            "AbCdEfGhIj",
            "KlMnOpQrSt",
            "UvWxYz0123",
            "456789",
        ]
        .concat()
    }

    fn runtime_github_pat() -> String {
        [
            "github_",
            "pat_",
            "11ABCDEFG",
            "0123456789_",
            "xyzXYZ9876543210",
        ]
        .concat()
    }

    fn runtime_aws_key_id() -> String {
        ["AK", "IA", "IOSF", "ODNN", "7EXA", "MPLE"].concat()
    }

    fn runtime_aws_secret() -> String {
        [
            "wJalr", "XUtnF", "EMI/K", "7MDEN", "G/bPx", "RfiCY", "EXAMP", "LEKEY",
        ]
        .concat()
    }

    fn runtime_jwt() -> String {
        let header = ["eyJ", "hbGciOiJIUzI1NiIs", "InR5cCI6IkpXVCJ9"].concat();
        let payload = ["eyJ", "zdWIiOiIxMjM0NTY3", "ODkwIiwibmFtZSI6IkpvaG4ifQ"].concat();
        let sig = ["SflKxwRJSMeKKF2Q", "T4fwpMeJf36POk6yJV_adQssw5c"].concat();
        format!("{header}.{payload}.{sig}")
    }

    fn runtime_pem_key() -> String {
        let begin = ["-----BEG", "IN RSA PRI", "VATE KEY-----"].concat();
        let body = ["MIIEowIBAAKCAQEA", "0Z3VS5JJcds3xfn/", "ygWyF8PbnGy0AHB7"].concat();
        let end = ["-----EN", "D RSA PRI", "VATE KEY-----"].concat();
        format!("{begin}\n{body}\n{end}")
    }

    fn runtime_db_url() -> (String, String) {
        let pass = ["Sup3r", "S3cr3t", "DbP9ss"].concat();
        let url = format!("postgres://appuser:{pass}@db.internal:5432/kern");
        (url, pass)
    }

    #[test]
    fn redactor_parses_dotenv_and_redacts_env_values_and_test_users() {
        let env_secret = ["kern_env_", "live_secret_", "987654"].concat();
        let quoted_secret = ["quoted_sec", "ret_with_sp", "aces_123"].concat();
        let test_user = ["qa_tester_", "acct@example.test"].concat();
        let test_pass = ["TestUserP", "assw0rd!"].concat();

        let dotenv = format!(
            "# comment\n\
             DEBUG=1\n\
             FLAG=on\n\
             export API_SECRET={env_secret} # inline comment\n\
             QUOTED=\"{quoted_secret}\"\n\
             SESSION_SECRET='single_secret_val'\n"
        );

        let parsed = parse_dotenv_values(&dotenv);
        assert_eq!(parsed.len(), 5);

        let redactor = RedactorBuilder::new()
            .add_dotenv_content(&dotenv)
            .add_test_user(&test_user, &test_pass)
            .build();

        // Debug representation never reveals secret values.
        let dbg = format!("{redactor:?}");
        assert!(!dbg.contains(&env_secret));
        assert!(!dbg.contains(&test_pass));

        let input = format!(
            "flag=1 mode=on key={env_secret} q={quoted_secret} s=single_secret_val user={test_user} pass={test_pass}"
        );
        let output = redactor.redact(&input);
        assert_eq!(
            output,
            "flag=1 mode=on key=[REDACTED] q=[REDACTED] s=[REDACTED] user=[REDACTED] pass=[REDACTED]"
        );
        assert!(!output.contains(&env_secret));
        assert!(!output.contains(&quoted_secret));
        assert!(!output.contains("single_secret_val"));
        assert!(!output.contains(&test_user));
        assert!(!output.contains(&test_pass));
    }

    #[test]
    fn redactor_catches_all_five_builtin_patterns_without_corrupting_normal_text() {
        let gh = runtime_github_token();
        let gh_pat = runtime_github_pat();
        let aws_id = runtime_aws_key_id();
        let aws_sec = runtime_aws_secret();
        let jwt = runtime_jwt();
        let pem = runtime_pem_key();
        let (db_url, db_pass) = runtime_db_url();

        let redactor = Redactor::new();

        // 1. GitHub tokens
        let out_gh = redactor.redact(&format!("auth={gh} pat={gh_pat} ok=hello"));
        assert_eq!(out_gh, "auth=[REDACTED] pat=[REDACTED] ok=hello");

        // 2. AWS access key ID + labeled secret access key
        let out_aws = redactor.redact(&format!(
            "id={aws_id} aws_secret_access_key={aws_sec} ok=yes"
        ));
        assert_eq!(
            out_aws,
            "id=[REDACTED] aws_secret_access_key=[REDACTED] ok=yes"
        );

        // 3. JWT
        let out_jwt = redactor.redact(&format!("Bearer {jwt} end"));
        assert_eq!(out_jwt, "Bearer [REDACTED] end");

        // 4. PEM private key
        let out_pem = redactor.redact(&format!("before\n{pem}\nafter"));
        assert_eq!(out_pem, "before\n[REDACTED]\nafter");

        // 5. URL with password
        let out_url = redactor.redact(&format!("connecting to {db_url} now"));
        assert_eq!(
            out_url,
            "connecting to postgres://appuser:[REDACTED]@db.internal:5432/kern now"
        );
        assert!(!out_url.contains(&db_pass));

        // Normal text without secrets is untouched.
        let clean = "normal log line: https://example.com/path?a=1&b=2 status=200";
        assert_eq!(redactor.redact(clean), clean);
    }

    #[test]
    fn redactor_redacts_json_trees_recursively() {
        let secret = ["my_json_", "secret_tok", "en_777"].concat();
        let redactor = RedactorBuilder::new().add_secret(&secret).build();
        let value = json!({
            "msg": format!("failed with {secret}"),
            "nested": [format!("token={}", runtime_github_token()), 42, true],
            "ok": "plain"
        });
        let redacted = redactor.redact_json(&value);
        assert_eq!(
            redacted,
            json!({
                "msg": "failed with [REDACTED]",
                "nested": ["token=[REDACTED]", 42, true],
                "ok": "plain"
            })
        );
    }

    #[test]
    fn redactor_stream_redacts_secrets_split_across_chunks() {
        let env_secret = ["STREAM_ENV_", "SECRET_VAL_", "ABC123"].concat();
        let gh = runtime_github_token();
        let aws_id = runtime_aws_key_id();
        let jwt = runtime_jwt();
        let pem = runtime_pem_key();
        let (db_url, db_pass) = runtime_db_url();

        let redactor = RedactorBuilder::new().add_secret(&env_secret).build();

        let cases: Vec<(String, Vec<&str>)> = vec![
            (format!("prefix {env_secret} suffix\n"), vec![&env_secret]),
            (format!("gh={gh} done\n"), vec![&gh]),
            (format!("aws={aws_id} done\n"), vec![&aws_id]),
            (format!("jwt={jwt} done\n"), vec![&jwt]),
            (format!("pem:\n{pem}\ndone\n"), vec!["MIIEowIBAAKCAQEA"]),
            (format!("url={db_url} done\n"), vec![&db_pass]),
        ];

        // Split every case at multiple chunk sizes, including 2-chunk splits and
        // tiny 3-byte chunks (spanning across UTF-8-safe ASCII boundaries).
        for (full_text, forbidden) in cases {
            for split_point in [
                full_text.len() / 3,
                full_text.len() / 2,
                (full_text.len() * 2) / 3,
            ] {
                let mut stream = redactor.stream();
                let mut combined = String::new();
                combined.push_str(&stream.push(&full_text[..split_point]));
                combined.push_str(&stream.push(&full_text[split_point..]));
                combined.push_str(&stream.finish());

                assert!(
                    combined.contains(REDACTED),
                    "missing [REDACTED] for split {split_point} in: {combined}"
                );
                for secret in &forbidden {
                    assert!(
                        !combined.contains(secret),
                        "leaked secret for split {split_point} in: {combined}"
                    );
                }
            }

            // Also test multi-chunk streaming (5-byte chunks).
            let mut stream = redactor.stream();
            let mut combined = String::new();
            for chunk in full_text.as_bytes().chunks(5) {
                let part = std::str::from_utf8(chunk).unwrap();
                combined.push_str(&stream.push(part));
            }
            combined.push_str(&stream.finish());
            assert!(combined.contains(REDACTED));
            for secret in &forbidden {
                assert!(
                    !combined.contains(secret),
                    "leaked secret in 5-byte chunks: {combined}"
                );
            }
        }
    }

    #[test]
    fn redactor_stream_handles_multibyte_utf8_chunks() {
        let secret = ["sec_", "utf8_val_", "999"].concat();
        let redactor = RedactorBuilder::new().add_secret(&secret).build();
        let mut stream = redactor.stream();
        let mut out = String::new();
        out.push_str(&stream.push("café — sec_ut"));
        out.push_str(&stream.push("f8_val_999 — ñandú"));
        out.push_str(&stream.finish());
        assert_eq!(out, "café — [REDACTED] — ñandú");
    }

    #[test]
    fn plain_configuration_words_of_a_dotenv_are_not_secrets() {
        let generated = ["k7Qp", "2xVz", "9LmN"].concat();
        let dotenv = format!(
            "DB_NAME=events\n\
             APP_ENV=development\n\
             API_URL=https://api.example.test/v1\n\
             TABLE=travel_planner_db\n\
             DB_PASSWORD=events_pw\n\
             BUILD_ID={generated}\n"
        );
        let redactor = RedactorBuilder::new().add_dotenv_content(&dotenv).build();

        let code = "db.events uses development at https://api.example.test/v1 in travel_planner_db";
        assert_eq!(redactor.redact(code), code);
        // A secret by its name, or by its look, is still hidden.
        assert_eq!(redactor.redact("p=events_pw"), "p=[REDACTED]");
        assert_eq!(redactor.redact(&format!("id={generated}")), "id=[REDACTED]");
    }

    #[test]
    fn redactor_dotenv_skips_trivial_values_and_json_preserves_object_keys() {
        let real_secret = ["my_real_\"quoted\"_\\slash\\_", "secret_99"].concat();
        let dotenv = "DEBUG=true\n\
             WORKERS=false\n\
             EMPTY=null\n\
             MODE=none\n\
             HOST=localhost\n\
             PORT=3000\n\
             DB_PORT=5432\n\
             API_SECRET=\"my_real_\\\"quoted\\\"_\\\\slash\\\\_secret_99\"\n";
        let redactor = RedactorBuilder::new().add_dotenv_content(dotenv).build();

        // Trivial config literals and short ports are NOT registered from .env.
        let untouched = "true false null none localhost 3000 5432";
        assert_eq!(redactor.redact(untouched), untouched);
        assert_eq!(
            redactor.redact(&format!("leaked={real_secret}")),
            "leaked=[REDACTED]"
        );

        // redact_json preserves object keys even when a key matches a registered secret,
        // while redacting nested string values (including ones with JSON-escapable chars).
        let key_redactor = RedactorBuilder::new()
            .add_secret("secret_key_name")
            .add_secret(&real_secret)
            .build();
        let tree = json!({
            "secret_key_name": format!("value={real_secret}"),
            "flag": true,
            "count": 3000,
            "nested": {
                "secret_key_name": "secret_key_name"
            }
        });
        let redacted = key_redactor.redact_json(&tree);
        assert_eq!(
            redacted,
            json!({
                "secret_key_name": "value=[REDACTED]",
                "flag": true,
                "count": 3000,
                "nested": {
                    "secret_key_name": "[REDACTED]"
                }
            })
        );
    }

    #[test]
    fn redactor_stream_exhaustive_byte_by_byte_splits_for_all_patterns_and_delimiters() {
        let gh = runtime_github_token();
        let gh_pat = runtime_github_pat();
        let aws_id = runtime_aws_key_id();
        let aws_sec = runtime_aws_secret();
        let jwt = runtime_jwt();
        let pem = runtime_pem_key();
        let (db_url, db_pass) = runtime_db_url();
        let literal = ["lit_stream_", "boundary_98765"].concat();

        let redactor = RedactorBuilder::new().add_secret(&literal).build();

        let cases: Vec<(String, String)> = vec![
            // Literal secret with various delimiters
            (format!("path/{literal}/end"), literal.clone()),
            // GitHub classic & fine-grained PAT after `/`, `.`, `-`, `:`, `=`
            (format!("path/{gh}/tail"), gh.clone()),
            (format!("repo.{gh_pat}-tail"), gh_pat.clone()),
            // AWS Access Key ID after `.`, `/`, `-`, `:`
            (format!("foo.{aws_id}:bar"), aws_id.clone()),
            (format!("dir/{aws_id}-end"), aws_id.clone()),
            // Labeled AWS Secret Access Key (both `=` and `: ` forms)
            (
                format!("cfg aws_secret_access_key={aws_sec} ok"),
                aws_sec.clone(),
            ),
            (
                format!("cfg \"aws_secret_access_key\": \"{aws_sec}\" ok"),
                aws_sec.clone(),
            ),
            // JWT after `-`, `/`, `:`, space
            (format!("prefix-{jwt} end"), jwt.clone()),
            (format!("auth/{jwt}:ok"), jwt.clone()),
            // URL with password after `=`, `/`, space (including split right after scheme!)
            (format!("url={db_url} ok"), db_pass.clone()),
            (
                format!("connect https://u:{db_pass}@host.local/x"),
                db_pass.clone(),
            ),
            // PEM private key
            (
                format!("before\n{pem}\nafter"),
                "MIIEowIBAAKCAQEA".to_owned(),
            ),
        ];

        for (full_text, secret_needle) in cases {
            let expected = redactor.redact(&full_text);
            assert!(
                expected.contains(REDACTED) && !expected.contains(&secret_needle),
                "non-streaming redact failed on: {full_text} -> {expected}"
            );

            // Test EVERY single 2-chunk byte split position 1..full_text.len().
            for cut in 1..full_text.len() {
                if !full_text.is_char_boundary(cut) {
                    continue;
                }
                let mut stream = redactor.stream();
                let mut combined = String::new();
                combined.push_str(&stream.push(&full_text[..cut]));
                combined.push_str(&stream.push(&full_text[cut..]));
                combined.push_str(&stream.finish());

                assert!(
                    !combined.contains(&secret_needle),
                    "leaked secret at split {cut} for {full_text:?}: got {combined:?}"
                );
                assert_eq!(
                    combined, expected,
                    "streaming mismatch at split {cut} for {full_text:?}"
                );
            }

            // Also test 1-byte-at-a-time streaming.
            let mut stream = redactor.stream();
            let mut byte_by_byte = String::new();
            for ch in full_text.chars() {
                let mut buf = [0_u8; 4];
                byte_by_byte.push_str(&stream.push(ch.encode_utf8(&mut buf)));
            }
            byte_by_byte.push_str(&stream.finish());
            assert_eq!(
                byte_by_byte, expected,
                "1-char streaming mismatch for {full_text:?}"
            );
        }
    }
}
