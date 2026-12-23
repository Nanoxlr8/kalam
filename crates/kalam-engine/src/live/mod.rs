//! The engine that listens while the user talks: one socket, one turn, one piece of speech.
//!
//! A socket is never used for a second turn. The cleaning mode remembers everything it heard on it and would write the
//! previous dictation again.
pub(crate) mod proto;
mod turn;

use crate::audio::length;
use crate::context::Context;
use crate::errors::{from_close, EngineError};
use crate::net::Socket;
use futures_util::future::LocalBoxFuture;
use futures_util::stream::{FuturesUnordered, StreamExt};
use futures_util::{FutureExt, SinkExt};
use kalam_core::Frame;
use proto::{ServerMessage, Setup};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep_until, timeout, Instant};
use tokio_tungstenite::tungstenite::Message;
pub(crate) use turn::LiveText;
use turn::Turn;

/// 40 ms while the user talks; up to 100 ms at a time when catching up.
const CHUNK: usize = 640;
const BIG_CHUNK: usize = 1_600;
/// A write that takes longer than this goes into a dead connection.
const WRITE_LIMIT: Duration = Duration::from_secs(4);
/// More speech than this without an answer at key-up: do not count on the final.
const HARD_OF_HEARING: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub(crate) enum LiveEvent {
    /// The first sound is on its way to the server.
    Started,
    /// Everything heard so far, literally.
    Heard(String),
    /// The server is about to close this socket.
    GoAway,
    /// Exactly one of these two is the last event.
    Done(LiveText),
    Failed(EngineError),
}

enum Order {
    Sound { frame: Frame, voiced: bool },
    End,
}

/// Lives inside the job's own task: dropping it closes the socket at once.
pub(crate) struct LiveTurn {
    orders: UnboundedSender<Order>,
    events: UnboundedReceiver<LiveEvent>,
    io: Option<LocalBoxFuture<'static, ()>>,
    unanswered: Rc<Cell<Duration>>,
}

impl LiveTurn {
    /// Dials (or uses the spare socket) at once. Sound may be pushed right away; it is held until the server is ready.
    pub fn start(cx: Rc<Context>, key: String, base: String, setup: Setup) -> LiveTurn {
        let (orders, orders_in) = unbounded_channel();
        let (events_out, events) = unbounded_channel();
        let unanswered = Rc::new(Cell::new(Duration::ZERO));
        let heard = unanswered.clone();
        let io = async move {
            let result = run(&cx, &key, &base, setup, orders_in, &events_out, &heard).await;
            // Nobody listening any more means the job is over.
            let _ = events_out.send(match result {
                Ok(text) => LiveEvent::Done(text),
                Err(e) => LiveEvent::Failed(e),
            });
        };
        LiveTurn { orders, events, io: Some(io.boxed_local()), unanswered }
    }

    pub fn push(&self, frame: Frame, voiced: bool) {
        let _ = self.orders.send(Order::Sound { frame, voiced });
    }

    /// No more sound will come.
    pub fn end(&self) {
        let _ = self.orders.send(Order::End);
    }

    /// The server has not reacted to the last seconds of speech.
    pub fn seems_deaf(&self) -> bool {
        self.unanswered.get() > HARD_OF_HEARING
    }

    /// Does the work and returns the next event. May be dropped and called again at any time without losing anything.
    /// Never returns again after the last event.
    pub async fn next(&mut self) -> LiveEvent {
        loop {
            if let Ok(event) = self.events.try_recv() {
                return event;
            }
            let Some(io) = &mut self.io else { return std::future::pending().await };
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => return event,
                _ = io => self.io = None,
            }
        }
    }
}

