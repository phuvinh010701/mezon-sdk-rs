//! One live connection: reader, writer (rate limited) and heartbeat tasks around a [`Link`].
//!
//! All tasks run under the caller's `TaskTracker` and stop when the connection's token is cancelled.
//! When the link dies every pending request fails with `Error::Disconnected` (fixes W5).

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use mezon_protocol::rtapi::envelope::Message as Msg;
use mezon_protocol::rtapi::{ApiRequestEvent, Envelope};
use tokio::sync::{broadcast, mpsc};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::api_name;
use super::frame::{Inbound, RawAssembler, RawChunk, RawResponse};
use super::limiter::Limiter;
use super::link::{Link, Out};
use super::pending::{Pending, Reply};
use crate::config::SocketConfig;
use crate::error::{Error, Result};
use crate::event::Event;

const OUT_QUEUE: usize = 256;
/// How often incomplete raw responses are checked for staleness.
const SWEEP_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct Inner {
    out: mpsc::Sender<Out>,
    /// Heartbeat pings: drained before regular traffic so load cannot starve liveness checks.
    ping: mpsc::Sender<Out>,
    pending: Pending,
    cancel: CancellationToken,
    send_timeout: Duration,
}

/// Handle to a live connection. Cheap to clone.
#[derive(Debug, Clone)]
pub(crate) struct Connection {
    inner: Arc<Inner>,
}

/// Removes the pending entry if the caller is dropped or times out before the reply arrives.
struct CancelOnDrop<'a> {
    pending: &'a Pending,
    cid: u16,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.pending.cancel(self.cid);
    }
}

impl Connection {
    /// Spawn the connection tasks. `parent` cancels everything (client shutdown).
    pub(crate) fn start(
        link: Link,
        cfg: &SocketConfig,
        events: broadcast::Sender<Event>,
        tracker: &TaskTracker,
        parent: &CancellationToken,
    ) -> Self {
        let cancel = parent.child_token();
        let (out_tx, out_rx) = mpsc::channel(OUT_QUEUE);
        let (ping_tx, ping_rx) = mpsc::channel(4);
        let inner = Arc::new(Inner {
            out: out_tx,
            ping: ping_tx,
            pending: Pending::default(),
            cancel: cancel.clone(),
            send_timeout: cfg.send_timeout,
        });
        let conn = Self { inner };

        tracker.spawn(writer(
            out_rx,
            ping_rx,
            link.tx,
            Limiter::new(cfg.rate_limit, cfg.rate_period),
            cancel.clone(),
        ));
        tracker.spawn(reader(
            conn.clone(),
            link.rx,
            events,
            RawAssembler::default(),
        ));
        tracker.spawn(heartbeat(
            conn.clone(),
            cfg.heartbeat_interval,
            cfg.heartbeat_timeout,
        ));
        conn
    }

    /// Resolves when the connection has ended (peer closed, heartbeat failed, or shutdown).
    pub(crate) async fn closed(&self) {
        self.inner.cancel.cancelled().await;
    }

    #[cfg(test)]
    pub(crate) fn is_closed(&self) -> bool {
        self.inner.cancel.is_cancelled()
    }

    pub(crate) fn close(&self) {
        self.inner.cancel.cancel();
        self.inner.pending.close();
    }

    async fn round_trip(
        &self,
        make: impl FnOnce(u16) -> Out,
        deadline: Duration,
        priority: bool,
    ) -> Result<Reply> {
        let (cid, rx) = self.inner.pending.register()?;
        let _guard = CancelOnDrop {
            pending: &self.inner.pending,
            cid,
        };
        match timeout(deadline, async {
            (if priority {
                &self.inner.ping
            } else {
                &self.inner.out
            })
            .send(make(cid))
            .await
            .map_err(|_| Error::Disconnected)?;
            rx.await.map_err(|_| Error::Disconnected)?
        })
        .await
        {
            Ok(r) => r,
            Err(_) => Err(Error::Timeout(deadline)),
        }
    }

