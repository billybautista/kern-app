//! How a running `kernd` is found: the endpoint file in its data dir and the
//! answer a second `kernd` prints when the data dir is already taken.
//!
//! These are file and stdout formats, not requests, so they have no generated
//! TypeScript types. The token is a secret: never log or print an
//! [`EndpointFile`].

use std::fmt;

use serde::{Deserialize, Serialize};

/// Name of the endpoint file inside the data dir.
pub const ENDPOINT_FILE_NAME: &str = "kernd-endpoint.json";

/// Exit code of a `kernd` that found another one on its data dir.
pub const EXIT_ALREADY_RUNNING: u8 = 75;

/// Contents of the endpoint file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

impl fmt::Debug for EndpointFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EndpointFile")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .field("pid", &self.pid)
            .field("version", &self.version)
            .finish()
    }
}

/// The single stdout line of a `kernd` that exits with [`EXIT_ALREADY_RUNNING`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlreadyRunning {
    pub already_running: bool,
    /// Version of the `kernd` that was refused, not of the running one.
    pub version: String,
    pub endpoint_file: String,
}
