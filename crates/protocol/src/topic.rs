//! Subscription topics.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use specta::Type;

const SYSTEM: &str = "system";
const FEATURE_PREFIX: &str = "feature:";
const CHAT_PREFIX: &str = "chat:";

/// A subscription topic: `system`, `feature:<id>`, or `chat:<id>` with a non-empty id.
/// On the wire (and in TypeScript) it is a plain string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(try_from = "String", into = "String")]
#[specta(type = String)]
pub enum Topic {
    System,
    Feature(String),
    Chat(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TopicError {
    #[error("topic must not be empty")]
    Empty,
    #[error("feature topic needs an id: `feature:<id>`")]
    EmptyFeatureId,
    #[error("chat topic needs an id: `chat:<id>`")]
    EmptyChatId,
    #[error("unknown topic: expected `system`, `feature:<id>` or `chat:<id>`")]
    Unknown,
}

impl FromStr for Topic {
    type Err = TopicError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(TopicError::Empty);
        }
        if value == SYSTEM {
            return Ok(Topic::System);
        }
        if let Some(id) = value.strip_prefix(FEATURE_PREFIX) {
            return if id.is_empty() {
                Err(TopicError::EmptyFeatureId)
            } else {
                Ok(Topic::Feature(id.to_owned()))
            };
        }
        if let Some(id) = value.strip_prefix(CHAT_PREFIX) {
            return if id.is_empty() {
                Err(TopicError::EmptyChatId)
            } else {
                Ok(Topic::Chat(id.to_owned()))
            };
        }
        Err(TopicError::Unknown)
    }
}

impl TryFrom<String> for Topic {
    type Error = TopicError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Topic::System => f.write_str(SYSTEM),
            Topic::Feature(id) => write!(f, "{FEATURE_PREFIX}{id}"),
            Topic::Chat(id) => write!(f, "{CHAT_PREFIX}{id}"),
        }
    }
}

impl From<Topic> for String {
    fn from(topic: Topic) -> Self {
        topic.to_string()
    }
}