    /// Send an envelope and wait for the envelope carrying the same cid.
    pub(crate) async fn request(
        &self,
        env: Envelope,
        deadline: Option<Duration>,
    ) -> Result<Envelope> {
        let deadline = deadline.unwrap_or(self.inner.send_timeout);
        let reply = self
            .round_trip(
                move |cid| {
                    let mut env = env;
                    env.cid = i32::from(cid);
                    Out::Envelope(env)
                },
                deadline,
                false,
            )
            .await?;
        match reply {
            Reply::Envelope(e) => Ok(e),
            Reply::Raw { .. } => Err(Error::Protocol(
                "raw response to an envelope request".into(),
            )),
        }
    }

    /// Call an RPC (`/mezon.api.Mezon/<name>`) over the socket and return the protobuf response body.
    pub(crate) async fn api_request(
        &self,
        name: &str,
        body: Bytes,
        deadline: Option<Duration>,
    ) -> Result<Bytes> {
        let index = api_name::index_of(name)
            .ok_or_else(|| Error::InvalidInput(format!("unknown API {name:?}")))?;
        let deadline = deadline.unwrap_or(self.inner.send_timeout);
        let reply = self
            .round_trip(
                move |cid| {
                    Out::Envelope(Envelope {
                        cid: i32::from(cid),
                        message: Some(Msg::ApiRequestEvent(ApiRequestEvent {
                            api_index: index,
                            api_name: name.to_owned(),
                            body,
                            region: 0,
                        })),
                    })
                },
                deadline,
                false,
            )
            .await?;
        match reply {
            Reply::Raw { code: 0, body } => Ok(body),
            Reply::Raw { code, body } => Err(Error::Server {
                code: i32::from(code),
                message: String::from_utf8_lossy(&body[..body.len().min(256)]).into_owned(),
            }),
            // The server may answer an API call with a regular envelope; hand it back as a protocol surprise.
            Reply::Envelope(_) => Err(Error::Protocol(
                "envelope response to an API request".into(),
            )),
        }
    }

    /// Fire-and-forget send (no reply expected).
    pub(crate) async fn send(&self, env: Envelope) -> Result<()> {
        self.inner
            .out
            .send(Out::Envelope(env))
            .await
            .map_err(|_| Error::Disconnected)
    }

    fn handle(&self, inbound: Inbound, events: &broadcast::Sender<Event>, asm: &mut RawAssembler) {
        match inbound {
            Inbound::Pong(cid) => {
                let env = Envelope {
                    cid: i32::from(cid),
                    message: Some(Msg::Pong(mezon_protocol::rtapi::Pong {})),
                };
                self.inner.pending.complete(cid, Ok(Reply::Envelope(env)));
            }
            Inbound::Chunk(chunk) => self.handle_chunk(&chunk, asm),
            Inbound::Envelope(env) => {
                if let Ok(cid) = u16::try_from(env.cid)
                    && cid != 0
                {
                    let reply = match &env.message {
                        Some(Msg::Error(e)) => Err(Error::Server {
                            code: e.code,
                            message: e.message.clone(),
                        }),
                        _ => Ok(Reply::Envelope(env.clone())),
                    };
                    if self.inner.pending.complete(cid, reply) {
                        return;
                    }
                }
                // Server pushes carry cid 0; a non-zero cid without a waiter is a reply that arrived after
                // its request timed out or was cancelled and must not surface as an event.
                if env.cid != 0 {
                    tracing::debug!(cid = env.cid, "dropping late response");
                    return;
                }
                let _ = events.send(Event::from_envelope(env));
            }
        }
    }
}

impl Connection {
    /// Buffer a raw chunk only while someone waits for its cid; a chunk for a cid nobody waits for (a
    /// late reply, or a hostile peer) is dropped together with whatever was buffered for it.
    fn handle_chunk(&self, chunk: &RawChunk, asm: &mut RawAssembler) {
        let cid = chunk.cid;
        if !self.inner.pending.is_waiting(cid) {
            asm.discard(cid);
            tracing::debug!(cid, "raw response chunk without a waiter");
            return;
        }
        if let Some(RawResponse { cid, code, body }) = asm.push(chunk, Instant::now())
            && !self
                .inner
                .pending
                .complete(cid, Ok(Reply::Raw { code, body }))
        {
            tracing::debug!(cid, "raw response without a waiter");
        }
    }
}

