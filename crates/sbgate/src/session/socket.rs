//! The engine's live socket: Socket.IO 5 over one WebSocket, as much of it
//! as is used here - events, and questions with an answer
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use tungstenite::http::{HeaderValue, Uri};
use tungstenite::{Message, WebSocket};
use ureq::{Proxy, ProxyProtocol};

use sbcommon::api::{Api, errors_told, is_here, tls_config};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::pace::paced;

const OPENED_IN: Duration = Duration::from_secs(10);
const ANSWERED_IN: Duration = Duration::from_secs(30);
/// How long a read waits: a question asked meanwhile leaves after it
const TURN: Duration = Duration::from_millis(25);
/// Between tries to connect again, the last one from then on
const TRIES: [u64; 4] = [1, 2, 5, 10];

#[derive(Clone, Debug)]
pub enum News {
    /// Connected again: what was listened to is not any more
    Again,
    Lost(String),
    /// Not taken any more: it does not try again by itself
    Refused(String),
    Event(String, Value),
}

type Reply = Box<dyn FnOnce(Result<Value>) + Send>;

enum Order {
    Ask(String, Vec<Value>, Reply),
    /// Signed in anew: to be opened now, one that is open too. It is whose it
    /// was opened by
    Open,
    End,
}

/// Why a link is served no more
enum Left {
    Ended,
    Lost(String),
    Anew,
}

/// Asks over the socket. Cheap to copy
#[derive(Clone)]
pub struct Asker(Sender<Order>);

impl Asker {
    /// The answer is given to `reply`, on the socket's own thread
    pub fn ask_then(
        &self,
        event: &str,
        args: Vec<Value>,
        reply: impl FnOnce(Result<Value>) + Send + 'static,
    ) {
        let order = Order::Ask(event.to_owned(), args, Box::new(reply));
        if let Err(mpsc::SendError(Order::Ask(_, _, reply))) = self.0.send(order) {
            reply(Err(not_connected()));
        }
    }

    pub fn ask(&self, event: &str, args: Vec<Value>) -> Result<Value> {
        let (tx, rx) = mpsc::channel();
        self.ask_then(event, args, move |answer| {
            let _ = tx.send(answer);
        });
        rx.recv_timeout(ANSWERED_IN + Duration::from_secs(1))
            .unwrap_or_else(|_| Err(late()))
    }

    pub fn open_again(&self) {
        let _ = self.0.send(Order::Open);
    }
}

pub struct Socket {
    asker: Asker,
    thread: Option<JoinHandle<()>>,
}

