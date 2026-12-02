use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

use crate::error::KerndError;

/// File name prefix of the log files; the appender adds the date suffix.
pub const LOG_FILE_PREFIX: &str = "kernd.log";

/// Logs to a daily-rotated file and to stderr. Nothing is written to stdout,
/// which is reserved for the `ready` line.
///
/// stderr is always on in F-03; it becomes development-only once there is a
/// packaged mode (F-06). The returned guard must live until the process exits
/// so buffered lines are flushed.
pub fn init(logs_dir: &Path) -> Result<WorkerGuard, KerndError> {
    std::fs::create_dir_all(logs_dir)?;
    let appender = tracing_appender::rolling::daily(logs_dir, LOG_FILE_PREFIX);
    let (file_writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_writer(file_writer).with_ansi(false))
        .with(fmt::layer().with_writer(std::io::stderr))
        .try_init()
        .map_err(|err| KerndError::Logging(err.to_string()))?;
    Ok(guard)
}
