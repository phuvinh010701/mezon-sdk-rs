//! WebSocket transport (tokio-tungstenite, rustls). The URL carries the token: it is never logged
//! and error text is scrubbed of it (ADR-0011).

use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{Envelope, Ping};
use prost::Message as _;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::frame::{self, Inbound};
use super::link::{Link, Out};
use crate::endpoint::Endpoint;
use crate::error::{Error, Result};

const QUEUE: usize = 256;
/// Upper bound for the closing handshake once the loop has ended.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Frame/message caps from the reference transports (docs/research/socket.md D13).
const MAX_MESSAGE: usize = 20 << 20;
const MAX_FRAME: usize = 16 << 20;

/// Replace every occurrence of `secret` in `text`.
pub(crate) fn scrub(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_owned()
    } else {
        text.replace(secret, "[REDACTED]")
    }
}

fn build_url(endpoint: &Endpoint, token: &SecretString, status: bool) -> Result<SecretString> {
    let mut url = url::Url::parse(&format!("{}/ws", endpoint.ws_base()))
        .map_err(|e| Error::InvalidInput(format!("websocket url: {e}")))?;
    url.query_pairs_mut()
        .append_pair("lang", "en")
        .append_pair("status", if status { "true" } else { "false" })
        .append_pair("token", token.expose_secret())
        .append_pair("format", "protobuf");
    Ok(SecretString::from(url.to_string()))
}

fn encode(out: Out) -> Message {
    let env = match out {
        Out::Envelope(e) => e,
        Out::Ping(cid) => Envelope {
            cid: i32::from(cid),
            message: Some(Msg::Ping(Ping {})),
        },
    };
    Message::Binary(Bytes::from(env.encode_to_vec()))
}

/// Connect and spawn the I/O task.
pub(crate) async fn connect(
    endpoint: &Endpoint,
    token: &SecretString,
    status: bool,
    tracker: &TaskTracker,
    cancel: CancellationToken,
) -> Result<Link> {
    let url = build_url(endpoint, token, status)?;
    let secret = token.expose_secret().to_owned();
    let request = url
        .expose_secret()
        .into_client_request()
        .map_err(|e| Error::InvalidInput(scrub(&e.to_string(), &secret)))?;
    // No Sec-WebSocket-Protocol header: tungstenite fails the handshake when the server does not echo it,
    // and the TS SDK sends none (the `format=protobuf` query selects the encoding).
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_FRAME));
    let (stream, _resp) = tokio_tungstenite::connect_async_with_config(request, Some(config), true)
        .await
        .map_err(|e| match e {
            tungstenite::Error::Http(resp) if matches!(resp.status().as_u16(), 401 | 403) => {
                Error::Auth(format!("websocket handshake rejected ({})", resp.status()))
            }
            other => Error::Network {
                context: "websocket connect",
                source: Box::new(std::io::Error::other(scrub(&other.to_string(), &secret))),
            },
        })?;

    let (out_tx, out_rx) = mpsc::channel(QUEUE);
    let (in_tx, in_rx) = mpsc::channel(QUEUE);
    tracker.spawn(io_task(stream, out_rx, in_tx, cancel));
    Ok(Link {
        tx: out_tx,
        rx: in_rx,
    })
}

async fn io_task<S>(
    stream: tokio_tungstenite::WebSocketStream<S>,
    mut out_rx: mpsc::Receiver<Out>,
    in_tx: mpsc::Sender<Inbound>,
    cancel: CancellationToken,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut sink, mut source) = stream.split();
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            out = out_rx.recv() => {
                let Some(out) = out else { break };
                // A peer that stops reading must not pin the task: race the write against cancellation.
                let sent = tokio::select! {
                    () = cancel.cancelled() => break,
                    r = sink.send(encode(out)) => r,
                };
                if let Err(e) = sent {
                    tracing::debug!(error = %e, "websocket write failed");
                    break;
                }
            }
            msg = source.next() => {
                match msg {
                    Some(Ok(Message::Binary(data))) => match frame::decode_ws(&data) {
                        Ok(inb) => {
                            tokio::select! {
                                () = cancel.cancelled() => break,
                                r = in_tx.send(inb) => if r.is_err() { break },
                            }
                        }
                        Err(e) => tracing::warn!(error = %e, len = data.len(), "dropping undecodable frame"),
                    },
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {} // text/ping/pong frames: tungstenite answers pings itself
                    Some(Err(e)) => {
                        tracing::debug!(error = %e, "websocket read failed");
                        break;
                    }
                }
            }
        }
    }
    // Best-effort closing handshake, bounded so a stuck peer cannot hold the task.
    let closing = async {
        let _ = sink.send(Message::Close(None)).await;
        let _ = sink.close().await;
    };
    if timeout(CLOSE_TIMEOUT, closing).await.is_err() {
        tracing::debug!("websocket close timed out");
    }
    // Dropping in_tx tells the core the link is gone.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_removes_secrets_everywhere() {
        assert_eq!(
            scrub("GET /ws?token=abc123 failed abc123", "abc123"),
            "GET /ws?token=[REDACTED] failed [REDACTED]"
        );
        assert_eq!(scrub("nothing", ""), "nothing");
    }

    #[test]
    fn url_has_the_documented_shape_and_encodes_the_token() {
        let ep = Endpoint::parse("wss://gw.example:443", true, false).unwrap();
        let u = build_url(&ep, &SecretString::from("a b+c".to_owned()), true).unwrap();
        assert_eq!(
            u.expose_secret(),
            "wss://gw.example/ws?lang=en&status=true&token=a+b%2Bc&format=protobuf"
        );
        assert!(!format!("{u:?}").contains("a b"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_stops_reading_cannot_pin_the_task_after_cancel() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (client, _server) = tokio::io::duplex(256);
        let stream =
            tokio_tungstenite::WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let (out_tx, out_rx) = mpsc::channel(8);
        let (in_tx, _in_rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let task = tokio::spawn(io_task(stream, out_rx, in_tx, cancel.clone()));
        let big = Envelope {
            cid: 1,
            message: Some(Msg::Error(mezon_protocol::rtapi::Error {
                message: "x".repeat(64 * 1024),
                ..Default::default()
            })),
        };
        out_tx.send(Out::Envelope(big)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!task.is_finished(), "blocked on the write");
        cancel.cancel();
        tokio::time::timeout(CLOSE_TIMEOUT + Duration::from_secs(1), task)
            .await
            .expect("cancel ends the task within the close timeout")
            .unwrap();
    }
}
