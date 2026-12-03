use std::fmt;
use std::io::{self, Write};
use std::path::Path;

use kern_core::format_rfc3339_ms;
use protocol::{LogLevel, SystemLogParams};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt as tracing_fmt};

use crate::error::KerndError;
use crate::events::EventBus;
use crate::secrets::SecretRegistry;

/// File name prefix of the log files; the appender adds the date suffix.
pub const LOG_FILE_PREFIX: &str = "kernd.log";

/// Logs to a daily-rotated file and to stderr with default redaction.
pub fn init(logs_dir: &Path) -> Result<WorkerGuard, KerndError> {
    init_with_sinks(logs_dir, SecretRegistry::new(), EventBus::new())
}

/// Logs to a daily-rotated file and to stderr, redacting every line through
/// `secrets` and publishing redacted `system.log` notifications on `events`.
/// Nothing is written to stdout, which is reserved for the `ready` line.
pub fn init_with_sinks(
    logs_dir: &Path,
    secrets: SecretRegistry,
    events: EventBus,
) -> Result<WorkerGuard, KerndError> {
    std::fs::create_dir_all(logs_dir)?;
    let appender = tracing_appender::rolling::daily(logs_dir, LOG_FILE_PREFIX);
    let (file_writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let redacted_file = RedactingMakeWriter {
        inner: file_writer,
        secrets: secrets.clone(),
    };
    let redacted_stderr = RedactingMakeWriter {
        inner: io::stderr,
        secrets: secrets.clone(),
    };
    let ws_layer = NotificationLogLayer { secrets, events };

    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_fmt::layer()
                .with_writer(redacted_file)
                .with_ansi(false),
        )
        .with(tracing_fmt::layer().with_writer(redacted_stderr))
        .with(ws_layer)
        .try_init()
        .map_err(|err| KerndError::Logging(err.to_string()))?;
    Ok(guard)
}

#[derive(Clone)]
struct RedactingMakeWriter<M> {
    inner: M,
    secrets: SecretRegistry,
}

impl<'a, M> MakeWriter<'a> for RedactingMakeWriter<M>
where
    M: MakeWriter<'a>,
{
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.inner.make_writer(),
            secrets: self.secrets.clone(),
            buffer: Vec::new(),
        }
    }
}

struct RedactingWriter<W: Write> {
    inner: W,
    secrets: SecretRegistry,
    buffer: Vec<u8>,
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer()?;
        self.inner.flush()
    }
}

impl<W: Write> RedactingWriter<W> {
    fn flush_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&self.buffer);
        let safe = self.secrets.redact(&text);
        self.buffer.clear();
        self.inner.write_all(safe.as_bytes())
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush_buffer();
    }
}

/// Tracing layer that publishes redacted `system.log` notifications on `Topic::System`.
struct NotificationLogLayer {
    secrets: SecretRegistry,
    events: EventBus,
}

impl<S: Subscriber> Layer<S> for NotificationLogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let level = match *meta.level() {
            Level::TRACE => LogLevel::Trace,
            Level::DEBUG => LogLevel::Debug,
            Level::INFO => LogLevel::Info,
            Level::WARN => LogLevel::Warn,
            Level::ERROR => LogLevel::Error,
        };

        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);

        let message = self.secrets.redact(&visitor.into_message());
        let target = self.secrets.redact(meta.target());
        let now_ms = i64::try_from(
            time::OffsetDateTime::now_utc()
                .unix_timestamp_nanos()
                .div_euclid(1_000_000),
        )
        .unwrap_or(0);
        let timestamp =
            format_rfc3339_ms(now_ms).unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_owned());

        self.events.publish_system_log(SystemLogParams {
            level,
            message,
            target,
            timestamp,
        });
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: Option<String>,
    fields: Vec<String>,
}

impl MessageVisitor {
    fn into_message(self) -> String {
        match (self.message, self.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} {}", self.fields.join(" ")),
            (None, false) => self.fields.join(" "),
            (None, true) => String::new(),
        }
    }
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = Some(format!("{value:?}"));
        } else {
            self.fields.push(format!("{}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_owned());
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }
}
