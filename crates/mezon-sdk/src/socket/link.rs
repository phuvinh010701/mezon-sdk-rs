//! The transport-neutral link between the connection core and a concrete transport.

use mezon_protocol::rtapi::Envelope;
use tokio::sync::mpsc;

use super::frame::Inbound;

/// Something to send. Transports encode it (the WebSocket sends a `Ping` envelope, TCP a 3-byte frame).
#[derive(Debug)]
// Envelope is large; boxing would add an allocation per message for no benefit here.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Out {
    Envelope(Envelope),
    Ping(u16),
}

/// Both halves of a live connection. `rx` yields `None` when the peer or transport is gone.
#[derive(Debug)]
pub(crate) struct Link {
    pub tx: mpsc::Sender<Out>,
    pub rx: mpsc::Receiver<Inbound>,
}

/// The test-side counterpart of a [`Link`].
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Peer {
    pub rx: mpsc::Receiver<Out>,
    pub tx: mpsc::Sender<Inbound>,
}

#[cfg(test)]
pub(crate) fn pair() -> (Link, Peer) {
    let (out_tx, out_rx) = mpsc::channel(64);
    let (in_tx, in_rx) = mpsc::channel(64);
    (
        Link {
            tx: out_tx,
            rx: in_rx,
        },
        Peer {
            rx: out_rx,
            tx: in_tx,
        },
    )
}
