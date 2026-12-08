use crate::args::exit;
use crate::connection::ConnectionError;
use protocol::ErrorCode;

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Failed(String),
}

impl CliError {
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Unavailable(_) => exit::UNAVAILABLE,
            Self::NotFound(_) => exit::NOT_FOUND,
            Self::Failed(_) => exit::FAILED,
        }
    }
}

impl From<ConnectionError> for CliError {
    fn from(err: ConnectionError) -> Self {
        match err {
            ConnectionError::Rejected { code, message }
                if code == i64::from(ErrorCode::NotFound.code()) =>
            {
                Self::NotFound(crate::terminal_text::clean_line(&message))
            }
            ConnectionError::Rejected { message, .. } => {
                Self::Failed(crate::terminal_text::clean_line(&message))
            }
            ConnectionError::Closed | ConnectionError::Timeout | ConnectionError::Connect(_) => {
                Self::Unavailable(err.to_string())
            }
            other => Self::Failed(other.to_string()),
        }
    }
}
