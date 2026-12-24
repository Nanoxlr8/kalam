//! Local servers that imitate the real services, faults included. One port speaks all protocols.
//!
//! The live endpoint is as strict as Google's: it checks every field name, wants the setup first, refuses empty turns,
//! closes when sound comes too fast, and writes the whole session again in every cleaned final. Anything a client must
//! not do is also noted in `violations`.
mod http;
mod live;

use crate::{Endpoints, EngineConfig, Keys};
pub use http::ClipPlan;
use kalam_core::Settings;
pub use live::{End, Greeting, LivePlan};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::watch;

/// The only key the servers accept.
pub const KEY: &str = "mock-key";

/// Something a client asked for.
#[derive(Clone, Debug)]
pub struct Seen {
    pub at: Instant,
    pub model: String,
    /// The JSON body without the sound, the setup message, or the form fields.
    pub body: serde_json::Value,
    pub audio_secs: f32,
}

#[derive(Default)]
struct Script {
    /// What is "said". Used by every plan without a text of its own.
    speech: String,
    live: LivePlan,
    next_live: VecDeque<LivePlan>,
    clips: HashMap<String, ClipPlan>,
    next_clips: HashMap<String, VecDeque<ClipPlan>>,
    seen: Vec<Seen>,
    violations: Vec<String>,
}

#[derive(Default)]
struct Shared {
    script: Mutex<Script>,
    connections: AtomicUsize,
    live_sockets: AtomicUsize,
    dialled: AtomicUsize,
    lookups: AtomicUsize,
    abandoned: AtomicUsize,
    /// Connections are accepted but nothing is ever answered.
    black_hole: AtomicBool,
}

impl Shared {
    fn script(&self) -> MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn violation(&self, what: impl Into<String>) {
        self.script().violations.push(what.into());
    }

    fn live_plan(&self) -> LivePlan {
        let mut script = self.script();
        let mut plan = script.next_live.pop_front().unwrap_or_else(|| script.live.clone());
        if plan.literal.is_empty() {
            plan.literal.clone_from(&script.speech);
        }
        plan
    }

    fn clip_plan(&self, model: &str) -> ClipPlan {
        let mut script = self.script();
        let next = script.next_clips.get_mut(model).and_then(VecDeque::pop_front);
        let mut plan = next.or_else(|| script.clips.get(model).cloned()).unwrap_or_default();
        if plan.parts.is_empty() {
            plan.parts = vec![script.speech.clone()];
        }
        plan
    }
}

/// Counts a connection for as long as it is open.
struct Count<'a>(&'a AtomicUsize);

impl<'a> Count<'a> {
    fn up(counter: &'a AtomicUsize) -> Count<'a> {
        counter.fetch_add(1, Ordering::SeqCst);
        Count(counter)
    }
}

impl Drop for Count<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct MockServer {
    address: SocketAddr,
    shared: Arc<Shared>,
    listening: watch::Sender<bool>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl MockServer {
    /// Listens on a free port of this PC, on threads of its own.
    pub fn start() -> io::Result<MockServer> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"))?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared::default());
        shared.script().speech = "عندنا meeting بكرة الصبح".into();
        let (listening, switch) = watch::channel(true);
        runtime.spawn(accept(listener, address, shared.clone(), switch));
        Ok(MockServer { address, shared, listening, runtime: Some(runtime) })
    }

    pub fn endpoints(&self) -> Endpoints {
        let http = format!("http://{}", self.address);
        Endpoints {
            gemini_https: http.clone(),
            gemini_wss: format!("ws://{}", self.address),
            elevenlabs_https: http.clone(),
            groq_https: http.clone(),
            downloads_https: http,
        }
    }

    /// Default settings and working keys for these providers.
    pub fn config(&self, providers: &[&str]) -> EngineConfig {
        EngineConfig {
            settings: Settings::default(),
            keys: Keys(providers.iter().map(|p| (p.to_string(), KEY.to_string())).collect()),
            endpoints: self.endpoints(),
            local_dir: std::path::PathBuf::new(),
        }
    }

    /// What the user is "saying" from now on.
    pub fn say(&self, words: &str) {
        self.shared.script().speech = words.to_string();
    }

    /// How live turns go from now on.
    pub fn live(&self, plan: LivePlan) {
        self.shared.script().live = plan;
    }

    /// For the next live turn only. Several are used up one after the other.
    pub fn next_live(&self, plan: LivePlan) {
        self.shared.script().next_live.push_back(plan);
    }

    /// How a model that takes recordings answers from now on.
    pub fn clip(&self, model: &str, plan: ClipPlan) {
        self.shared.script().clips.insert(model.into(), plan);
    }

    pub fn next_clip(&self, model: &str, plan: ClipPlan) {
        self.shared.script().next_clips.entry(model.into()).or_default().push_back(plan);
    }

    /// Every transcription asked for so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.shared.script().seen.clone()
    }

    pub fn violations(&self) -> Vec<String> {
        self.shared.script().violations.clone()
    }

    pub fn open_connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    pub fn open_live_sockets(&self) -> usize {
        self.shared.live_sockets.load(Ordering::SeqCst)
    }

    /// Live sockets opened since the start.
    pub fn dialled(&self) -> usize {
        self.shared.dialled.load(Ordering::SeqCst)
    }

    /// Model lookups, which cost no quota.
    pub fn lookups(&self) -> usize {
        self.shared.lookups.load(Ordering::SeqCst)
    }

    /// Requests whose client hung up before the answer.
    pub fn abandoned(&self) -> usize {
        self.shared.abandoned.load(Ordering::SeqCst)
    }

    /// False: connections are refused, as if this address did not exist.
    pub fn listen(&self, on: bool) {
        let _ = self.listening.send(on);
    }

    /// True: everything is accepted and nothing answered, like a connection that died without a word.
    pub fn black_hole(&self, on: bool) {
        self.shared.black_hole.store(on, Ordering::SeqCst);
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

async fn accept(listener: TcpListener, address: SocketAddr, shared: Arc<Shared>, mut switch: watch::Receiver<bool>) {
    let mut listener = Some(listener);
    loop {
        let on = *switch.borrow_and_update();
        if !on {
            listener = None;
        } else if listener.is_none() {
            listener = bind(address);
            if listener.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
        }
        tokio::select! {
            changed = switch.changed() => if changed.is_err() { return },
            Some(Ok((stream, _))) = async { Some(listener.as_ref()?.accept().await) } => {
                let shared = shared.clone();
                tokio::spawn(async move { serve(stream, shared).await });
            }
        }
    }
}

fn bind(address: SocketAddr) -> Option<TcpListener> {
    let socket = TcpSocket::new_v4().ok()?;
    socket.set_reuseaddr(true).ok()?;
    socket.bind(address).ok()?;
    socket.listen(64).ok()
}

async fn serve(stream: TcpStream, shared: Arc<Shared>) {
    let _count = Count::up(&shared.connections);
    let _ = stream.set_nodelay(true);
    let mut start = [0u8; 4];
    // Without taking it out of the stream: a WebSocket starts with an ordinary GET.
    let mut head = [0u8; 256];
    let known = loop {
        match stream.peek(&mut head).await {
            Ok(0) | Err(_) => return,
            Ok(n) if n >= 64 || head[..n].contains(&b'\n') => break n,
            Ok(_) => tokio::time::sleep(Duration::from_millis(1)).await,
        }
    };
    start.copy_from_slice(&head[..4]);
    if &start == b"GET " && head[..known].windows(4).any(|w| w == b"/ws/") {
        live::serve(stream, shared.clone()).await;
    } else {
        http::serve(stream, shared.clone()).await;
    }
}
