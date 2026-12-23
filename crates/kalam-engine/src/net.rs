//! Connections: system proxy, TLS, WebSocket dialling and the HTTP client.
use crate::errors::{brief, from_http, EngineError};
use futures_util::stream::{FuturesUnordered, StreamExt};
use hyper_util::client::proxy::matcher::{Intercept, Matcher};
use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::WebSocketStream;

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Io for T {}
type Wire = Box<dyn Io>;
pub(crate) type Socket = WebSocketStream<Wire>;

const LIVE_PATH: &str = "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// Start with the next address of a host when the current one has not answered by then (broken IPv6 is common).
const NEXT_ADDRESS: Duration = Duration::from_millis(250);

pub(crate) struct Net {
    connect: Duration,
    /// Rebuilt when the network changes: old connections may be dead, and the proxy setting may be another one.
    routes: RefCell<Rc<Routes>>,
}

struct Routes {
    proxies: Matcher,
    tls: tokio_native_tls::TlsConnector,
    /// The same with HTTP/2 on offer. Kept, because making one reads the certificates of the whole system.
    https: native_tls::TlsConnector,
    http: reqwest::Client,
}

impl Routes {
    fn new(connect: Duration) -> Result<Rc<Routes>, String> {
        let failed = |e| format!("TLS: {e}");
        let tls = native_tls::TlsConnector::new().map_err(failed)?;
        let https = native_tls::TlsConnector::builder().request_alpns(&["h2", "http/1.1"]).build().map_err(failed)?;
        Routes::with(connect, tls.into(), https)
    }

    fn with(connect: Duration, tls: tokio_native_tls::TlsConnector, https: native_tls::TlsConnector) -> Result<Rc<Routes>, String> {
        let http = http_client(connect, &https)?;
        Ok(Rc::new(Routes { proxies: Matcher::from_system(), tls, https, http }))
    }
}

fn http_client(connect: Duration, tls: &native_tls::TlsConnector) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls.clone())
        .connect_timeout(connect)
        .tcp_nodelay(true)
        .pool_idle_timeout(Duration::from_secs(90))
        // Pings only while a request is open: a connection that died unnoticed fails in seconds, not minutes.
        .http2_keep_alive_interval(Duration::from_secs(1))
        .http2_keep_alive_timeout(Duration::from_millis(1500))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kalam")
        .build()
        .map_err(|e| format!("HTTP client: {e}"))
}

impl Net {
    pub fn new(connect: Duration) -> Result<Net, String> {
        Ok(Net { connect, routes: RefCell::new(Routes::new(connect)?) })
    }

    pub fn http(&self) -> reqwest::Client {
        self.routes.borrow().http.clone()
    }

    /// A client without any open connection, for when the shared one may be stuck.
    pub fn fresh_http(&self) -> reqwest::Client {
        http_client(self.connect, &self.routes.borrow().https).unwrap_or_else(|_| self.http())
    }

    /// Forgets every pooled connection. Requests under way keep theirs.
    pub fn renew(&self) {
        let old = self.routes.borrow().clone();
        if let Ok(routes) = Routes::with(self.connect, old.tls.clone(), old.https.clone()) {
            self.routes.replace(routes);
        }
    }

    /// TCP, proxy tunnel and TLS to `base` ("https://host" or "wss://host"; "http"/"ws" without TLS).
    pub async fn connect(&self, base: &str) -> Result<Wire, EngineError> {
        let failed = |why: String| EngineError::Connect(brief(&why));
        let uri: http::Uri = base.parse().map_err(|e| failed(format!("{e}")))?;
        let host = uri.host().ok_or_else(|| failed("no host in the address".into()))?.to_string();
        let secure = matches!(uri.scheme_str(), Some("https" | "wss"));
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        let routes = self.routes.borrow().clone();
        // The proxy rules only know http and https.
        let plain = format!("{}://{host}:{port}/", if secure { "https" } else { "http" });
        let proxy = plain.parse().ok().and_then(|uri| routes.proxies.intercept(&uri));
        let whole = async {
            let wire: Wire = match proxy {
                Some(proxy) => tunnel(&routes, &proxy, &host, port).await?,
                None => Box::new(dial(&host, port).await?),
            };
            if !secure {
                return Ok(wire);
            }
            let tls = routes.tls.connect(host.trim_matches(['[', ']']), wire).await.map_err(|e| format!("TLS: {e}"))?;
            Ok(Box::new(tls) as Wire)
        };
        match timeout(self.connect, whole).await {
            Ok(done) => done.map_err(failed),
            Err(_) => Err(failed("timed out".into())),
        }
    }

