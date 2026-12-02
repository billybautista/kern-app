//! JSON-RPC dispatch for one WebSocket connection, built on the `protocol`
//! crate. It is pure: it turns incoming frames into [`Outcome`]s and never
//! touches the socket.

use std::collections::BTreeSet;
use std::path::PathBuf;

use protocol::methods::{self, Method, Ping, Pong};
use protocol::{
    ErrorResponse, HandshakeParams, HandshakeResult, Incoming, PROTOCOL_VERSION, RequestId,
    RpcError, SubscriptionParams, SubscriptionResult, SuccessResponse, SystemInfoResult, Topic,
    classify,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::VERSION;

/// Used when serializing a response fails, so the client still gets valid JSON.
const SERIALIZE_FALLBACK: &str = r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"failed to serialize response"}}"#;

/// Facts about the running daemon that `system.info` reports.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
}

/// What the socket loop must do with a handled frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Send this text.
    Reply(String),
    /// Send nothing (client notifications are never answered).
    Silent,
    /// Send this text, then close the socket.
    ReplyAndClose(String),
}

/// State of one connection: the handshake and the subscribed topics.
#[derive(Debug, Default)]
pub struct Connection {
    handshaken: bool,
    topics: BTreeSet<Topic>,
}

/// The outcome of dispatching one request.
enum Dispatched {
    Ok(Value),
    Err(RpcError),
    /// Error after which the connection must close.
    Fatal(RpcError),
}

impl From<RpcError> for Dispatched {
    fn from(error: RpcError) -> Self {
        Dispatched::Err(error)
    }
}

fn to_text<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| SERIALIZE_FALLBACK.to_owned())
}

fn error_text(id: Option<RequestId>, error: RpcError) -> String {
    to_text(&ErrorResponse::new(id, error))
}

/// Absent params count as `null`; a wrong shape is `-32602`. Positional
/// (array) params are never accepted: every method takes named params.
fn parse_params<P: DeserializeOwned>(params: Option<Value>) -> Result<P, RpcError> {
    let params = params.unwrap_or(Value::Null);
    if params.is_array() {
        return Err(RpcError::invalid_params("params must be an object"));
    }
    serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid params: {err}")))
}

fn to_value<T: Serialize>(value: &T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|_| RpcError::internal_error("failed to serialize response"))
}

impl Connection {
    /// Handle one text frame.
    pub fn handle_text(&mut self, text: &str, info: &ServerInfo) -> Outcome {
        match classify(text) {
            Incoming::Invalid(response) => Outcome::Reply(to_text(&response)),
            Incoming::Notification { .. } => Outcome::Silent,
            Incoming::Request { id, method, params } => {
                match self.dispatch(&method, params, info) {
                    Dispatched::Ok(result) => {
                        Outcome::Reply(to_text(&SuccessResponse::new(id, result)))
                    }
                    Dispatched::Err(error) => Outcome::Reply(error_text(Some(id), error)),
                    Dispatched::Fatal(error) => Outcome::ReplyAndClose(error_text(Some(id), error)),
                }
            }
        }
    }

    /// Handle a binary frame: only text JSON is supported.
    pub fn handle_binary(&mut self) -> Outcome {
        Outcome::Reply(to_text(&ErrorResponse::parse_error_binary()))
    }

    fn dispatch(&mut self, method: &str, params: Option<Value>, info: &ServerInfo) -> Dispatched {
        if method != methods::HANDSHAKE && !self.handshaken {
            return RpcError::handshake_required().into();
        }
        match self.run(method, params, info) {
            Ok(dispatched) => dispatched,
            Err(error) => Dispatched::Err(error),
        }
    }

    fn run(
        &mut self,
        method: &str,
        params: Option<Value>,
        info: &ServerInfo,
    ) -> Result<Dispatched, RpcError> {
        let result = match method {
            methods::HANDSHAKE => {
                if self.handshaken {
                    return Err(RpcError::handshake_already_completed());
                }
                let params: HandshakeParams = parse_params(params)?;
                if params.protocol_version != PROTOCOL_VERSION {
                    return Ok(Dispatched::Fatal(RpcError::protocol_version_mismatch(
                        params.protocol_version,
                    )));
                }
                self.handshaken = true;
                to_value(&HandshakeResult {
                    protocol_version: PROTOCOL_VERSION,
                    server_version: VERSION.to_owned(),
                })?
            }
            methods::PING => {
                parse_params::<<Ping as Method>::Params>(params)?;
                to_value(&Pong::Pong)?
            }
            methods::SYSTEM_INFO => {
                parse_params::<<methods::SystemInfo as Method>::Params>(params)?;
                to_value(&SystemInfoResult {
                    version: VERSION.to_owned(),
                    protocol_version: PROTOCOL_VERSION,
                    data_dir: info.data_dir.to_string_lossy().into_owned(),
                    logs_dir: info.logs_dir.to_string_lossy().into_owned(),
                })?
            }
            methods::SUBSCRIBE => {
                let params: SubscriptionParams = parse_params(params)?;
                self.topics.insert(params.topic);
                to_value(&self.subscriptions())?
            }
            methods::UNSUBSCRIBE => {
                let params: SubscriptionParams = parse_params(params)?;
                self.topics.remove(&params.topic);
                to_value(&self.subscriptions())?
            }
            other => return Err(RpcError::method_not_found(other)),
        };
        Ok(Dispatched::Ok(result))
    }