impl Socket {
    /// Connects, and from then on connects again whenever it is lost
    /// The socket is under the API, and opened by the same cookie
    pub fn open(api: Api, news: impl Fn(News) + Send + 'static) -> Result<Self> {
        let link = Link::open(&api)?;
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || keep(&api, link, &rx, &news));
        Ok(Self {
            asker: Asker(tx),
            thread: Some(thread),
        })
    }

    pub fn asker(&self) -> Asker {
        self.asker.clone()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = self.asker.0.send(Order::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn not_connected() -> Failure {
    Failure::new(Exit::NotReached, "Not connected at the moment")
}

fn late() -> Failure {
    Failure::new(Exit::NotReached, "The host did not answer in time")
}

fn keep(api: &Api, first: Link, orders: &Receiver<Order>, news: &dyn Fn(News)) {
    let mut link = Some(first);
    let (mut tries, mut anew) = (0, false);
    loop {
        if let Some(open) = link.take() {
            anew = match open.serve(orders, news) {
                Left::Ended => return,
                Left::Lost(why) => {
                    news(News::Lost(why));
                    false
                }
                Left::Anew => true,
            };
            tries = 0;
        }
        /* At once after a sign-in: nothing was lost */
        let at_once = std::mem::take(&mut anew);
        if !at_once {
            let wait = TRIES[tries.min(TRIES.len() - 1)];
            tries += 1;
            let until = Instant::now() + paced(Duration::from_secs(wait));
            if refuse_until(Some(until), orders, &not_connected()) == Waited::End {
                return;
            }
        }
        match open_anew(api) {
            Ok(open) => {
                link = Some(open);
                news(News::Again);
            }
            Err(e) if e.exit == Exit::NoToken => {
                let more = if api.is_through_gate() {
                    ""
                } else {
                    ". Leave with exit, and connect again"
                };
                news(News::Refused(format!("{}{more}", e.message)));
                if refuse_until(None, orders, &e) == Waited::End {
                    return;
                }
                tries = 0;
            }
            Err(e) if at_once => news(News::Lost(e.message)),
            Err(_) => {}
        }
    }
}

/// The gate's cookie ends before the sign-in may: another one is asked for,
/// once
fn open_anew(api: &Api) -> Result<Link> {
    let known = api.cookie();
    match Link::open(api) {
        Err(e) if e.exit == Exit::NoToken && api.is_through_gate() => {
            api.renew(&known)?;
            Link::open(api)
        }
        opened => opened,
    }
}

#[derive(PartialEq)]
enum Waited {
    GoOn,
    End,
}

/// Refuses what is asked meanwhile
fn refuse_until(until: Option<Instant>, orders: &Receiver<Order>, why: &Failure) -> Waited {
    loop {
        let left = until.map_or(Duration::from_secs(3600), |u| {
            u.saturating_duration_since(Instant::now())
        });
        match orders.recv_timeout(left) {
            Ok(Order::Ask(_, _, reply)) => reply(Err(why.clone())),
            Ok(Order::End) | Err(RecvTimeoutError::Disconnected) => return Waited::End,
            Ok(Order::Open) => return Waited::GoOn,
            Err(RecvTimeoutError::Timeout) if until.is_some() => return Waited::GoOn,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        }
    }
}

struct Link {
    ws: WebSocket<Stream>,
    /// Nothing heard for this long: it is gone, though no one said so
    silence: Duration,
}

impl Link {
    fn open(api: &Api) -> Result<Self> {
        let lost =
            |why: String| Failure::new(Exit::NotReached, format!("No live connection: {why}"));
        let base = api.base();
        let uri: Uri = base.parse().map_err(|_| lost("not an address".into()))?;
        let secure = uri.scheme_str() == Some("https");
        let host = uri.host().unwrap_or_default();
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });

        let tcp = match proxy_for(base, &uri) {
            None => reach(bare, port),
            Some(proxy) => through(&proxy, &format!("{host}:{port}")),
        }
        .map_err(|e| lost(e.to_string()))?;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(OPENED_IN));
        let _ = tcp.set_write_timeout(Some(OPENED_IN));
        let stream = if secure {
            let config: Arc<ClientConfig> = tls_config(base)?;
            let name = ServerName::try_from(bare.to_owned()).map_err(|e| lost(e.to_string()))?;
            let tls = ClientConnection::new(config, name).map_err(|e| lost(e.to_string()))?;
            Stream::Tls(Box::new(StreamOwned::new(tls, tcp)))
        } else {
            Stream::Plain(tcp)
        };

        let url = format!(
            "{}://{}{}/socket.io/?EIO=4&transport=websocket",
            if secure { "wss" } else { "ws" },
            uri.authority().map(|a| a.as_str()).unwrap_or_default(),
            uri.path().trim_end_matches('/'),
        );
        let mut request = url.into_client_request().map_err(|e| lost(e.to_string()))?;
        let mut cookie = HeaderValue::from_str(&api.cookie()).map_err(|e| lost(e.to_string()))?;
        cookie.set_sensitive(true);
        request.headers_mut().insert("Cookie", cookie);

        let (mut ws, _) = tungstenite::client::client(request, stream).map_err(|e| match e {
            HandshakeError::Failure(tungstenite::Error::Http(answer))
                if matches!(answer.status().as_u16(), 401 | 403) =>
            {
                signed_out("not taken")
            }
            HandshakeError::Failure(e) => lost(e.to_string()),
            HandshakeError::Interrupted(_) => lost("it did not answer in time".into()),
        })?;

        let hello = read_text(&mut ws).map_err(|e| lost(e.to_string()))?;
        let hello: Value = hello
            .strip_prefix('0')
            .and_then(|t| serde_json::from_str(t).ok())
            .ok_or_else(|| lost("the answer is not SyncBridge's".into()))?;
        let ms = |name: &str| hello[name].as_u64().unwrap_or(30_000);
        let silence = Duration::from_millis(ms("pingInterval") + ms("pingTimeout"));
        ws.send(Message::text("40"))
            .map_err(|e| lost(e.to_string()))?;
        loop {
            let text = read_text(&mut ws).map_err(|e| lost(e.to_string()))?;
            if text.starts_with("40") {
                break;
            }
            if let Some(why) = text.strip_prefix("44") {
                let why: Value = serde_json::from_str(why).unwrap_or_default();
                return Err(signed_out(why["message"].as_str().unwrap_or("not taken")));
            }
            if text.starts_with('2') {
                ws.send(Message::text("3"))
                    .map_err(|e| lost(e.to_string()))?;
            }
        }
        let _ = ws.get_ref().tcp().set_read_timeout(Some(TURN));
        Ok(Self { ws, silence })
    }

    /// Until it is told to end, or to be opened anew, or is lost
    fn serve(mut self, orders: &Receiver<Order>, news: &dyn Fn(News)) -> Left {
        let mut asked: HashMap<u64, (Instant, Reply)> = HashMap::new();
        let mut next = 0;
        let mut heard = Instant::now();
        let why = 'on: loop {
            loop {
                match orders.try_recv() {
                    Ok(Order::Ask(event, args, reply)) => {
                        let mut call = vec![json!(event)];
                        call.extend(args);
                        asked.insert(next, (Instant::now(), reply));
                        let sent = self
                            .ws
                            .send(Message::text(format!("42{next}{}", Value::Array(call))));
                        next += 1;
                        if let Err(e) = sent {
                            break 'on Left::Lost(lost_by(&e));
                        }
                    }
                    Ok(Order::Open) => {
                        self.close();
                        break 'on Left::Anew;
                    }
                    Ok(Order::End) | Err(TryRecvError::Disconnected) => {
                        self.close();
                        return Left::Ended;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            match self.ws.read() {
                Ok(Message::Text(text)) => {
                    heard = Instant::now();
                    match heed(text.as_str()) {
                        Heard::Ping => {
                            if let Err(e) = self.ws.send(Message::text("3")) {
                                break Left::Lost(lost_by(&e));
                            }
                        }
                        Heard::Event(name, body) => news(News::Event(name, body)),
                        Heard::Answer(id, answer) => {
                            if let Some((_, reply)) = asked.remove(&id) {
                                reply(answer);
                            }
                        }
                        Heard::End => break Left::Lost("the host closed it".into()),
                        Heard::Other => {}
                    }
                }
                Ok(_) => heard = Instant::now(),
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if heard.elapsed() > self.silence {
                        break Left::Lost("nothing is heard from it".into());
                    }
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    break Left::Lost("the host closed it".into());
                }
                Err(e) => break Left::Lost(lost_by(&e)),
            }
            let over: Vec<u64> = asked
                .iter()
                .filter(|(_, (at, _))| at.elapsed() > ANSWERED_IN)
                .map(|(id, _)| *id)
                .collect();
            for id in over {
                if let Some((_, reply)) = asked.remove(&id) {
                    reply(Err(late()));
                }
            }
        };
        for (_, (_, reply)) in asked {
            reply(Err(not_connected()));
        }
        why
    }

    fn close(&mut self) {
        let _ = self.ws.send(Message::text("41"));
        let _ = self.ws.close(None);
    }
}

