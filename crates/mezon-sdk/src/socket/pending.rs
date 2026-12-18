//! In-flight request table. Allocates cids 1..=65535 (wrapping, skipping live ones: research D5) and
//! fails every waiter with `Disconnected` when the connection dies (fixes W5).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use mezon_protocol::rtapi::Envelope;
use tokio::sync::oneshot;

use crate::error::{Error, Result};

/// What a request resolves to.
#[derive(Debug)]
// Envelope is large; boxing would add an allocation per response for no benefit here.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Reply {
    Envelope(Envelope),
    Raw { code: u16, body: Bytes },
}

type Waiter = oneshot::Sender<Result<Reply>>;

#[derive(Debug, Default)]
struct Inner {
    next: u16,
    map: HashMap<u16, Waiter>,
    closed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Pending {
    inner: Mutex<Inner>,
}

impl Pending {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Poisoning cannot leave the table inconsistent (all operations are single statements on it).
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reserve a cid and the receiver for its reply.
    pub(crate) fn register(&self) -> Result<(u16, oneshot::Receiver<Result<Reply>>)> {
        let mut g = self.lock();
        if g.closed {
            return Err(Error::Disconnected);
        }
        for _ in 0..u16::MAX {
            let cid = if g.next == 0 { 1 } else { g.next };
            g.next = if cid == u16::MAX { 1 } else { cid + 1 };
            if let Entry::Vacant(slot) = g.map.entry(cid) {
                let (tx, rx) = oneshot::channel();
                slot.insert(tx);
                return Ok((cid, rx));
            }
        }
        Err(Error::Protocol(
            "too many requests in flight (65535)".into(),
        ))
    }

    /// Resolve `cid`. Returns false when nobody waits for it (late or duplicate reply).
    pub(crate) fn complete(&self, cid: u16, reply: Result<Reply>) -> bool {
        let waiter = self.lock().map.remove(&cid);
        match waiter {
            Some(tx) => {
                let _ = tx.send(reply); // receiver may have timed out concurrently
                true
            }
            None => false,
        }
    }

    /// Whether someone waits for `cid`.
    pub(crate) fn is_waiting(&self, cid: u16) -> bool {
        self.lock().map.contains_key(&cid)
    }

    /// Forget `cid` (caller timed out or was cancelled).
    pub(crate) fn cancel(&self, cid: u16) {
        self.lock().map.remove(&cid);
    }

    /// Fail everything and refuse new registrations.
    pub(crate) fn close(&self) {
        let drained: Vec<Waiter> = {
            let mut g = self.lock();
            g.closed = true;
            g.map.drain().map(|(_, w)| w).collect()
        };
        for w in drained {
            let _ = w.send(Err(Error::Disconnected));
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn complete_delivers_once() {
        let p = Pending::default();
        let (cid, rx) = p.register().unwrap();
        assert_eq!(cid, 1);
        assert!(p.complete(
            cid,
            Ok(Reply::Raw {
                code: 0,
                body: Bytes::from_static(b"x")
            })
        ));
        assert!(
            !p.complete(cid, Err(Error::Closed)),
            "second completion finds nobody"
        );
        assert!(matches!(
            rx.await.unwrap().unwrap(),
            Reply::Raw { code: 0, .. }
        ));
    }

    #[tokio::test]
    async fn close_fails_all_waiters_with_disconnected() {
        let p = Pending::default();
        let (_, a) = p.register().unwrap();
        let (_, b) = p.register().unwrap();
        p.close();
        assert!(matches!(a.await.unwrap(), Err(Error::Disconnected)));
        assert!(matches!(b.await.unwrap(), Err(Error::Disconnected)));
        assert!(matches!(p.register(), Err(Error::Disconnected)));
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn cids_wrap_and_skip_live_entries() {
        let p = Pending::default();
        p.lock().next = u16::MAX;
        let (c1, _r1) = p.register().unwrap();
        assert_eq!(c1, u16::MAX);
        let (c2, _r2) = p.register().unwrap();
        assert_eq!(c2, 1, "wraps to 1, never 0");
        p.lock().next = u16::MAX; // force a collision with the live cid 65535 and 1
        let (c3, _r3) = p.register().unwrap();
        assert_eq!(c3, 2, "skips in-flight cids");
    }

    #[test]
    fn cancel_frees_the_cid() {
        let p = Pending::default();
        let (cid, _rx) = p.register().unwrap();
        assert!(p.is_waiting(cid));
        p.cancel(cid);
        assert!(!p.is_waiting(cid));
        assert_eq!(p.len(), 0);
        assert!(!p.complete(cid, Err(Error::Closed)));
    }

    #[test]
    fn exhaustion_is_an_error_not_a_hang() {
        let p = Pending::default();
        let mut keep = Vec::new();
        for _ in 0..u16::MAX {
            keep.push(p.register().unwrap());
        }
        assert!(p.register().is_err());
    }
}