/// A socket whose setup was accepted. If the first try fails for a reason of the network, or takes too long (a spare
/// that died without a word), a second one is dialled next to it. No sound has been sent yet, so nothing is sent twice.
async fn open(cx: &Rc<Context>, key: &str, base: &str, setup: &Setup) -> Result<Socket, EngineError> {
    let fresh = || async { greet(cx.net.open_live(base, key).await?, setup).await }.boxed_local();
    let started = Instant::now();
    let mut tries = FuturesUnordered::new();
    tries.push(match cx.spares.take(base, key) {
        Some(socket) => greet(socket, setup).boxed_local(),
        None => fresh(),
    });
    let mut second = Some(started + cx.tuning.setup_patience);
    loop {
        tokio::select! {
            Some(result) = tries.next() => match result {
                Ok(socket) => return Ok(socket),
                Err(e) if e.is_transport() && second.take().is_some() => tries.push(fresh()),
                Err(e) if tries.is_empty() || !e.is_transport() => return Err(e),
                Err(_) => {}
            },
            _ = sleep_until(second.unwrap_or(started)), if second.is_some() => {
                second = None;
                tries.push(fresh());
            }
            _ = sleep_until(started + cx.tuning.open_limit) => return Err(EngineError::Stalled("the live service did not get ready".into())),
        }
    }
}

/// Sends the setup and waits until it is accepted. Sound sent before that can cancel the whole session.
async fn greet(mut socket: Socket, setup: &Setup) -> Result<Socket, EngineError> {
    write(&mut socket, setup.message()).await?;
    loop {
        if read(socket.next().await)?.is_some_and(|m| m.setup_complete.is_some()) {
            return Ok(socket);
        }
    }
}

async fn write(socket: &mut Socket, text: String) -> Result<(), EngineError> {
    match timeout(WRITE_LIMIT, socket.send(Message::text(text))).await {
        Ok(Ok(())) => Ok(()),
        // The reason is in the close frame, if there is one.
        Ok(Err(e)) => match socket.next().now_or_never() {
            Some(next) => Err(read(next).err().unwrap_or_else(|| EngineError::Dropped(e.to_string()))),
            None => Err(EngineError::Dropped(e.to_string())),
        },
        Err(_) => Err(EngineError::Stalled("the connection takes no more data".into())),
    }
}

/// Google sends its JSON in binary frames. None = nothing for us (a ping).
fn read(next: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>) -> Result<Option<ServerMessage>, EngineError> {
    let bytes = match next {
        Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
        Some(Ok(Message::Binary(bytes))) => bytes.to_vec(),
        Some(Ok(Message::Close(frame))) => {
            let (code, reason) = frame.map_or((1005, String::new()), |f| (f.code.into(), f.reason.to_string()));
            return Err(from_close(code, &reason));
        }
        Some(Ok(_)) => return Ok(None),
        Some(Err(e)) => return Err(EngineError::Dropped(e.to_string())),
        None => return Err(EngineError::Dropped("closed without a word".into())),
    };
    // One unreadable message is no reason to lose the dictation.
    let Ok(message) = serde_json::from_slice::<ServerMessage>(&bytes) else { return Ok(None) };
    match &message.error {
        Some(e) => {
            let body = serde_json::json!({ "error": { "message": e.message, "code": e.code } }).to_string();
            let status = e.code.as_u64().and_then(|c| u16::try_from(c).ok()).unwrap_or(500);
            Err(crate::errors::from_http(status, None, &body))
        }
        None => Ok(Some(message)),
    }
}

/// Lets sound through at a few times real speed, with a small burst allowed.
struct Pacer {
    /// Sound sent beyond what the server has had time for.
    ahead: Duration,
    at: Instant,
    rate: f32,
    burst: Duration,
}

impl Pacer {
    fn sent(&mut self, now: Instant, sound: Duration) {
        self.ahead = self.ahead.saturating_sub((now - self.at).mul_f32(self.rate)) + sound;
        self.at = now;
    }

    fn free_at(&self) -> Instant {
        self.at + self.ahead.saturating_sub(self.burst).div_f32(self.rate)
    }
}

