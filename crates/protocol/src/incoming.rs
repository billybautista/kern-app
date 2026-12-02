//! Classification of raw incoming client messages. Pure and panic-free.

use serde_json::{Map, Value};

use crate::envelope::{ErrorResponse, RequestId};
use crate::error::RpcError;

/// What a client text frame turned out to be.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// A well-formed request: it must be answered.
    Request {
        id: RequestId,
        method: String,
        params: Option<Value>,
    },
    /// A well-formed message without `id`: it must never be answered.
    Notification {
        method: String,
        params: Option<Value>,
    },
    /// Malformed: answer with this error.
    Invalid(ErrorResponse),
}

fn invalid(id: Option<RequestId>, message: &str) -> Incoming {
    Incoming::Invalid(ErrorResponse::new(id, RpcError::invalid_request(message)))
}

/// `Ok(None)` when there is no `id` member, `Err` when it is not a valid id.
fn parse_id(object: &Map<String, Value>) -> Result<Option<RequestId>, ()> {
    match object.get("id") {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(RequestId::String(text.clone()))),
        Some(Value::Number(number)) => number
            .as_i64()
            .map(|n| Some(RequestId::Number(n)))
            .ok_or(()),
        // `null`, booleans, objects and arrays are not valid ids.
        Some(_) => Err(()),
    }
}

/// Classify one text frame. Rules, in order:
///
/// 1. invalid JSON: `-32700`, id `null`;
/// 2. not an object (this includes batches): `-32600`, id `null`;
/// 3. unusable `id` (float, bool, null, object, array): `-32600`, id `null`;
/// 4. `jsonrpc` is not `"2.0"` or `method` is not a string: `-32600` with the id;
/// 5. no `id`: notification; otherwise request.
pub fn classify(text: &str) -> Incoming {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => {
            return Incoming::Invalid(ErrorResponse::new(
                None,
                RpcError::parse_error(format!("invalid JSON: {err}")),
            ));
        }
    };
    let object = match value {
        Value::Object(object) => object,
        Value::Array(_) => return invalid(None, "batch requests are not supported"),
        _ => return invalid(None, "request must be a JSON object"),
    };
    let Ok(id) = parse_id(&object) else {
        return invalid(None, "id must be an integer or a string");
    };
    if object.get("jsonrpc") != Some(&Value::String("2.0".to_owned())) {
        return invalid(id, "\"jsonrpc\" must be \"2.0\"");
    }
    let Some(Value::String(method)) = object.get("method") else {
        return invalid(id, "\"method\" must be a string");
    };
    let method = method.clone();
    let params = object.get("params").cloned();
    match id {
        Some(id) => Incoming::Request { id, method, params },
        None => Incoming::Notification { method, params },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use serde_json::json;

    fn invalid_code(text: &str) -> (Option<RequestId>, i32) {
        match classify(text) {
            Incoming::Invalid(response) => (response.id, response.error.code),
            other => panic!("expected Invalid for {text}, got {other:?}"),
        }
    }

    #[test]
    fn request_with_numeric_string_zero_and_empty_ids() {
        for (text, id) in [
            (
                r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#,
                RequestId::Number(7),
            ),
            (
                r#"{"jsonrpc":"2.0","id":0,"method":"ping"}"#,
                RequestId::Number(0),
            ),
            (
                r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#,
                RequestId::String("a".into()),
            ),
            (
                r#"{"jsonrpc":"2.0","id":"","method":"ping"}"#,
                RequestId::String(String::new()),
            ),
        ] {
            assert_eq!(
                classify(text),
                Incoming::Request {
                    id,
                    method: "ping".into(),
                    params: None
                }
            );
        }
    }

    #[test]
    fn params_are_passed_through() {
        assert_eq!(
            classify(r#"{"jsonrpc":"2.0","id":1,"method":"x","params":{"a":1}}"#),
            Incoming::Request {
                id: RequestId::Number(1),
                method: "x".into(),
                params: Some(json!({"a":1})),
            }
        );
    }

    #[test]
    fn message_without_id_is_a_notification() {
        assert_eq!(
            classify(r#"{"jsonrpc":"2.0","method":"nope"}"#),
            Incoming::Notification {
                method: "nope".into(),
                params: None
            }
        );
    }

    #[test]
    fn invalid_json_is_parse_error_with_null_id() {
        assert_eq!(
            invalid_code("{not json"),
            (None, ErrorCode::ParseError.code())
        );
        assert_eq!(invalid_code(""), (None, ErrorCode::ParseError.code()));
    }

    #[test]
    fn batch_and_non_objects_are_invalid_requests() {
        for text in [
            "[]",
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
            "42",
            "null",
            r#""ping""#,
        ] {
            assert_eq!(
                invalid_code(text),
                (None, ErrorCode::InvalidRequest.code()),
                "{text}"
            );
        }
    }

    #[test]
    fn unusable_ids_are_invalid_requests_with_null_id() {
        for id in [
            "1.0",
            "1.5",
            "true",
            "null",
            "{}",
            "[1]",
            "18446744073709551615",
        ] {
            let text = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
            assert_eq!(
                invalid_code(&text),
                (None, ErrorCode::InvalidRequest.code()),
                "{id}"
            );
        }
    }

    #[test]
    fn missing_or_wrong_jsonrpc_keeps_a_valid_id() {
        assert_eq!(
            invalid_code(r#"{"id":3,"method":"ping"}"#),
            (Some(RequestId::Number(3)), ErrorCode::InvalidRequest.code())
        );
        assert_eq!(
            invalid_code(r#"{"jsonrpc":"1.0","id":"x","method":"ping"}"#),
            (
                Some(RequestId::String("x".into())),
                ErrorCode::InvalidRequest.code()
            )
        );
        assert_eq!(
            invalid_code(r#"{"method":"ping"}"#),
            (None, ErrorCode::InvalidRequest.code())
        );
    }

    #[test]
    fn non_string_method_is_invalid_with_the_id() {
        for method in ["5", "null", "[]"] {
            let text = format!(r#"{{"jsonrpc":"2.0","id":9,"method":{method}}}"#);
            assert_eq!(
                invalid_code(&text),
                (Some(RequestId::Number(9)), ErrorCode::InvalidRequest.code())
            );
        }
        assert_eq!(
            invalid_code(r#"{"jsonrpc":"2.0","id":9}"#),
            (Some(RequestId::Number(9)), ErrorCode::InvalidRequest.code())
        );
    }

    #[test]
    fn binary_frame_response_is_parse_error_with_null_id() {
        let response = ErrorResponse::parse_error_binary();
        assert_eq!(response.id, None);
        assert_eq!(response.error.code, ErrorCode::ParseError.code());
    }

    #[test]
    fn arbitrary_input_never_panics() {
        for text in [
            "\u{0}",
            "{",
            "{\"id\":",
            "[[[[[[",
            "\"\\ud800\"",
            &"[".repeat(10_000),
        ] {
            let _ = classify(text);
        }
    }
}
