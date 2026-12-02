//! Ad hoc JSON messages until the typed protocol lands in F-04.

use serde::Serialize;
use serde_json::Value;

const PING: &str = "ping";

#[derive(Debug, Serialize)]
struct ErrorPayload {
    code: &'static str,
    message: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ResponseBody {
    Result { result: Value },
    Error { error: ErrorPayload },
}

#[derive(Debug, Serialize)]
struct Response {
    id: Value,
    #[serde(flatten)]
    body: ResponseBody,
}

impl Response {
    fn result(id: Value, result: Value) -> Self {
        Self {
            id,
            body: ResponseBody::Result { result },
        }
    }

    fn error(id: Value, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            id,
            body: ResponseBody::Error {
                error: ErrorPayload {
                    code,
                    message: message.into(),
                },
            },
        }
    }

    fn into_text(self) -> String {
        // Serializing these types cannot fail; the fallback keeps the contract
        // of always answering with valid JSON.
        serde_json::to_string(&self).unwrap_or_else(|_| {
            r#"{"id":null,"error":{"code":"internal_error","message":"failed to serialize response"}}"#
                .to_owned()
        })
    }
}

/// Echo the request id only when it is a number or a string.
fn echo_id(request: &Value) -> Value {
    match request.get("id") {
        Some(id @ (Value::Number(_) | Value::String(_))) => id.clone(),
        _ => Value::Null,
    }
}

/// Turn one incoming text frame into the text of its response.
pub fn handle_text(text: &str) -> String {
    let request: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => {
            return Response::error(Value::Null, "parse_error", format!("invalid JSON: {err}"))
                .into_text();
        }
    };
    let id = echo_id(&request);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Response::error(
            id,
            "parse_error",
            "request must be a JSON object with a string \"method\"",
        )
        .into_text();
    };
    match method {
        PING => Response::result(id, Value::String("pong".to_owned())).into_text(),
        other => {
            Response::error(id, "method_not_found", format!("unknown method: {other}")).into_text()
        }
    }
}

/// Response for frames that are not text (binary frames).
pub fn parse_error_response() -> String {
    Response::error(
        Value::Null,
        "parse_error",
        "only text JSON frames are supported",
    )
    .into_text()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(text: &str) -> Value {
        serde_json::from_str(&handle_text(text)).unwrap()
    }

    #[test]
    fn ping_answers_pong() {
        assert_eq!(
            run(r#"{"id":1,"method":"ping"}"#),
            json!({"id":1,"result":"pong"})
        );
    }

    #[test]
    fn string_id_is_echoed() {
        assert_eq!(
            run(r#"{"id":"abc","method":"ping"}"#),
            json!({"id":"abc","result":"pong"})
        );
    }

    #[test]
    fn missing_id_answers_with_null_id() {
        assert_eq!(
            run(r#"{"method":"ping"}"#),
            json!({"id":null,"result":"pong"})
        );
    }

    #[test]
    fn unknown_method_is_method_not_found() {
        let response = run(r#"{"id":2,"method":"nope"}"#);
        assert_eq!(response["id"], json!(2));
        assert_eq!(response["error"]["code"], json!("method_not_found"));
        assert_eq!(response["error"]["message"], json!("unknown method: nope"));
        assert!(response.get("result").is_none());
    }

    #[test]
    fn non_json_text_is_parse_error_with_null_id() {
        let response = run("not json");
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], json!("parse_error"));
    }

    #[test]
    fn json_without_method_is_parse_error_with_echoed_id() {
        let response = run(r#"{"id":7}"#);
        assert_eq!(response["id"], json!(7));
        assert_eq!(response["error"]["code"], json!("parse_error"));

        let response = run(r#"{"id":7,"method":5}"#);
        assert_eq!(response["error"]["code"], json!("parse_error"));
    }

    #[test]
    fn non_object_json_is_parse_error() {
        for text in ["[1,2]", "42", "null", r#""ping""#] {
            let response = run(text);
            assert_eq!(response["id"], Value::Null, "{text}");
            assert_eq!(response["error"]["code"], json!("parse_error"), "{text}");
        }
    }

    #[test]
    fn unusable_id_types_become_null() {
        let response = run(r#"{"id":{"a":1},"method":"ping"}"#);
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["result"], json!("pong"));
    }

    #[test]
    fn binary_frames_get_parse_error() {
        let response: Value = serde_json::from_str(&parse_error_response()).unwrap();
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], json!("parse_error"));
    }
}