async fn run(
    cx: &Rc<Context>,
    key: &str,
    base: &str,
    mut setup: Setup,
    mut orders: UnboundedReceiver<Order>,
    events: &UnboundedSender<LiveEvent>,
    unanswered: &Cell<Duration>,
) -> Result<LiveText, EngineError> {
    let t = &cx.tuning;
    if cx.hints_refused.get() {
        setup = setup.without_hints().unwrap_or(setup);
    }
    let mut socket = match open(cx, key, base, &setup).await {
        Err(EngineError::Refused(why)) => {
            // A language or word list this account does not accept must not cost the dictation.
            let plain = setup.without_hints().ok_or(EngineError::Refused(why))?;
            let socket = open(cx, key, base, &plain).await?;
            cx.hints_refused.set(true);
            socket
        }
        other => other?,
    };
    cx.reached();

    let mut turn = Turn::new(setup.smart, setup.source_text.is_some());
    let mut pacer = Pacer { ahead: Duration::ZERO, at: Instant::now(), rate: t.pace.max(1.0), burst: t.burst };
    let mut sound: Vec<i16> = Vec::with_capacity(BIG_CHUNK);
    let (mut started, mut voiced, mut ending, mut ended) = (false, false, false, false);
    loop {
        let now = Instant::now();
        let over_at = turn.over_at(t);
        if over_at.is_some_and(|at| at <= now) {
            return Ok(turn.result());
        }
        let free_at = pacer.free_at();
        let full = sound.len() >= CHUNK || ending;
        tokio::select! {
            biased;
            next = socket.next() => {
                let Some(message) = read(next)? else { continue };
                unanswered.set(Duration::ZERO);
                if message.go_away.is_some() {
                    let _ = events.send(LiveEvent::GoAway);
                }
                if turn.on_message(Instant::now(), &message) {
                    let _ = events.send(LiveEvent::Heard(turn.literal()));
                }
            }
            // Collect sound: always up to one chunk, more only while the pacer holds us back.
            order = orders.recv(), if !ending && (sound.len() < CHUNK || (free_at > now && sound.len() < BIG_CHUNK)) => match order {
                Some(Order::Sound { frame, voiced: v }) => {
                    sound.extend_from_slice(&frame);
                    voiced |= v;
                }
                // The job always ends a turn it wants an answer from.
                Some(Order::End) | None => ending = true,
            },
            _ = sleep_until(free_at), if !ended && full => {
                if !started {
                    write(&mut socket, proto::ACTIVITY_START.into()).await?;
                    started = true;
                    let _ = events.send(LiveEvent::Started);
                }
                if ending {
                    // Also makes sure that the turn is not empty, which the server refuses.
                    sound.resize(sound.len() + length_in_samples(t.trailing_silence).max(CHUNK), 0);
                }
                if voiced {
                    turn.sent_voice();
                    unanswered.set(unanswered.get() + length(sound.len()));
                    if unanswered.get() > t.deaf_after {
                        return Err(EngineError::Stalled("the live service stopped listening".into()));
                    }
                    voiced = false;
                }
                write(&mut socket, proto::audio(&sound)).await?;
                pacer.sent(Instant::now(), length(sound.len()));
                sound.clear();
                if ending {
                    write(&mut socket, proto::ACTIVITY_END.into()).await?;
                    turn.sent_end(Instant::now());
                    ended = true;
                }
            }
            _ = sleep_until(over_at.unwrap_or(now)), if over_at.is_some() => {}
        }
    }
}

fn length_in_samples(time: Duration) -> usize {
    (time.as_secs_f64() * f64::from(kalam_core::SAMPLE_RATE)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_back_sound_goes_out_at_four_times_real_speed() {
        let t0 = Instant::now();
        let mut pacer = Pacer { ahead: Duration::ZERO, at: t0, rate: 4.0, burst: Duration::from_millis(400) };
        let (mut now, chunk) = (t0, Duration::from_millis(100));
        for _ in 0..100 {
            now = now.max(pacer.free_at());
            pacer.sent(now, chunk);
        }
        // 10 s of sound, 0.4 s of it (and the last chunk) as a burst.
        let took = (now - t0).as_millis();
        assert!((2_350..=2_400).contains(&took), "{took} ms");
        // At real speed nothing ever waits.
        let mut pacer = Pacer { ahead: Duration::ZERO, at: t0, rate: 4.0, burst: Duration::from_millis(400) };
        for i in 0..100 {
            let now = t0 + chunk * i;
            assert!(pacer.free_at() <= now);
            pacer.sent(now, chunk);
        }
    }
}
