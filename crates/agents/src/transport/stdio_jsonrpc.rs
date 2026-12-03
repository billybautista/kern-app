//! Bidirectional JSON-RPC 2.0 transport over [`StdioJsonl`].
//!
//! Supports outgoing requests with unique IDs and per-request timeouts,
//! outgoing and incoming notifications, incoming child requests with typed
//! responses, and immediate failure of all pending requests whenever the child
//! exits, closes stdout, or exceeds `max_line_bytes`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::error::AgentError;
use crate::supervisor::SupervisedChild;
use crate::transport::stdio_jsonl::{StdioJsonl, StdioJsonlReader, StdioJsonlWriter};

/// JSON-RPC 2.0 request/response identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
}

/// Notification sent by the child process (`method` without `id`).
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingNotification {
    pub method: String,
    pub params: Option<Value>,
}

/// Request sent by the child process (`method` with `id`), paired with a responder.
pub struct IncomingRequest {
    pub id: JsonRpcId,
    pub method: String,
    pub params: Option<Value>,
    responder: IncomingRequestResponder,
}

impl IncomingRequest {
    /// Sends a JSON-RPC 2.0 success response (`result`) back to the child.
    pub async fn respond_ok(self, result: Value) -> Result<(), AgentError> {
        self.responder.respond_ok(result).await
    }

    /// Sends a JSON-RPC 2.0 error response (`error`) back to the child.
    pub async fn respond_err(
        self,
        code: i64,
        message: impl Into<String>,
        data: Option<Value>,
    ) -> Result<(), AgentError> {
        self.responder.respond_err(code, message, data).await
    }
}

/// Handle used to reply to an [`IncomingRequest`] from the child process.
pub struct IncomingRequestResponder {
    id: JsonRpcId,
    writer: Arc<AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>>,
}

impl IncomingRequestResponder {
    pub async fn respond_ok(self, result: Value) -> Result<(), AgentError> {
        let msg = json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "result": result,
        });
        write_raw_json(&self.writer, &msg).await
    }

    pub async fn respond_err(
        self,
        code: i64,
        message: impl Into<String>,
        data: Option<Value>,
    ) -> Result<(), AgentError> {
        let mut err_obj = Map::new();
        err_obj.insert("code".to_owned(), Value::from(code));
        err_obj.insert("message".to_owned(), Value::String(message.into()));
        if let Some(d) = data {
            err_obj.insert("data".to_owned(), d);
        }
        let msg = json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "error": Value::Object(err_obj),
        });
        write_raw_json(&self.writer, &msg).await
    }
}

/// Receiver channels for incoming child notifications and requests.
pub struct JsonRpcChannels {
    pub notifications: mpsc::Receiver<IncomingNotification>,
    pub requests: mpsc::Receiver<IncomingRequest>,
}

#[derive(Debug, Clone)]
enum CloseReason {
    LineTooLong { limit: usize, actual: usize },
    Closed(String),
}

impl CloseReason {
    fn to_error(&self) -> AgentError {
        match self {
            Self::LineTooLong { limit, actual } => AgentError::LineTooLong {
                limit: *limit,
                actual: *actual,
            },
            Self::Closed(msg) => AgentError::TransportClosed(msg.clone()),
        }
    }
}

struct PendingState {
    closed: Option<CloseReason>,
    requests: HashMap<JsonRpcId, oneshot::Sender<Result<Value, AgentError>>>,
}

struct JsonRpcInner {
    next_id: AtomicI64,
    writer: Arc<AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>>,
    pending: Mutex<PendingState>,
}

/// Cloneable handle to a bidirectional JSON-RPC 2.0 stdio transport.
#[derive(Clone)]
pub struct StdioJsonRpc {
    inner: Arc<JsonRpcInner>,
}

