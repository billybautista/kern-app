//! One `kernd` per data dir: an exclusive lock held for the process life, and
//! the endpoint file that tells clients where to connect.
//!
//! The OS drops the lock when the process dies, so a crashed `kernd` never
//! leaves a stale lock. A crashed `kernd` can leave a stale endpoint file; the
//! next one removes it as soon as it holds the lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use protocol::{AlreadyRunning, ENDPOINT_FILE_NAME, EndpointFile};

use crate::VERSION;

pub const LOCK_FILE_NAME: &str = "kernd.lock";

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("another kernd already runs on this data dir")]
    AlreadyRunning,
    #[error("could not lock the data dir: {0}")]
    Io(#[from] io::Error),
}

/// The exclusive lock of a data dir. Dropping it releases the lock.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    /// Takes the lock without touching anything else in the data dir, except
    /// creating the dir and the lock file when they are missing.
    pub fn acquire(data_dir: &Path) -> Result<Self, InstanceError> {
        std::fs::create_dir_all(data_dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(data_dir.join(LOCK_FILE_NAME))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(InstanceError::AlreadyRunning),
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
        // Holding the lock proves no live kernd wrote this file.
        remove_endpoint(data_dir);
        Ok(Self { _file: file })
    }
}

pub fn endpoint_path(data_dir: &Path) -> PathBuf {
    data_dir.join(ENDPOINT_FILE_NAME)
}

/// The one stdout line of a `kernd` that found the data dir taken.
pub fn already_running_line(data_dir: &Path) -> String {
    let answer = AlreadyRunning {
        already_running: true,
        version: VERSION.to_owned(),
        endpoint_file: endpoint_path(data_dir).to_string_lossy().into_owned(),
    };
    serde_json::to_string(&answer).unwrap_or_else(|_| r#"{"alreadyRunning":true}"#.to_owned())
}

/// Writes the endpoint file atomically, with mode 0600 from its creation.
pub fn write_endpoint(data_dir: &Path, endpoint: &EndpointFile) -> io::Result<()> {
    let target = endpoint_path(data_dir);
    let staging = data_dir.join(format!("{ENDPOINT_FILE_NAME}.tmp"));
    let _ = std::fs::remove_file(&staging);
    let body = serde_json::to_vec(endpoint).map_err(io::Error::other)?;
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staging)?;
        file.write_all(&body)?;
        file.sync_all()
    })();
    if let Err(err) = written {
        let _ = std::fs::remove_file(&staging);
        return Err(err);
    }
    std::fs::rename(&staging, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&staging);
    })
}

pub fn remove_endpoint(data_dir: &Path) {
    let _ = std::fs::remove_file(endpoint_path(data_dir));
}

/// Removes the endpoint file when dropped, on every way out of `run`.
#[derive(Debug)]
pub struct EndpointGuard {
    data_dir: PathBuf,
}

impl EndpointGuard {
    pub fn publish(data_dir: &Path, endpoint: &EndpointFile) -> io::Result<Self> {
        write_endpoint(data_dir, endpoint)?;
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
        })
    }
}

impl Drop for EndpointGuard {
    fn drop(&mut self) {
        remove_endpoint(&self.data_dir);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn endpoint() -> EndpointFile {
        EndpointFile {
            port: 4242,
            token: "secret-token".into(),
            pid: 7,
            version: "0.0.1".into(),
        }
    }

    #[test]
    fn second_lock_on_the_same_dir_is_refused_until_the_first_drops() {
        let dir = tempfile::tempdir().unwrap();
        let first = InstanceLock::acquire(dir.path()).unwrap();
        assert!(matches!(
            InstanceLock::acquire(dir.path()),
            Err(InstanceError::AlreadyRunning)
        ));
        drop(first);
        // A child forked by a parallel test holds the lock until it execs.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match InstanceLock::acquire(dir.path()) {
                Ok(_) => break,
                Err(err) => {
                    assert!(std::time::Instant::now() < deadline, "{err}");
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn acquiring_removes_a_stale_endpoint_but_a_refused_lock_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        write_endpoint(dir.path(), &endpoint()).unwrap();
        let first = InstanceLock::acquire(dir.path()).unwrap();
        assert!(!endpoint_path(dir.path()).exists());
        write_endpoint(dir.path(), &endpoint()).unwrap();
        assert!(InstanceLock::acquire(dir.path()).is_err());
        assert!(endpoint_path(dir.path()).exists());
        drop(first);
    }

    #[test]
    fn endpoint_file_is_private_complete_and_removed_by_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let guard = EndpointGuard::publish(dir.path(), &endpoint()).unwrap();
        let path = endpoint_path(dir.path());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let read: EndpointFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read, endpoint());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        drop(guard);
        assert!(!path.exists());
    }

    #[test]
    fn already_running_line_has_no_token() {
        let line = already_running_line(Path::new("/data"));
        let parsed: AlreadyRunning = serde_json::from_str(&line).unwrap();
        assert!(parsed.already_running);
        assert!(parsed.endpoint_file.ends_with(ENDPOINT_FILE_NAME));
        assert!(!line.contains("token"));
    }
}