fn signed_out(why: &str) -> Failure {
    Failure::new(Exit::NoToken, format!("The sign-in is over: {why}"))
}

/// The one the HTTP requests take too: never for this machine
fn proxy_for(base: &str, uri: &Uri) -> Option<Proxy> {
    if is_here(base) {
        return None;
    }
    Proxy::try_from_env().filter(|p| !p.is_no_proxy(uri))
}

fn through(proxy: &Proxy, to: &str) -> io::Result<TcpStream> {
    if proxy.protocol() != ProxyProtocol::Http {
        return Err(io::Error::other(
            "of the proxies, only one spoken to by http:// carries it",
        ));
    }
    let stream = reach(proxy.host(), proxy.port())?;
    stream.set_read_timeout(Some(OPENED_IN))?;
    let user = proxy
        .username()
        .map(|user| format!("{user}:{}", proxy.password().unwrap_or_default()));
    tunnel(stream, to, user.as_deref())
}

/// Asks a proxy for the way to an address (CONNECT). Its answer is read to its
/// end and no further: what follows is the other side's
fn tunnel(mut stream: TcpStream, to: &str, user: Option<&str>) -> io::Result<TcpStream> {
    let user = user.map_or_else(String::new, |user| {
        format!(
            "Proxy-Authorization: Basic {}\r\n",
            BASE64_STANDARD.encode(user)
        )
    });
    write!(stream, "CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n{user}\r\n")?;
    let mut answer = vec![];
    while !answer.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if answer.len() > 16 * 1024 || stream.read(&mut byte)? == 0 {
            return Err(io::Error::other("the proxy did not answer as one"));
        }
        answer.push(byte[0]);
    }
    let first = String::from_utf8_lossy(&answer);
    let status = first.split_whitespace().nth(1).unwrap_or_default();
    if status.starts_with('2') {
        Ok(stream)
    } else {
        Err(io::Error::other(format!("the proxy refused it ({status})")))
    }
}

