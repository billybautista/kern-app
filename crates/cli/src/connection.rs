//! A thin JSON-RPC client over the WebSocket API of kernd.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use protocol::methods::{Handshake, Method};
use protocol::{ClientInfo, EndpointFile, HandshakeParams, PROTOCOL_VERSION};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("no se pudo conectar con kernd: {0}")]
    Connect(String),
    #[error("kernd respondió con una versión de protocolo incompatible")]
    ProtocolMismatch,
    #[error("kernd no respondió a tiempo")]
    Timeout,
    #[error("se perdió la conexión con kernd")]
    Closed,
    #[error("kernd rechazó el pedido: {message}")]
    Rejected { code: i64, message: String },
    #[error("respuesta inesperada de kernd: {0}")]
    BadReply(String),
}

pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: i64,
    pub server_version: String,
}

impl Client {
    /// Connects and completes the handshake. The token travels in a header,
    /// never in the URL, so it cannot show up in an error message.
    pub async fn connect(endpoint: &EndpointFile) -> Result<Self, ConnectionError> {
        let attempt = async {
            let mut request = format!("ws://127.0.0.1:{}/ws", endpoint.port)
                .into_client_request()
                .map_err(|err| ConnectionError::Connect(err.to_string()))?;
            let bearer = HeaderValue::from_str(&format!("Bearer {}", endpoint.token))
                .map_err(|_| ConnectionError::Connect("token inválido".to_owned()))?;
            request.headers_mut().insert("Authorization", bearer);
            let (socket, _) = tokio_tungstenite::connect_async(request)
                .await
                .map_err(|err| match err {
                    tungstenite::Error::Http(response) => {
                        ConnectionError::Connect(format!("HTTP {}", response.status()))
                    }
                    other => ConnectionError::Connect(other.to_string()),
                })?;
            let mut client = Self {
                socket,
                next_id: 0,
                server_version: String::new(),
            };
            let result = client
                .call::<Handshake>(&HandshakeParams {
                    protocol_version: PROTOCOL_VERSION,
                    client: Some(ClientInfo {
                        name: "kern-cli".to_owned(),
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                    }),
                })
                .await
                .map_err(|err| match err {
                    ConnectionError::Rejected { .. } => ConnectionError::ProtocolMismatch,
                    other => other,
                })?;
            client.server_version = result.server_version;
            Ok(client)
        };
        tokio::time::timeout(CONNECT_TIMEOUT, attempt)
            .await
            .map_err(|_| ConnectionError::Timeout)?
    }

    pub async fn call<M: Method>(
        &mut self,
        params: &M::Params,
    ) -> Result<M::Result, ConnectionError>
    where
        M::Params: Serialize,
        M::Result: DeserializeOwned,
    {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": M::NAME,
            "params": params,
        });
        self.socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|_| ConnectionError::Closed)?;
        tokio::time::timeout(CALL_TIMEOUT, self.read_reply(id))
            .await
            .map_err(|_| ConnectionError::Timeout)?
            .and_then(|result| {
                serde_json::from_value(result)
                    .map_err(|err| ConnectionError::BadReply(err.to_string()))
            })
    }

    async fn read_reply(&mut self, id: i64) -> Result<Value, ConnectionError> {
        loop {
            let message = self
                .socket
                .next()
                .await
                .ok_or(ConnectionError::Closed)?
                .map_err(|_| ConnectionError::Closed)?;
            let Message::Text(text) = message else {
                if matches!(message, Message::Close(_)) {
                    return Err(ConnectionError::Closed);
                }
                continue;
            };
            let Ok(mut value) = serde_json::from_str::<Value>(text.as_str()) else {
                continue;
            };
            if value["id"] != json!(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(ConnectionError::Rejected {
                    code: error["code"].as_i64().unwrap_or(0),
                    message: error["message"].as_str().unwrap_or("error").to_owned(),
                });
            }
            return Ok(value["result"].take());
        }
    }
}
