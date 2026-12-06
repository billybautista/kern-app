//! Incremental UTF-8 decoder for PTY and verification byte streams.

/// Holds an incomplete UTF-8 sequence until the next chunk completes it.
#[derive(Debug, Default)]
pub struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() && self.pending.is_empty() {
            return String::new();
        }
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            if self.pending.is_empty() {
                break;
            }
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    out.push_str(text);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    if valid > 0 {
                        let text = std::str::from_utf8(&self.pending[..valid]).unwrap_or("");
                        out.push_str(text);
                        self.pending.drain(..valid);
                    }
                    match err.error_len() {
                        Some(len) => {
                            let drop_len = len.min(self.pending.len()).max(1);
                            self.pending.drain(..drop_len.min(self.pending.len()));
                            out.push('\u{FFFD}');
                        }
                        None => break,
                    }
                }
            }
        }
        out
    }

    /// Flushes a trailing incomplete sequence as U+FFFD.
    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            String::new()
        } else {
            self.pending.clear();
            "\u{FFFD}".to_owned()
        }
    }
}
