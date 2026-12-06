//! Bounded in-memory scrollback with monotonic sequence numbers.

use std::collections::VecDeque;

use protocol::TerminalChunk;

/// Retained output per session. Older bytes are dropped once this is exceeded.
pub const MAX_RETAINED_BYTES: usize = 256 * 1024;
/// Maximum bytes returned by one `terminal.read`.
pub const PAGE_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredChunk {
    seq: u64,
    text: String,
}

#[derive(Debug)]
pub struct Scrollback {
    chunks: VecDeque<StoredChunk>,
    next_seq: u64,
    retained: usize,
    max_bytes: usize,
    /// Highest sequence that is no longer intact. `0` when nothing was trimmed.
    lost_through: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollPage {
    pub chunks: Vec<TerminalChunk>,
    pub next_seq: u64,
    pub truncated: bool,
    pub has_more: bool,
}

impl Scrollback {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            next_seq: 1,
            retained: 0,
            max_bytes: max_bytes.max(1),
            lost_through: 0,
        }
    }

    pub fn append(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.retained = self.retained.saturating_add(text.len());
        self.chunks.push_back(StoredChunk { seq, text });
        self.trim();
    }

    pub fn read(&self, after_seq: Option<u64>, page_bytes: usize) -> ScrollPage {
        let cursor = after_seq.unwrap_or(0);
        let truncated = cursor < self.lost_through;
        let start_after = if truncated { 0 } else { cursor };
        let budget = page_bytes.max(1);
        let mut chunks = Vec::new();
        let mut used = 0usize;
        let mut stopped_early = false;
        for chunk in &self.chunks {
            if chunk.seq <= start_after {
                continue;
            }
            if !chunks.is_empty() && used.saturating_add(chunk.text.len()) > budget {
                stopped_early = true;
                break;
            }
            used = used.saturating_add(chunk.text.len());
            chunks.push(TerminalChunk {
                seq: chunk.seq,
                text: chunk.text.clone(),
            });
        }
        let next_seq = chunks.last().map(|chunk| chunk.seq).unwrap_or_else(|| {
            if self.next_seq == 1 {
                0
            } else {
                cursor.max(self.next_seq.saturating_sub(1))
            }
        });
        ScrollPage {
            chunks,
            next_seq,
            truncated,
            has_more: stopped_early,
        }
    }

    fn trim(&mut self) {
        while self.retained > self.max_bytes {
            if self.chunks.len() <= 1 {
                let Some(only) = self.chunks.front_mut() else {
                    self.retained = 0;
                    break;
                };
                let overflow = self.retained - self.max_bytes;
                let mut cut = overflow.min(only.text.len());
                while cut < only.text.len() && !only.text.is_char_boundary(cut) {
                    cut += 1;
                }
                if cut >= only.text.len() {
                    only.text.clear();
                } else if cut > 0 {
                    only.text.replace_range(..cut, "");
                }
                self.retained = only.text.len();
                self.lost_through = self.lost_through.max(only.seq);
                break;
            }
            if let Some(old) = self.chunks.pop_front() {
                self.retained = self.retained.saturating_sub(old.text.len());
                self.lost_through = self.lost_through.max(old.seq);
            } else {
                break;
            }
        }
    }
}

impl Default for Scrollback {
    fn default() -> Self {
        Self::new(MAX_RETAINED_BYTES)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn f14a_ac8_cursor_reports_only_newer_chunks_until_history_is_trimmed() {
        let mut scrollback = Scrollback::new(8);
        scrollback.append("aaaa".to_owned());
        scrollback.append("bbbb".to_owned());
        scrollback.append("cccc".to_owned());

        let full = scrollback.read(None, 100);
        assert!(full.truncated);
        let combined: String = full
            .chunks
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect();
        assert!(!combined.contains("aaaa"));
        assert!(combined.contains("bbbb") || combined.contains("cccc"));

        let cursor = full.next_seq;
        scrollback.append("dddd".to_owned());
        let next = scrollback.read(Some(cursor), 100);
        assert!(!next.truncated);
        let more: String = next
            .chunks
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect();
        assert_eq!(more, "dddd");
        assert!(next.chunks.iter().all(|chunk| chunk.seq > cursor));

        let again = scrollback.read(Some(next.next_seq), 100);
        assert!(again.chunks.is_empty());
        assert!(!again.has_more);
    }

    #[test]
    fn read_pages_when_the_retained_history_exceeds_one_response() {
        let mut scrollback = Scrollback::new(100);
        scrollback.append("0123456789".to_owned());
        scrollback.append("abcdefghij".to_owned());
        let first = scrollback.read(None, 10);
        assert!(first.has_more);
        assert_eq!(first.chunks.len(), 1);
        let second = scrollback.read(Some(first.next_seq), 10);
        assert!(!second.has_more);
        assert_eq!(second.chunks[0].text, "abcdefghij");
        assert!(!second.truncated);
    }
}