    fn subscriptions(&self) -> SubscriptionResult {
        SubscriptionResult {
            topics: self.topics.iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info() -> ServerInfo {
        ServerInfo {
            data_dir: PathBuf::from("/data/Application Support/Kern"),
            logs_dir: PathBuf::from("/data/Application Support/Kern/logs"),
        }
    }

    fn reply(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("expected Reply, got {other:?}"),
        }
    }

    fn send(connection: &mut Connection, text: &str) -> Value {
        reply(connection.handle_text(text, &info()))
    }

    fn ready() -> Connection {
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            &json!({"jsonrpc":"2.0","id":0,"method":"handshake","params":{"protocolVersion":PROTOCOL_VERSION}}).to_string(),
        );
        assert_eq!(
            response["result"]["protocolVersion"],
            json!(PROTOCOL_VERSION)
        );
        connection
    }

    #[test]
    fn handshake_succeeds_with_the_exact_version() {
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":"h","method":"handshake","params":{"protocolVersion":1,"client":{"name":"t","version":"1"}}}"#,
        );
        assert_eq!(
            response,
            json!({"jsonrpc":"2.0","id":"h","result":{"protocolVersion":1,"serverVersion":VERSION}})
        );
    }

    #[test]
    fn requests_before_the_handshake_are_rejected_and_the_connection_stays_open() {
        let mut connection = Connection::default();
        for method in ["ping", "system.info", "subscribe", "unsubscribe", "nope"] {
            let response = send(
                &mut connection,
                &json!({"jsonrpc":"2.0","id":5,"method":method}).to_string(),
            );
            assert_eq!(response["id"], json!(5));
            assert_eq!(response["error"]["code"], json!(-32000), "{method}");
        }
        // Still usable: the handshake works afterwards.
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":1}}"#,
        );
        assert!(response.get("result").is_some());
    }

    #[test]
    fn wrong_version_replies_with_supported_version_and_closes() {
        let mut connection = Connection::default();
        let outcome = connection.handle_text(
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":99}}"#,
            &info(),
        );
        let Outcome::ReplyAndClose(text) = outcome else {
            panic!("expected ReplyAndClose, got {outcome:?}");
        };
        let response: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(response["error"]["code"], json!(-32001));
        assert_eq!(
            response["error"]["data"],
            json!({"supportedVersion":PROTOCOL_VERSION,"receivedVersion":99})
        );
        assert_eq!(response["id"], json!(1));
    }

    #[test]
    fn invalid_handshake_params_do_not_count_as_a_handshake() {
        for params in [
            json!({}),
            json!({"protocolVersion":"1"}),
            json!({"protocolVersion":1.5}),
            json!({"protocolVersion":-1}),
            json!(null),
            json!([1]),
        ] {
            let mut connection = Connection::default();
            let response = send(
                &mut connection,
                &json!({"jsonrpc":"2.0","id":1,"method":"handshake","params":params}).to_string(),
            );
            assert_eq!(response["error"]["code"], json!(-32602), "{params}");
            let response = send(
                &mut connection,
                r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            );
            assert_eq!(response["error"]["code"], json!(-32000));
        }
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake"}"#,
        );
        assert_eq!(response["error"]["code"], json!(-32602));
    }

    #[test]
    fn second_handshake_is_rejected() {
        let mut connection = ready();
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":2,"method":"handshake","params":{"protocolVersion":1}}"#,
        );
        assert_eq!(response["error"]["code"], json!(-32002));
        // The connection is still usable.
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        );
        assert_eq!(response["result"], json!("pong"));
    }

    #[test]
    fn ping_accepts_absent_null_and_empty_params() {
        let mut connection = ready();
        for text in [
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":null}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{}}"#,
        ] {
            assert_eq!(
                send(&mut connection, text),
                json!({"jsonrpc":"2.0","id":1,"result":"pong"}),
                "{text}"
            );
        }
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"a":1}}"#,
        );
        assert_eq!(response["error"]["code"], json!(-32602));
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[1]}"#,
        );
        assert_eq!(response["error"]["code"], json!(-32602));
    }

    #[test]
    fn ids_are_echoed_unchanged() {
        let mut connection = ready();
        for id in [json!(0), json!(""), json!("abc"), json!(42)] {
            let response = send(
                &mut connection,
                &json!({"jsonrpc":"2.0","id":id,"method":"ping"}).to_string(),
            );
            assert_eq!(response["id"], id);
        }
    }

    #[test]
    fn system_info_reports_version_and_paths() {
        let mut connection = ready();
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"system.info"}"#,
        );
        assert_eq!(
            response["result"],
            json!({
                "version": VERSION,
                "protocolVersion": PROTOCOL_VERSION,
                "dataDir": "/data/Application Support/Kern",
                "logsDir": "/data/Application Support/Kern/logs"
            })
        );
    }

    #[test]
    fn unknown_method_after_the_handshake_is_method_not_found() {
        let mut connection = ready();
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#,
        );
        assert_eq!(response["id"], json!(2));
        assert_eq!(response["error"]["code"], json!(-32601));
        assert_eq!(response["error"]["message"], json!("unknown method: nope"));
        assert!(response.get("result").is_none());
    }

    #[test]
    fn client_notifications_are_never_answered() {
        let mut connection = Connection::default();
        // Before the handshake, unknown and known methods alike.
        for text in [
            r#"{"jsonrpc":"2.0","method":"nope"}"#,
            r#"{"jsonrpc":"2.0","method":"ping"}"#,
            r#"{"jsonrpc":"2.0","method":"handshake","params":{"protocolVersion":1}}"#,
        ] {
            assert_eq!(connection.handle_text(text, &info()), Outcome::Silent);
        }
        // A notification never performs the handshake.
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        );
        assert_eq!(response["error"]["code"], json!(-32000));
        let mut connection = ready();
        assert_eq!(
            connection.handle_text(r#"{"jsonrpc":"2.0","method":"ping"}"#, &info()),
            Outcome::Silent
        );
    }

    #[test]
    fn malformed_frames_get_standard_errors_and_keep_the_connection() {
        let mut connection = ready();
        let cases = [
            ("{not json", Value::Null, -32700),
            ("[]", Value::Null, -32600),
            ("42", Value::Null, -32600),
            (r#"{"id":1,"method":"ping"}"#, json!(1), -32600),
            (r#"{"jsonrpc":"2.0","id":1,"method":5}"#, json!(1), -32600),
            (
                r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
                Value::Null,
                -32600,
            ),
        ];
        for (text, id, code) in cases {
            let response = send(&mut connection, text);
            assert_eq!(response["id"], id, "{text}");
            assert_eq!(response["error"]["code"], json!(code), "{text}");
            assert_eq!(response["jsonrpc"], json!("2.0"));
        }
        let response = send(
            &mut connection,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        );
        assert_eq!(response["result"], json!("pong"));
    }

    #[test]
    fn binary_frames_are_parse_errors() {
        let mut connection = Connection::default();
        let response = reply(connection.handle_binary());
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], json!(-32700));
    }

    #[test]
    fn subscribe_and_unsubscribe_are_idempotent() {
        let mut connection = ready();
        let subscribe = |connection: &mut Connection, method: &str, topic: &str| {
            send(
                connection,
                &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"topic":topic}})
                    .to_string(),
            )
        };
        let r = subscribe(&mut connection, "subscribe", "system");
        assert_eq!(r["result"], json!({"topics":["system"]}));
        let r = subscribe(&mut connection, "subscribe", "system");
        assert_eq!(r["result"], json!({"topics":["system"]}));
        let r = subscribe(&mut connection, "subscribe", "feature:abc");
        assert_eq!(r["result"], json!({"topics":["system","feature:abc"]}));
        let r = subscribe(&mut connection, "unsubscribe", "system");
        assert_eq!(r["result"], json!({"topics":["feature:abc"]}));
        let r = subscribe(&mut connection, "unsubscribe", "system");
        assert_eq!(r["result"], json!({"topics":["feature:abc"]}));
        let r = subscribe(&mut connection, "unsubscribe", "feature:never");
        assert_eq!(r["result"], json!({"topics":["feature:abc"]}));
    }

    #[test]
    fn invalid_topics_and_params_are_invalid_params() {
        let mut connection = ready();
        for method in ["subscribe", "unsubscribe"] {
            for topic in ["", "feature:", "otro"] {
                let response = send(
                    &mut connection,
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"topic":topic}})
                        .to_string(),
                );
                assert_eq!(
                    response["error"]["code"],
                    json!(-32602),
                    "{method} {topic:?}"
                );
            }
            for params in [json!({}), json!({"topic":1}), json!(null), json!("system")] {
                let response = send(
                    &mut connection,
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
                );
                assert_eq!(
                    response["error"]["code"],
                    json!(-32602),
                    "{method} {params}"
                );
            }
            let response = send(
                &mut connection,
                &json!({"jsonrpc":"2.0","id":1,"method":method}).to_string(),
            );
            assert_eq!(response["error"]["code"], json!(-32602));
        }
    }

    #[test]
    fn replies_never_carry_result_and_error_together() {
        let mut connection = Connection::default();
        for text in [
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":1}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            "{",
        ] {
            let response = send(&mut connection, text);
            assert_ne!(
                response.get("result").is_some(),
                response.get("error").is_some()
            );
        }
    }

    #[test]
    fn error_messages_do_not_contain_the_token() {
        // The token never reaches this layer; this guards against a future
        // change that would put request context into error messages.
        let token = "super-secret-token";
        let mut connection = Connection::default();
        let mut outputs = Vec::new();
        for text in ["{", "[]", r#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#] {
            outputs.push(to_text(&reply(connection.handle_text(text, &info()))));
        }
        outputs.push(to_text(&reply(connection.handle_binary())));
        assert!(outputs.iter().all(|text| !text.contains(token)));
    }
}