async fn writer(
    mut rx: mpsc::Receiver<Out>,
    mut pings: mpsc::Receiver<Out>,
    tx: mpsc::Sender<Out>,
    limiter: Limiter,
    cancel: CancellationToken,
) {
    loop {
        let out = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            Some(p) = pings.recv() => p,
            o = rx.recv() => match o { Some(o) => o, None => break },
        };
        if !matches!(out, Out::Ping(_)) {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = limiter.acquire() => {}
            }
        }
        // The transport may stop draining (stuck peer): never block past cancellation.
        let sent = tokio::select! {
            () = cancel.cancelled() => break,
            r = tx.send(out) => r,
        };
        if sent.is_err() {
            break;
        }
    }
    cancel.cancel();
}

async fn reader(
    conn: Connection,
    mut rx: mpsc::Receiver<Inbound>,
    events: broadcast::Sender<Event>,
    mut asm: RawAssembler,
) {
    let mut sweep = interval(SWEEP_EVERY);
    sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = conn.inner.cancel.cancelled() => break,
            _ = sweep.tick() => {
                for cid in asm.sweep(Instant::now()) {
                    tracing::warn!(cid, "dropped incomplete raw response stream");
                }
            }
            frame = rx.recv() => match frame {
                Some(f) => conn.handle(f, &events, &mut asm),
                None => break,
            },
        }
    }
    conn.close();
}