impl StdioJsonRpc {
    /// Creates a JSON-RPC 2.0 client/server pair over arbitrary async stdio streams.
    pub fn from_stdio<R, W>(reader: R, writer: W, max_line_bytes: usize) -> (Self, JsonRpcChannels)
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let boxed_writer: Box<dyn AsyncWrite + Send + Unpin> = Box::new(writer);
        let (jsonl_reader, _) =
            StdioJsonl::new(reader, tokio::io::sink(), max_line_bytes).into_split();
        Self::start_with_reader(jsonl_reader, boxed_writer)
    }

    /// Attaches a JSON-RPC 2.0 transport to a [`SupervisedChild`]'s piped stdin/stdout.
    pub fn from_child(
        child: &mut SupervisedChild,
        max_line_bytes: usize,
    ) -> Result<(Self, JsonRpcChannels), AgentError> {
        let stdin = child.take_stdin().ok_or_else(|| {
            AgentError::InvalidRequest("child stdin must be piped for StdioJsonRpc".to_owned())
        })?;
        let stdout = child.take_stdout().ok_or_else(|| {
            AgentError::InvalidRequest("child stdout must be piped for StdioJsonRpc".to_owned())
        })?;
        Ok(Self::from_stdio(stdout, stdin, max_line_bytes))
    }

    fn start_with_reader<R>(
        reader: StdioJsonlReader<R>,
        writer: Box<dyn AsyncWrite + Send + Unpin>,
    ) -> (Self, JsonRpcChannels)
    where
        R: AsyncRead + Send + Unpin + 'static,
    {
        let writer = Arc::new(AsyncMutex::new(writer));
        let inner = Arc::new(JsonRpcInner {
            next_id: AtomicI64::new(1),
            writer: Arc::clone(&writer),
            pending: Mutex::new(PendingState {
                closed: None,
                requests: HashMap::new(),
            }),
        });

        let (notif_tx, notif_rx) = mpsc::channel(128);
        let (req_tx, req_rx) = mpsc::channel(64);

        let reader_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            run_reader_loop(reader, reader_inner, notif_tx, req_tx).await;
        });

        (
            Self { inner },
            JsonRpcChannels {
                notifications: notif_rx,
                requests: req_rx,
            },
        )
    }

    /// Sends a JSON-RPC 2.0 request and waits for its matching response up to `timeout`.
    pub async fn request(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        let id = JsonRpcId::Number(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();

        {
            let mut state = match self.inner.pending.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(reason) = &state.closed {
                return Err(reason.to_error());
            }
            state.requests.insert(id.clone(), tx);
        }

        let mut payload = Map::new();
        payload.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
        payload.insert(
            "id".to_owned(),
            serde_json::to_value(&id).map_err(AgentError::from)?,
        );
        payload.insert("method".to_owned(), Value::String(method.to_owned()));
        if let Some(p) = params {
            payload.insert("params".to_owned(), p);
        }

        if let Err(err) = write_raw_json(&self.inner.writer, &Value::Object(payload)).await {
            self.remove_pending(&id);
            return Err(AgentError::TransportClosed(format!(
                "failed to write json-rpc request '{method}': {err}"
            )));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => {
                // Sender dropped: check stored close reason or report closed transport.
                let state = match self.inner.pending.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                Err(state.closed.as_ref().map_or_else(
                    || AgentError::TransportClosed("json-rpc transport closed".to_owned()),
                    CloseReason::to_error,
                ))
            }
            Err(_) => {
                self.remove_pending(&id);
                Err(AgentError::Timeout(timeout))
            }
        }
    }

    /// Sends a JSON-RPC 2.0 notification (`method` without `id`).
    pub async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), AgentError> {
        {
            let state = match self.inner.pending.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(reason) = &state.closed {
                return Err(reason.to_error());
            }
        }

        let mut payload = Map::new();
        payload.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
        payload.insert("method".to_owned(), Value::String(method.to_owned()));
        if let Some(p) = params {
            payload.insert("params".to_owned(), p);
        }
        write_raw_json(&self.inner.writer, &Value::Object(payload))
            .await
            .map_err(|err| {
                AgentError::TransportClosed(format!(
                    "failed to write json-rpc notification '{method}': {err}"
                ))
            })
    }

    /// Returns the number of currently in-flight outgoing requests (useful for diagnostics/tests).
    pub fn pending_count(&self) -> usize {
        let state = match self.inner.pending.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.requests.len()
    }

    fn remove_pending(&self, id: &JsonRpcId) {
        let mut state = match self.inner.pending.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        state.requests.remove(id);
    }
}

