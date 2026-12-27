//! Thread-safe scoped signal/slot event system.
//!
//! Faithful Rust port of `libaegisub/include/libaegisub/signal.h`, providing RAII
//! [`Connection`] handles that automatically disconnect on drop, plus `block`/`unblock`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;

trait Disconnectable: Send + Sync {
    fn disconnect(&self, id: u64);
}

struct SlotEntry<A> {
    id: u64,
    blocked: Arc<AtomicBool>,
    callback: Arc<dyn Fn(&A) + Send + Sync>,
}

struct SignalInner<A> {
    slots: Mutex<Vec<SlotEntry<A>>>,
    next_id: AtomicU64,
}

impl<A: Send + Sync> Disconnectable for SignalInner<A> {
    fn disconnect(&self, id: u64) {
        let mut slots = self.slots.lock();
        slots.retain(|s| s.id != id);
    }
}

/// RAII handle representing a connection to a [`Signal`].
///
/// Automatically disconnects the slot when dropped (unless manually disconnected earlier).
pub struct Connection {
    id: u64,
    blocked: Arc<AtomicBool>,
    signal: Mutex<Option<Weak<dyn Disconnectable>>>,
}

impl Connection {
    /// Manually disconnect this slot from its signal.
    pub fn disconnect(&self) {
        if let Some(weak) = self.signal.lock().take() {
            if let Some(sig) = weak.upgrade() {
                sig.disconnect(self.id);
            }
        }
    }

    /// Temporarily block delivery of signals to this slot.
    pub fn block(&self) {
        self.blocked.store(true, Ordering::SeqCst);
    }

    /// Re-enable delivery of signals to this slot.
    pub fn unblock(&self) {
        self.blocked.store(false, Ordering::SeqCst);
    }

    /// Returns `true` if delivery is currently blocked.
    pub fn is_blocked(&self) -> bool {
        self.blocked.load(Ordering::SeqCst)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// A typed pub/sub signal that notifies connected slots with `&A`.
pub struct Signal<A: Send + Sync + 'static> {
    inner: Arc<SignalInner<A>>,
}

impl<A: Send + Sync + 'static> Default for Signal<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: Send + Sync + 'static> Signal<A> {
    /// Create a new `Signal`.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(SignalInner {
                slots: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
            }),
        }
    }

    /// Connect a listener closure and return a scoped [`Connection`].
    #[must_use = "Dropping a Connection immediately disconnects the slot"]
    pub fn connect<F>(&self, slot: F) -> Connection
    where
        F: Fn(&A) + Send + Sync + 'static,
    {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let blocked = Arc::new(AtomicBool::new(false));
        self.inner.slots.lock().push(SlotEntry {
            id,
            blocked: Arc::clone(&blocked),
            callback: Arc::new(slot),
        });
        let weak: Weak<dyn Disconnectable> = Arc::downgrade(&self.inner) as Weak<dyn Disconnectable>;
        Connection {
            id,
            blocked,
            signal: Mutex::new(Some(weak)),
        }
    }

    /// Emit the signal to all currently connected, unblocked slots.
    ///
    /// Safe against slots disconnecting themselves or other slots during emission.
    pub fn emit(&self, arg: &A) {
        let snapshot: Vec<(Arc<AtomicBool>, Arc<dyn Fn(&A) + Send + Sync>)> = {
            let slots = self.inner.slots.lock();
            slots
                .iter()
                .rev()
                .map(|s| (Arc::clone(&s.blocked), Arc::clone(&s.callback)))
                .collect()
        };

        for (blocked, cb) in snapshot {
            if !blocked.load(Ordering::SeqCst) {
                cb(arg);
            }
        }
    }

    /// Number of currently connected slots.
    pub fn connection_count(&self) -> usize {
        self.inner.slots.lock().len()
    }
}

/// Scope container holding multiple [`Connection`] handles so they all disconnect together on drop.
#[derive(Default)]
pub struct ConnectionScope {
    connections: Vec<Connection>,
}

impl ConnectionScope {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind(&mut self, conn: Connection) {
        self.connections.push(conn);
    }

    pub fn clear(&mut self) {
        self.connections.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI32;

    #[test]
    fn signal_connect_emit_block_drop() {
        let sig = Signal::<i32>::new();
        let sum = Arc::new(AtomicI32::new(0));

        let s1 = Arc::clone(&sum);
        let c1 = sig.connect(move |&v| {
            s1.fetch_add(v, Ordering::SeqCst);
        });
        let s2 = Arc::clone(&sum);
        let c2 = sig.connect(move |&v| {
            s2.fetch_add(v * 10, Ordering::SeqCst);
        });

        sig.emit(&2);
        assert_eq!(sum.load(Ordering::SeqCst), 22);

        c2.block();
        sig.emit(&3);
        assert_eq!(sum.load(Ordering::SeqCst), 25);

        c2.unblock();
        drop(c1);
        sig.emit(&1);
        assert_eq!(sum.load(Ordering::SeqCst), 35);
        assert_eq!(sig.connection_count(), 1);

        drop(c2);
        assert_eq!(sig.connection_count(), 0);
    }

    #[test]
    fn connection_survives_signal_drop() {
        let sig = Signal::<()>::new();
        let conn = sig.connect(|_| {});
        drop(sig);
        conn.disconnect(); // must not panic
    }
}