async fn heartbeat(conn: Connection, every: Duration, wait: Duration) {
    let mut tick = interval(every);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = conn.inner.cancel.cancelled() => return,
            _ = tick.tick() => {}
        }
        // First tick fires immediately: the initial ping doubles as a liveness check (as the TS SDK does).
        let ping = conn.round_trip(Out::Ping, wait, true).await;
        match ping {
            Ok(_) => {}
            Err(Error::Disconnected) => return,
            Err(e) => {
                tracing::warn!(error = %e, "heartbeat failed; closing connection");
                conn.close();
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mezon_protocol::rtapi::{Error as WireError, Ping, Pong};

    use super::*;
    use crate::socket::frame::Inbound;
    use crate::socket::link::{Peer, pair};

    fn cfg() -> SocketConfig {
        SocketConfig {
            heartbeat_interval: Duration::from_secs(3600),
            ..SocketConfig::default()
        }
    }

    fn start(
        cfg: &SocketConfig,
    ) -> (
        Connection,
        Peer,
        broadcast::Receiver<Event>,
        TaskTracker,
        CancellationToken,
    ) {
        let (link, peer) = pair();
        let (etx, erx) = broadcast::channel(16);
        let tracker = TaskTracker::new();
        let root = CancellationToken::new();
        (
            Connection::start(link, cfg, etx, &tracker, &root),
            peer,
            erx,
            tracker,
            root,
        )
    }

    async fn next_envelope(peer: &mut Peer) -> Envelope {
        loop {
            match peer.rx.recv().await {
                Some(Out::Envelope(e)) => return e,
                Some(Out::Ping(_)) => {}
                None => panic!("link closed"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn request_gets_the_envelope_with_its_cid() {
        let (c, mut peer, _e, _t, _r) = start(&cfg());
        let req = tokio::spawn({
            let c = c.clone();
            async move {
                c.request(
                    Envelope {
                        message: Some(Msg::Ping(Ping {})),
                        ..Default::default()
                    },
                    None,
                )
                .await
            }
        });
        let sent = next_envelope(&mut peer).await;
        assert!(sent.cid > 0);
        peer.tx
            .send(Inbound::Envelope(Envelope {
                cid: sent.cid,
                message: Some(Msg::Pong(Pong {})),
            }))
            .await
            .unwrap();
        let got = req.await.unwrap().unwrap();
        assert_eq!(got.cid, sent.cid);
    }

    #[tokio::test(start_paused = true)]
    async fn error_envelope_becomes_a_server_error() {
        let (c, mut peer, _e, _t, _r) = start(&cfg());
        let req = tokio::spawn({
            let c = c.clone();
            async move { c.request(Envelope::default(), None).await }
        });
        let sent = next_envelope(&mut peer).await;
        let err = WireError {
            code: 3,
            message: "bad".into(),
            ..Default::default()
        };
        peer.tx
            .send(Inbound::Envelope(Envelope {
                cid: sent.cid,
                message: Some(Msg::Error(err)),
            }))
            .await
            .unwrap();
        assert!(matches!(
            req.await.unwrap(),
            Err(Error::Server { code: 3, .. })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_frees_the_cid_and_is_a_timeout_error() {
        let (c, mut peer, _e, _t, _r) = start(&cfg());
        // The heartbeat's initial ping is also in flight; answer it so only our request remains.
        let Some(Out::Ping(cid)) = peer.rx.recv().await else {
            panic!("expected ping")
        };
        peer.tx.send(Inbound::Pong(cid)).await.unwrap();
        tokio::task::yield_now().await;
        let r = c
            .request(Envelope::default(), Some(Duration::from_secs(2)))
            .await;
        assert!(matches!(r, Err(Error::Timeout(d)) if d == Duration::from_secs(2)));
        assert_eq!(c.inner.pending.len(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn link_loss_fails_pending_requests_with_disconnected() {
        let (c, peer, _e, tracker, _r) = start(&cfg());
        let req = tokio::spawn({
            let c = c.clone();
            async move {
                c.request(Envelope::default(), Some(Duration::from_secs(60)))
                    .await
            }
        });
        tokio::task::yield_now().await;
        drop(peer); // transport vanished
        assert!(matches!(req.await.unwrap(), Err(Error::Disconnected)));
        c.closed().await;
        tracker.close();
        tracker.wait().await; // no leaked tasks
    }

    #[tokio::test(start_paused = true)]
    async fn pushed_envelopes_become_events() {
        let (_c, peer, mut events, _t, _r) = start(&cfg());
        peer.tx
            .send(Inbound::Envelope(Envelope {
                cid: 0,
                message: Some(Msg::Pong(Pong {})),
            }))
            .await
            .unwrap();
        assert!(matches!(events.recv().await.unwrap(), Event::Other(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn api_request_maps_raw_codes() {
        let (c, mut peer, _e, _t, _r) = start(&cfg());
        let ok = tokio::spawn({
            let c = c.clone();
            async move {
                c.api_request("UpdateChannelMessage", Bytes::from_static(b"body"), None)
                    .await
            }
        });
        let sent = next_envelope(&mut peer).await;
        let Some(Msg::ApiRequestEvent(a)) = sent.message else {
            panic!("not an api request")
        };
        assert_eq!(
            (a.api_index, a.api_name.as_str(), &a.body[..]),
            (181, "UpdateChannelMessage", &b"body"[..])
        );
        let cid = u16::try_from(sent.cid).unwrap();
        peer.tx
            .send(Inbound::Chunk(RawChunk {
                cid,
                code: 0xFF,
                payload: Bytes::from_static(b"resp"),
            }))
            .await
            .unwrap();
        assert_eq!(&ok.await.unwrap().unwrap()[..], b"resp");

        let bad = tokio::spawn({
            let c = c.clone();
            async move {
                c.api_request("DeleteChannelMessage", Bytes::new(), None)
                    .await
            }
        });
        let sent = next_envelope(&mut peer).await;
        let cid = u16::try_from(sent.cid).unwrap();
        peer.tx
            .send(Inbound::Chunk(RawChunk {
                cid,
                code: (403 << 16) | 0xFF,
                payload: Bytes::from_static(b"nope"),
            }))
            .await
            .unwrap();
        assert!(
            matches!(bad.await.unwrap(), Err(Error::Server { code: 403, ref message }) if message == "nope")
        );

        assert!(matches!(
            c.api_request("NoSuchApi", Bytes::new(), None).await,
            Err(Error::InvalidInput(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn healthy_heartbeat_keeps_the_connection_and_a_silent_peer_kills_it() {
        let cfg = SocketConfig {
            heartbeat_interval: Duration::from_secs(15),
            heartbeat_timeout: Duration::from_secs(15),
            ..SocketConfig::default()
        };
        let (c, mut peer, _e, _t, _r) = start(&cfg);
        // Answer the first two pings.
        for _ in 0..2 {
            let Some(Out::Ping(cid)) = peer.rx.recv().await else {
                panic!("expected ping")
            };
            peer.tx.send(Inbound::Pong(cid)).await.unwrap();
        }
        assert!(!c.is_closed());
        // Ignore the third: the connection must close within the timeout.
        let Some(Out::Ping(_)) = peer.rx.recv().await else {
            panic!("expected ping")
        };
        tokio::time::timeout(Duration::from_secs(16), c.closed())
            .await
            .expect("heartbeat timeout closes the connection");
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limit_applies_to_requests_but_not_pings() {
        let cfg = SocketConfig {
            rate_limit: 2,
            rate_period: Duration::from_secs(1),
            ..cfg()
        };
        let (c, mut peer, _e, _t, _r) = start(&cfg);
        let t0 = tokio::time::Instant::now();
        for _ in 0..4 {
            c.send(Envelope::default()).await.unwrap();
        }
        for _ in 0..4 {
            next_envelope(&mut peer).await;
        }
        assert_eq!(
            t0.elapsed(),
            Duration::from_secs(1),
            "two immediately, two after one window"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_token_stops_every_task() {
        let (c, _peer, _e, tracker, root) = start(&cfg());
        root.cancel();
        tracker.close();
        tracker.wait().await;
        assert!(c.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_transport_that_stops_draining_cannot_pin_the_writer() {
        let (c, _peer, _e, tracker, root) = start(&cfg());
        // The peer never reads: fill the link (64) and the writer's own queue.
        for _ in 0..80 {
            let _ =
                tokio::time::timeout(Duration::from_millis(10), c.send(Envelope::default())).await;
        }
        root.cancel();
        tracker.close();
        tokio::time::timeout(Duration::from_secs(1), tracker.wait())
            .await
            .expect("every task stops although the link is full");
    }

    #[tokio::test(start_paused = true)]
    async fn raw_chunks_for_cids_nobody_waits_for_are_not_buffered() {
        let (c, mut peer, _e, _t, _r) = start(&cfg());
        let req = tokio::spawn({
            let c = c.clone();
            async move { c.api_request("ListClanDescs", Bytes::new(), None).await }
        });
        let sent = next_envelope(&mut peer).await;
        let cid = u16::try_from(sent.cid).unwrap();
        // A stray multi-chunk stream for an unknown cid must not complete or disturb our request.
        let stray = cid.wrapping_add(100);
        for code in [0, 0xFF] {
            peer.tx
                .send(Inbound::Chunk(RawChunk {
                    cid: stray,
                    code,
                    payload: Bytes::from_static(b"junk"),
                }))
                .await
                .unwrap();
        }
        peer.tx
            .send(Inbound::Chunk(RawChunk {
                cid,
                code: 0,
                payload: Bytes::from_static(b"he"),
            }))
            .await
            .unwrap();
        peer.tx
            .send(Inbound::Chunk(RawChunk {
                cid,
                code: 0xFF,
                payload: Bytes::from_static(b"llo"),
            }))
            .await
            .unwrap();
        assert_eq!(&req.await.unwrap().unwrap()[..], b"hello");
    }

    #[tokio::test(start_paused = true)]
    async fn chunks_after_a_timeout_release_the_partial_buffer() {
        let mut asm = RawAssembler::default();
        let (c, _peer, _e, _t, _r) = start(&cfg());
        let (cid, rx) = c.inner.pending.register().unwrap();
        c.handle_chunk(
            &RawChunk {
                cid,
                code: 0,
                payload: Bytes::from_static(b"part"),
            },
            &mut asm,
        );
        assert_eq!(asm.buffered(), 4);
        c.inner.pending.cancel(cid);
        drop(rx);
        c.handle_chunk(
            &RawChunk {
                cid,
                code: 0,
                payload: Bytes::from_static(b"more"),
            },
            &mut asm,
        );
        assert_eq!((asm.buffered(), asm.in_flight()), (0, 0));
    }
}
