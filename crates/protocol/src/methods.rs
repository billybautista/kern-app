//! Requests: method names, params and results.

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;

use crate::topic::Topic;

pub const HANDSHAKE: &str = "handshake";
pub const PING: &str = "ping";
pub const SYSTEM_INFO: &str = "system.info";
pub const SUBSCRIBE: &str = "subscribe";
pub const UNSUBSCRIBE: &str = "unsubscribe";

/// Every request method name.
pub const ALL: [&str; 5] = [HANDSHAKE, PING, SYSTEM_INFO, SUBSCRIBE, UNSUBSCRIBE];

/// A request method: its wire name and its params/result types.
pub trait Method {
    const NAME: &'static str;
    type Params: Type;
    type Result: Type;
}

pub struct Handshake;
pub struct Ping;
pub struct SystemInfo;
pub struct Subscribe;
pub struct Unsubscribe;

impl Method for Handshake {
    const NAME: &'static str = HANDSHAKE;
    type Params = HandshakeParams;
    type Result = HandshakeResult;
}

impl Method for Ping {
    const NAME: &'static str = PING;
    type Params = EmptyParams;
    type Result = Pong;
}

impl Method for SystemInfo {
    const NAME: &'static str = SYSTEM_INFO;
    type Params = EmptyParams;
    type Result = SystemInfoResult;
}

impl Method for Subscribe {
    const NAME: &'static str = SUBSCRIBE;
    type Params = SubscriptionParams;
    type Result = SubscriptionResult;
}

impl Method for Unsubscribe {
    const NAME: &'static str = UNSUBSCRIBE;
    type Params = SubscriptionParams;
    type Result = SubscriptionResult;
}

/// Optional identification of the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeParams {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeResult {
    pub protocol_version: u32,
    /// Version of kernd.
    pub server_version: String,
}

/// Returned in the `data` of the version-mismatch error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolVersionMismatchData {
    pub supported_version: u32,
    pub received_version: u32,
}

/// Params of methods that take none. Accepts `null` and `{}` (the caller
/// treats absent params as `null`) and rejects anything else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Type)]
pub struct EmptyParams {}

impl<'de> Deserialize<'de> for EmptyParams {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EmptyVisitor;

        impl<'de> Visitor<'de> for EmptyVisitor {
            type Value = EmptyParams;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("no params, null or an empty object")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(EmptyParams {})
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(EmptyParams {})
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                if map.next_key::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("params must be empty"));
                }
                Ok(EmptyParams {})
            }
        }

        deserializer.deserialize_any(EmptyVisitor)
    }
}

/// Result of `ping`: the literal `"pong"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Pong {
    #[serde(rename = "pong")]
    Pong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfoResult {
    /// Version of kernd.
    pub version: String,
    pub protocol_version: u32,
    /// Absolute path of the data directory.
    pub data_dir: String,
    /// Absolute path of the logs directory (`<dataDir>/logs`).
    pub logs_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionParams {
    pub topic: Topic,
}

/// The topics the connection is subscribed to after the call, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionResult {
    pub topics: Vec<Topic>,
}
