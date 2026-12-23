//! One live socket that is always ready: connected, upgraded, nothing sent. It saves the dial at key-down and costs no
//! quota, because the service only looks at the key when the setup arrives.
use crate::net::{Net, Socket};
use crate::tuning::Tuning;
use futures_util::{FutureExt, StreamExt};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tokio::sync::Notify;
use tokio::time::{sleep_until, Instant};

#[derive(Clone, PartialEq)]
struct Address {
    base: String,
    key: String,
}

struct Spare {
    socket: Socket,
    address: Address,
    born: Instant,
}

pub(crate) struct Spares {
    net: Rc<Net>,
    tuning: Tuning,
    ready: RefCell<Option<Spare>>,
    /// Where to dial; None = the live engine is not in use.
    address: RefCell<Option<Address>>,
    /// Goes up when everything dialled so far became useless.
    generation: Cell<u64>,
    /// A new one is wanted.
    wanted: Cell<bool>,
    /// The generation being dialled right now.
    dialling: Cell<Option<u64>>,
    last_used: Cell<Instant>,
    changed: Notify,
}

impl Spares {
    pub fn new(net: Rc<Net>, tuning: Tuning) -> Spares {
        Spares {
            net,
            tuning,
            ready: RefCell::new(None),
            address: RefCell::new(None),
            generation: Cell::new(0),
            wanted: Cell::new(false),
            dialling: Cell::new(None),
            last_used: Cell::new(Instant::now()),
            changed: Notify::new(),
        }
    }

    /// Where the live engine is, or None when it is not used.
    pub fn aim(&self, address: Option<(&str, &str)>) {
        let address = address.map(|(base, key)| Address { base: base.into(), key: key.into() });
        if *self.address.borrow() != address {
            self.address.replace(address);
            self.renew();
        }
    }

    /// Whatever is connected or being dialled is worthless now: start over.
    pub fn renew(&self) {
        self.ready.take();
        self.generation.set(self.generation.get() + 1);
        self.dial();
        self.changed.notify_one();
    }

    /// Somebody dictates: have the next one ready.
    pub fn dial(&self) {
        self.last_used.set(Instant::now());
        if self.ready.borrow().is_none() && self.dialling.get() != Some(self.generation.get()) {
            self.wanted.set(true);
            self.changed.notify_one();
        }
    }

    /// The spare, if there is a living one for this address.
    pub fn take(&self, base: &str, key: &str) -> Option<Socket> {
        let mut spare = self.ready.take()?;
        self.changed.notify_one();
        let right = spare.address.base == base && spare.address.key == key;
        // The server has nothing to say before the setup, so anything to read means it closed the connection.
        let alive = spare.born.elapsed() < self.tuning.spare_age.mul_f32(1.25) && spare.socket.next().now_or_never().is_none();
        (right && alive).then_some(spare.socket)
    }

    pub fn is_ready(&self) -> bool {
        self.ready.borrow().is_some()
    }

    /// Keeps the spare fresh. Runs next to everything else and never returns. Without a spare it has no timer.
    pub async fn keep(&self) {
        loop {
            if self.wanted.take() {
                self.replace().await;
                continue;
            }
            let renew_at = self.ready.borrow().as_ref().map(|s| s.born + self.tuning.spare_age);
            tokio::select! {
                _ = self.changed.notified() => {}
                _ = sleep_until(renew_at.unwrap_or_else(Instant::now)), if renew_at.is_some() => {
                    if self.last_used.get().elapsed() < self.tuning.spare_idle {
                        self.wanted.set(true);
                    } else {
                        self.ready.take();
                    }
                }
            }
        }
    }

    /// Dials one. The old one stays until then; it may still work.
    async fn replace(&self) {
        let Some(address) = self.address.borrow().clone() else { return };
        let generation = self.generation.get();
        self.dialling.set(Some(generation));
        let dial = self.net.open_live(&address.base, &address.key);
        tokio::pin!(dial);
        loop {
            tokio::select! {
                // A failure is not reported: nobody is waiting, and the next key press tries again.
                done = &mut dial => {
                    let spare = done.ok().map(|socket| Spare { socket, address: address.clone(), born: Instant::now() });
                    self.ready.replace(spare);
                    break;
                }
                _ = self.changed.notified() => if self.generation.get() != generation { break },
            }
        }
        self.dialling.set(None);
    }
}
