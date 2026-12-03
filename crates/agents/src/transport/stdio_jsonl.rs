//! Line-delimited JSON transport over stdio with a strict per-line byte limit.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::AgentError;

/// Default maximum line length (4 MiB) accepted by [`StdioJsonlReader`].
pub const DEFAULT_MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Bounded line-delimited JSON reader.
///
/// Uses `fill_buf`/`consume` so a malicious or broken child can never force
/// unbounded memory allocation by emitting a line without a newline.
pub struct StdioJsonlReader<R> {
    reader: BufReader<R>,
    max_line_bytes: usize,
}

impl<R: AsyncRead + Unpin> StdioJsonlReader<R> {
    pub fn new(reader: R, max_line_bytes: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            max_line_bytes: max_line_bytes.max(1),
        }
    }

    pub fn max_line_bytes(&self) -> usize {
        self.max_line_bytes
    }

    /// Reads the next raw line (without trailing `\n` or `\r\n`), returning
    /// `Ok(None)` at EOF or [`AgentError::LineTooLong`] if the line exceeds
    /// `max_line_bytes`.
    pub async fn read_line_bounded(&mut self) -> Result<Option<String>, AgentError> {
        let mut buf = Vec::new();
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                if buf.len() > self.max_line_bytes {
                    return Err(AgentError::LineTooLong {
                        limit: self.max_line_bytes,
                        actual: buf.len(),
                    });
                }
                let line = String::from_utf8(buf).map_err(|err| {
                    AgentError::Protocol(format!("non-UTF-8 line on stdio: {err}"))
                })?;
                return Ok(Some(line));
            }

            if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
                let mut chunk = &available[..newline_pos];
                if chunk.last() == Some(&b'\r') {
                    chunk = &chunk[..chunk.len() - 1];
                }
                let total_len = buf.len() + chunk.len();
                let to_consume = newline_pos + 1;
                if total_len > self.max_line_bytes {
                    self.reader.consume(to_consume);
                    return Err(AgentError::LineTooLong {
                        limit: self.max_line_bytes,
                        actual: total_len,
                    });
                }
                buf.extend_from_slice(chunk);
                self.reader.consume(to_consume);
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                let line = String::from_utf8(buf).map_err(|err| {
                    AgentError::Protocol(format!("non-UTF-8 line on stdio: {err}"))
                })?;
                return Ok(Some(line));
            }

            let avail_len = available.len();
            // Allow one extra byte in case the final byte before `\n` is `\r`.
            if buf.len() + avail_len > self.max_line_bytes + 1 {
                let actual = buf.len() + avail_len;
                self.reader.consume(avail_len);
                return Err(AgentError::LineTooLong {
                    limit: self.max_line_bytes,
                    actual,
                });
            }
            buf.extend_from_slice(available);
            self.reader.consume(avail_len);
        }
    }

    /// Reads and deserializes the next non-empty JSON line.
    pub async fn read_json<T: DeserializeOwned>(&mut self) -> Result<Option<T>, AgentError> {
        loop {
            let Some(line) = self.read_line_bounded().await? else {
                return Ok(None);
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let value = serde_json::from_str::<T>(trimmed)?;
            return Ok(Some(value));
        }
    }

    /// Reads the next non-empty JSON line as a dynamic [`Value`].
    pub async fn read_value(&mut self) -> Result<Option<Value>, AgentError> {
        self.read_json::<Value>().await
    }
}

/// Line-delimited JSON writer.
pub struct StdioJsonlWriter<W> {
    writer: W,
}

impl<W: AsyncWrite + Unpin> StdioJsonlWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    /// Serializes `value` as a single JSON line terminated by `\n` and flushes.
    pub async fn write_json<T: Serialize>(&mut self, value: &T) -> Result<(), AgentError> {
        let mut encoded = serde_json::to_string(value)?;
        encoded.push('\n');
        self.writer.write_all(encoded.as_bytes()).await?;
        self.writer.flush().await?;
        Ok(())
    }

    pub async fn shutdown(&mut self) -> Result<(), AgentError> {
        self.writer.shutdown().await?;
        Ok(())
    }
}

/// Bidirectional bounded JSONL transport over stdio.
pub struct StdioJsonl<R, W> {
    reader: StdioJsonlReader<R>,
    writer: StdioJsonlWriter<W>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> StdioJsonl<R, W> {
    pub fn new(reader: R, writer: W, max_line_bytes: usize) -> Self {
        Self {
            reader: StdioJsonlReader::new(reader, max_line_bytes),
            writer: StdioJsonlWriter::new(writer),
        }
    }

    pub fn into_split(self) -> (StdioJsonlReader<R>, StdioJsonlWriter<W>) {
        (self.reader, self.writer)
    }

    pub async fn read_line_bounded(&mut self) -> Result<Option<String>, AgentError> {
        self.reader.read_line_bounded().await
    }

    pub async fn read_json<T: DeserializeOwned>(&mut self) -> Result<Option<T>, AgentError> {
        self.reader.read_json().await
    }

    pub async fn read_value(&mut self) -> Result<Option<Value>, AgentError> {
        self.reader.read_value().await
    }

    pub async fn write_json<T: Serialize>(&mut self, value: &T) -> Result<(), AgentError> {
        self.writer.write_json(value).await
    }
}