async fn write_raw_json(
    writer: &Arc<AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>>,
    value: &Value,
) -> Result<(), AgentError> {
    let mut guard = writer.lock().await;
    let mut jsonl_writer = StdioJsonlWriter::new(&mut **guard);
    jsonl_writer.write_json(value).await
}

fn fail_all_pending(inner: &JsonRpcInner, reason: CloseReason) {
    let drained: Vec<oneshot::Sender<Result<Value, AgentError>>> = {
        let mut state = match inner.pending.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if state.closed.is_none() {
            state.closed = Some(reason.clone());
        }
        state.requests.drain().map(|(_, tx)| tx).collect()
    };

    for tx in drained {
        let _ = tx.send(Err(reason.to_error()));
    }
}

async fn run_reader_loop<R: AsyncRead + Unpin>(
    mut reader: StdioJsonlReader<R>,
    inner: Arc<JsonRpcInner>,
    notif_tx: mpsc::Sender<IncomingNotification>,
    req_tx: mpsc::Sender<IncomingRequest>,
) {
    loop {
        match reader.read_value().await {
            Ok(Some(value)) => {
                if let Err(err) = dispatch_message(value, &inner, &notif_tx, &req_tx).await {
                    fail_all_pending(
                        &inner,
                        CloseReason::Closed(format!("json-rpc protocol error: {err}")),
                    );
                    return;
                }
            }
            Ok(None) => {
                fail_all_pending(
                    &inner,
                    CloseReason::Closed(
                        "child process closed stdout before completing pending requests".to_owned(),
                    ),
                );
                return;
            }
            Err(AgentError::LineTooLong { limit, actual }) => {
                fail_all_pending(&inner, CloseReason::LineTooLong { limit, actual });
                return;
            }
            Err(err) => {
                fail_all_pending(
                    &inner,
                    CloseReason::Closed(format!("json-rpc reader failed: {err}")),
                );
                return;
            }
        }
    }
}

async fn dispatch_message(
    value: Value,
    inner: &Arc<JsonRpcInner>,
    notif_tx: &mpsc::Sender<IncomingNotification>,
    req_tx: &mpsc::Sender<IncomingRequest>,
) -> Result<(), AgentError> {
    let Some(obj) = value.as_object() else {
        return Err(AgentError::Protocol(
            "expected JSON-RPC object message".to_owned(),
        ));
    };

    // Case 1: Incoming request or notification (`method` present).
    if let Some(method_val) = obj.get("method") {
        let Some(method) = method_val.as_str() else {
            return Err(AgentError::Protocol(
                "JSON-RPC 'method' must be a string".to_owned(),
            ));
        };
        let params = obj.get("params").cloned();

        if let Some(raw_id) = obj.get("id")
            && !raw_id.is_null()
        {
            let id: JsonRpcId = serde_json::from_value(raw_id.clone())?;
            let incoming = IncomingRequest {
                id: id.clone(),
                method: method.to_owned(),
                params,
                responder: IncomingRequestResponder {
                    id,
                    writer: Arc::clone(&inner.writer),
                },
            };
            let _ = req_tx.send(incoming).await;
        } else {
            let _ = notif_tx
                .send(IncomingNotification {
                    method: method.to_owned(),
                    params,
                })
                .await;
        }
        return Ok(());
    }

    // Case 2: Response to an outgoing request (`id` present).
    if let Some(raw_id) = obj.get("id") {
        let id: JsonRpcId = serde_json::from_value(raw_id.clone())?;
        let tx = {
            let mut state = match inner.pending.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            state.requests.remove(&id)
        };

        if let Some(tx) = tx {
            if let Some(err_obj) = obj.get("error").and_then(Value::as_object) {
                let code = err_obj
                    .get("code")
                    .and_then(Value::as_i64)
                    .unwrap_or(-32603);
                let message = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown json-rpc error")
                    .to_owned();
                let data = err_obj.get("data").cloned();
                let _ = tx.send(Err(AgentError::JsonRpc {
                    code,
                    message,
                    data,
                }));
            } else {
                let result = obj.get("result").cloned().unwrap_or(Value::Null);
                let _ = tx.send(Ok(result));
            }
        }
        return Ok(());
    }

    Err(AgentError::Protocol(
        "JSON-RPC message has neither 'method' nor 'id'".to_owned(),
    ))
}
