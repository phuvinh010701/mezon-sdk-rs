//! Test support: a scriptable mock gateway (HTTP authenticate + WebSocket) for component tests.
#![allow(
    clippy::pedantic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use mezon_protocol::api;
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{Envelope, Pong};
use mezon_sdk::{Client, Config, SocketConfig, UserId};
use prost::Message as _;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub fn jwt(exp: i64) -> String {
    use base64::Engine as _;
    let enc = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    format!(
        "{}.{}.{}",
        enc(b"{}"),
        enc(format!("{{\"exp\":{exp},\"uid\":77}}").as_bytes()),
        enc(b"s")
    )
}

/// What the mock does when it receives an envelope: frames (already encoded) to send back.
pub type Responder = Arc<dyn Fn(&Envelope) -> Vec<Vec<u8>> + Send + Sync>;

/// Control messages for live connections.
#[derive(Debug, Clone)]
pub enum Ctl {
    Push(Vec<u8>),
    Drop,
}

/// Answers every ping with a pong (same cid); ignores everything else.
pub fn pong_responder() -> Responder {
    Arc::new(|e: &Envelope| match &e.message {
        Some(Msg::Ping(_)) => vec![
            Envelope {
                cid: e.cid,
                message: Some(Msg::Pong(Pong {})),
            }
            .encode_to_vec(),
        ],
        _ => vec![],
    })
}

pub fn raw_frame(cid: u16, code: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0xFF];
    v.extend_from_slice(&cid.to_be_bytes());
    v.extend_from_slice(&code.to_be_bytes());
    v.extend_from_slice(payload);
    v
}

pub struct MockWs {
    pub addr: std::net::SocketAddr,
    pub connections: Arc<AtomicUsize>,
    pub ctl: broadcast::Sender<Ctl>,
    pub received: Mutex<mpsc::UnboundedReceiver<Envelope>>,
    pub queries: Arc<std::sync::Mutex<Vec<String>>>,
    pub subprotocols: Arc<std::sync::Mutex<Vec<String>>>,
    pub responder: Arc<std::sync::Mutex<Responder>>,
}

impl MockWs {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let (ctl, _) = broadcast::channel(16);
        let (rx_tx, rx_rx) = mpsc::unbounded_channel();
        let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
        let subprotocols = Arc::new(std::sync::Mutex::new(Vec::new()));
        let responder: Arc<std::sync::Mutex<Responder>> =
            Arc::new(std::sync::Mutex::new(pong_responder()));
        let (c2, ctl2, q2, s2, r2) = (
            connections.clone(),
            ctl.clone(),
            queries.clone(),
            subprotocols.clone(),
            responder.clone(),
        );
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let (c, ctl, q, s, r, tx) = (
                    c2.clone(),
                    ctl2.clone(),
                    q2.clone(),
                    s2.clone(),
                    r2.clone(),
                    rx_tx.clone(),
                );
                tokio::spawn(async move {
                    let cb = |req: &tokio_tungstenite::tungstenite::handshake::server::Request, mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        q.lock().unwrap().push(req.uri().to_string());
                        if let Some(p) = req.headers().get("sec-websocket-protocol") {
                            s.lock().unwrap().push(p.to_str().unwrap().to_owned());
                            resp.headers_mut().insert("sec-websocket-protocol", p.clone());
                        }
                        Ok(resp)
                    };
                    let Ok(ws) = tokio_tungstenite::accept_hdr_async(sock, cb).await else {
                        return;
                    };
                    c.fetch_add(1, Ordering::SeqCst);
                    let (mut sink, mut stream) = ws.split();
                    let mut ctl_rx = ctl.subscribe();
                    loop {
                        tokio::select! {
                            m = stream.next() => match m {
                                Some(Ok(Message::Binary(b))) => {
                                    let env = Envelope::decode(&b[..]).unwrap();
                                    let reply = (r.lock().unwrap().clone())(&env);
                                    let _ = tx.send(env);
                                    for f in reply { if sink.send(Message::Binary(f.into())).await.is_err() { return; } }
                                }
                                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                                Some(Ok(_)) => {}
                            },
                            c = ctl_rx.recv() => match c {
                                Ok(Ctl::Push(b)) => { if sink.send(Message::Binary(b.into())).await.is_err() { return; } }
                                Ok(Ctl::Drop) => return, // drops the TCP stream without a close frame
                                Err(_) => {}
                            },
                        }
                    }
                });
            }
        });
        Self {
            addr,
            connections,
            ctl,
            received: Mutex::new(rx_rx),
            queries,
            subprotocols,
            responder,
        }
    }

    pub fn set_responder(&self, r: Responder) {
        *self.responder.lock().unwrap() = r;
    }

    pub fn push(&self, env: &Envelope) {
        let _ = self.ctl.send(Ctl::Push(env.encode_to_vec()));
    }

    pub fn push_raw(&self, bytes: Vec<u8>) {
        let _ = self.ctl.send(Ctl::Push(bytes));
    }

    pub fn drop_connections(&self) {
        let _ = self.ctl.send(Ctl::Drop);
    }

    /// Next non-ping envelope received from the client.
    pub async fn next_request(&self) -> Envelope {
        let mut rx = self.received.lock().await;
        loop {
            let e = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .expect("timed out waiting for a request")
                .expect("mock closed");
            if !matches!(e.message, Some(Msg::Ping(_))) {
                return e;
            }
        }
    }

    pub fn connection_count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

/// HTTP authenticate mock whose session points at the mock websocket.
pub struct Gateway {
    pub http: MockServer,
    pub ws: MockWs,
}

impl Gateway {
    pub async fn start() -> Self {
        let ws = MockWs::start().await;
        let http = MockServer::start().await;
        let session = api::Session {
            token: jwt(4_000_000_000),
            refresh_token: jwt(4_000_001_000),
            api_url: "http://127.0.0.1:1".into(),
            ws_url: format!("127.0.0.1:{}", ws.addr.port()),
            ..Default::default()
        };
        Mock::given(method("POST"))
            .and(path("/v2/apps/authenticate/token"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(session.encode_to_vec()))
            .mount(&http)
            .await;
        Self { http, ws }
    }

    pub fn socket_config() -> SocketConfig {
        let mut s = SocketConfig::default();
        s.heartbeat_interval = Duration::from_millis(200);
        s.heartbeat_timeout = Duration::from_millis(400);
        s.send_timeout = Duration::from_secs(2);
        s.connect_timeout = Duration::from_secs(2);
        s.reconnect_min_delay = Duration::from_millis(20);
        s.reconnect_max_delay = Duration::from_millis(100);
        s
    }

    pub fn client_with(&self, socket: SocketConfig) -> Client {
        let a = self.http.address();
        let cfg = Config::builder()
            .client_id(UserId(1234))
            .api_key(String::from("sekret-key"))
            .host(a.ip().to_string())
            .port(a.port())
            .use_ssl(false)
            .allow_insecure(true)
            .socket(socket)
            .build()
            .unwrap();
        Client::new(cfg).unwrap()
    }

    pub fn client(&self) -> Client {
        self.client_with(Self::socket_config())
    }
}