    /// A live socket with the upgrade done and nothing sent yet. Costs no quota: the key is only looked at after setup.
    pub async fn open_live(&self, base: &str, key: &str) -> Result<Socket, EngineError> {
        let wire = self.connect(base).await?;
        let mut request = format!("{base}{LIVE_PATH}").into_client_request().map_err(|e| EngineError::Refused(e.to_string()))?;
        let mut key = HeaderValue::from_str(key).map_err(|_| EngineError::BadKey("it contains characters no key has".into()))?;
        key.set_sensitive(true);
        request.headers_mut().insert("x-goog-api-key", key);
        // The defaults set aside 128 KB per socket; these messages are tiny.
        let config = WebSocketConfig::default().read_buffer_size(8 * 1024).write_buffer_size(0);
        let upgrade = tokio_tungstenite::client_async_with_config(request, wire, Some(config));
        match timeout(self.connect, upgrade).await {
            Ok(Ok((socket, _))) => Ok(socket),
            Ok(Err(WsError::Http(refusal))) => {
                let body = refusal.body().as_deref().map(String::from_utf8_lossy).unwrap_or_default();
                Err(from_http(refusal.status().as_u16(), None, &body))
            }
            Ok(Err(e)) => Err(EngineError::Dropped(brief(&e.to_string()))),
            Err(_) => Err(EngineError::Stalled("WebSocket upgrade".into())),
        }
    }
}

/// Tries every address of the host, a new one every 250 ms, and takes the first that answers.
async fn dial(host: &str, port: u16) -> Result<TcpStream, String> {
    let host = host.trim_matches(['[', ']']);
    let found = tokio::net::lookup_host((host, port)).await.map_err(|e| format!("cannot find {host}: {e}"))?;
    let mut waiting = interleave(found.collect()).into_iter();
    let mut tries = FuturesUnordered::new();
    let mut last = format!("{host} has no address");
    loop {
        if let Some(address) = waiting.next() {
            tries.push(TcpStream::connect(address));
        } else if tries.is_empty() {
            return Err(last);
        }
        tokio::select! {
            Some(done) = tries.next() => match done {
                Ok(stream) => {
                    // The tiny end signal must not wait for more data to share a packet with.
                    stream.set_nodelay(true).map_err(|e| e.to_string())?;
                    return Ok(stream);
                }
                Err(e) => last = format!("{host}: {e}"),
            },
            _ = sleep(NEXT_ADDRESS), if waiting.len() > 0 => {}
        }
    }
}

/// IPv6 and IPv4 in turn, starting with what the system prefers.
fn interleave(found: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_is_v6 = found.first().is_some_and(SocketAddr::is_ipv6);
    let (a, b): (Vec<_>, Vec<_>) = found.into_iter().partition(|x| x.is_ipv6() == first_is_v6);
    let (mut a, mut b, mut out) = (a.into_iter(), b.into_iter(), Vec::new());
    loop {
        let pair = [a.next(), b.next()];
        if pair.iter().all(Option::is_none) {
            return out;
        }
        out.extend(pair.into_iter().flatten());
    }
}

/// HTTP CONNECT through the proxy Windows is set to.
async fn tunnel(routes: &Routes, proxy: &Intercept, host: &str, port: u16) -> Result<Wire, String> {
    let at = proxy.uri();
    let proxy_host = at.host().ok_or("the proxy address has no host")?;
    let secure = match at.scheme_str() {
        Some("http") | None => false,
        Some("https") => true,
        Some(other) => return Err(format!("{other} proxies are not supported")),
    };
    let tcp = dial(proxy_host, at.port_u16().unwrap_or(if secure { 443 } else { 80 })).await?;
    let mut wire: Wire = if secure {
        Box::new(routes.tls.connect(proxy_host, tcp).await.map_err(|e| format!("proxy TLS: {e}"))?)
    } else {
        Box::new(tcp)
    };
    let mut ask = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n").into_bytes();
    if let Some(auth) = proxy.basic_auth() {
        ask.extend_from_slice(b"Proxy-Authorization: ");
        ask.extend_from_slice(auth.as_bytes());
        ask.extend_from_slice(b"\r\n");
    }
    ask.extend_from_slice(b"\r\n");
    wire.write_all(&ask).await.map_err(|e| format!("proxy: {e}"))?;
    wire.flush().await.map_err(|e| format!("proxy: {e}"))?;
    // Byte by byte: whatever follows the head belongs to the tunnel.
    let mut head = Vec::with_capacity(256);
    while !head.ends_with(b"\r\n\r\n") {
        let byte = wire.read_u8().await.map_err(|e| format!("proxy: {e}"))?;
        head.push(byte);
        if head.len() > 16 * 1024 {
            return Err("the proxy's answer makes no sense".into());
        }
    }
    let status = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    let accepted = status.split(' ').nth(1).is_some_and(|code| code.starts_with('2'));
    accepted.then_some(wire).ok_or_else(|| format!("the proxy refused: {status}"))
}

/// What a failed `reqwest` call means. Never contains a key: keys only travel in headers.
pub(crate) fn from_reqwest(e: reqwest::Error) -> EngineError {
    let mut why = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(inner) = source {
        // The last one says what really happened ("connection refused").
        why = inner.to_string();
        source = inner.source();
    }
    let why = brief(&why);
    if e.is_connect() {
        EngineError::Connect(why)
    } else if e.is_timeout() {
        EngineError::Stalled(why)
    } else {
        EngineError::Dropped(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_alternate_between_families() {
        let v4 = |n: u8| SocketAddr::from(([127, 0, 0, n], 1));
        let v6 = |n: u16| SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, n], 1));
        assert_eq!(interleave(vec![v6(1), v6(2), v6(3), v4(1)]), vec![v6(1), v4(1), v6(2), v6(3)]);
        assert!(interleave(vec![]).is_empty());
    }
}