fn reach(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no such address");
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, OPENED_IN) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// In plain words: how the other side went is no matter to a person
fn lost_by(e: &tungstenite::Error) -> String {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    use tungstenite::error::ProtocolError;
    let gone = match e {
        tungstenite::Error::Io(e) => matches!(
            e.kind(),
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe
        ),
        tungstenite::Error::Protocol(p) => {
            matches!(p, ProtocolError::ResetWithoutClosingHandshake)
        }
        _ => false,
    };
    if gone {
        "the other side closed it".into()
    } else {
        e.to_string()
    }
}

fn read_text(ws: &mut WebSocket<Stream>) -> std::result::Result<String, tungstenite::Error> {
    loop {
        match ws.read()? {
            Message::Text(text) => return Ok(text.as_str().to_owned()),
            Message::Close(_) => return Err(tungstenite::Error::ConnectionClosed),
            _ => {}
        }
    }
}

enum Heard {
    Ping,
    Event(String, Value),
    Answer(u64, Result<Value>),
    End,
    Other,
}

/// What one text of the socket is
fn heed(text: &str) -> Heard {
    match text.as_bytes() {
        [b'2', ..] => Heard::Ping,
        [b'1', ..] | [b'4', b'1', ..] => Heard::End,
        [b'4', kind @ (b'2' | b'3'), ..] => {
            let rest = &text[2..];
            let at = rest.find('[').unwrap_or(rest.len());
            let Ok(Value::Array(mut items)) = serde_json::from_str::<Value>(&rest[at..]) else {
                return Heard::Other;
            };
            if *kind == b'3' {
                let answer = if items.is_empty() {
                    Value::Null
                } else {
                    items.swap_remove(0)
                };
                return match rest[..at].parse() {
                    Ok(id) => Heard::Answer(id, answer_of(answer)),
                    Err(_) => Heard::Other,
                };
            }
            let mut items = items.into_iter();
            match items.next() {
                Some(Value::String(name)) => Heard::Event(name, items.next().unwrap_or_default()),
                _ => Heard::Other,
            }
        }
        _ => Heard::Other,
    }
}

/// `{ payload }`, or `{ errors }`
fn answer_of(mut answer: Value) -> Result<Value> {
    match errors_told(&answer) {
        Some(message) => Err(Failure::failed(message)),
        None => Ok(answer["payload"].take()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_through_a_proxy() {
        let ask = |answer: &'static str| {
            let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let to = proxy.local_addr().unwrap();
            let other = std::thread::spawn(move || {
                let (mut stream, _) = proxy.accept().unwrap();
                let mut asked = vec![];
                while !asked.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    asked.push(byte[0]);
                }
                stream.write_all(answer.as_bytes()).unwrap();
                String::from_utf8(asked).unwrap()
            });
            let through = tunnel(
                TcpStream::connect(to).unwrap(),
                "gate.example:443",
                Some("eve:made-up"),
            );
            (through, other.join().unwrap())
        };
        let (through, asked) = ask("HTTP/1.1 200 OK\r\nVia: x\r\n\r\nthe other side");
        assert!(asked.starts_with("CONNECT gate.example:443 HTTP/1.1\r\n"));
        assert!(asked.contains("Proxy-Authorization: Basic ZXZlOm1hZGUtdXA=\r\n"));
        let mut next = String::new();
        through.unwrap().read_to_string(&mut next).unwrap();
        assert_eq!(next, "the other side");
        let (through, _) = ask("HTTP/1.1 407 No\r\n\r\n");
        assert!(through.unwrap_err().to_string().contains("407"));
        assert!(ask("").0.is_err());
        let here = "http://127.0.0.1:1/api";
        assert!(proxy_for(here, &here.parse().unwrap()).is_none());
    }

    #[test]
    fn heeds_what_the_socket_says() {
        assert!(matches!(heed("2"), Heard::Ping));
        assert!(matches!(heed("41"), Heard::End));
        assert!(matches!(heed("42nonsense"), Heard::Other));
        assert!(matches!(heed(""), Heard::Other));
        match heed(r#"42["workers/remove","a1"]"#) {
            Heard::Event(name, body) => {
                assert_eq!((name.as_str(), body), ("workers/remove", json!("a1")));
            }
            _ => panic!(),
        }
        match heed(r#"4312[{"payload":[1]}]"#) {
            Heard::Answer(12, Ok(v)) => assert_eq!(v, json!([1])),
            _ => panic!(),
        }
        match heed(r#"430[{"errors":[{"message":"No such worker"}]}]"#) {
            Heard::Answer(0, Err(e)) => assert_eq!(e.message, "No such worker"),
            _ => panic!(),
        }
    }
}
