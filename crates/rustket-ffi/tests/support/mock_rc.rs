//! A Rocket.Chat on 127.0.0.1 for the facade tests: REST and DDP on one port,
//! served by a thread of its own (the tests need no tokio runtime).
//!
//! ```ignore
//! let mock = MockRc::start();                       // default routes from fixtures
//! mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
//! let url = mock.url();                             // "http://127.0.0.1:<port>"
//! // ... drive the facade ...
//! mock.wait_request(|r| r.is("POST", "/api/v1/login"));
//! mock.stream("stream-notify-user", "<uid>/subscriptions-changed", json!(["updated", sub]));
//! mock.kill();                                      // drop the live DDP sockets
//! ```
//!
//! - **Routes**: `(method, path)` without the query → a [`Reply`]. The
//!   defaults answer what a session start and an initial load ask for, from
//!   `crates/rocketchat/tests/fixtures/`; [`MockRc::route`] and
//!   [`MockRc::route_fn`] replace or add one, [`MockRc::route_prefix`] answers
//!   every path that starts alike and has no route of its own. Any other path
//!   is a plain-text 404, like a server without that route.
//! - **Login**: `POST /api/v1/login` takes the next scripted reply
//!   ([`MockRc::push_login`]), then `login_success.json` (user [`UID`]).
//! - **Credentials**: every `/api/v1/` route but login and the public
//!   settings needs `x-user-id` [`UID`] and `x-auth-token` [`TOKEN`], and the
//!   DDP resume `login` needs [`TOKEN`]; otherwise REST answers 401
//!   (`error_not_logged_in.json`) and DDP a 403, as Rocket.Chat 8.9 does.
//!   [`MockRc::accept_token`] revokes the token (the server logged it out).
//!   [`MockRc::new_token`] makes further tokens, each valid until it is
//!   dropped or the user's are revoked, and only on this server.
//! - **Meteor methods over REST**: route [`method_path`]`(name)` (`POST`)
//!   and answer with [`Reply::method_result`] or [`Reply::method_error`];
//!   [`Request::method_frame`] reads the method's parameters.
//! - **Held replies**: [`Reply::held`] keeps a reply back until its [`Gate`]
//!   opens or is cut (the request is logged at once); [`Reply::hang`] never
//!   answers, and [`MockRc::abandoned`] counts those whose client closed the
//!   connection.
//! - **Public settings** come from a map ([`MockRc::set_setting`]), filtered by
//!   the `_id` query like the server does.
//! - **DDP**: `connect` → `connected`; the resume `login` → user [`UID`] (see
//!   Credentials);
//!   `sub` → `ready` (held until a gate opens for the subs that
//!   [`MockRc::hold_ready`] names, `nosub` for those of
//!   [`MockRc::refuse_subs`]; `connected` too, for the `connect`
//!   frames after [`MockRc::hold_connected`]); `ping` → `pong`; other methods →
//!   [`MockRc::method_result`] or `null` (none for those of
//!   [`MockRc::never_answer`]). [`MockRc::push`] and
//!   [`MockRc::stream`] send frames to every live DDP socket.
//! - **Faults**: [`MockRc::kill`] drops the live DDP sockets;
//!   [`MockRc::close`] closes the listening port (no new connection can be
//!   made, the live sockets stay), [`MockRc::shut`] ends those too, and
//!   [`MockRc::reopen`] opens the same port again; [`Reply::cut`] closes a
//!   REST connection once its request is read;
//!   [`MockRc::refuse`] drops every new connection (REST and DDP: the server is
//!   unreachable); [`MockRc::refuse_websocket`] answers the WebSocket with a
//!   404 (a proxy that passes only REST); [`MockRc::stall`] accepts new DDP sockets and never reads
//!   from them; [`MockRc::freeze`] stops reading the live ones;
//!   [`MockRc::mute`] makes the live ones read and drop every frame, answer
//!   nothing and notice only their end.
//! - **Sockets over time**: when each DDP socket was accepted and when the
//!   mock saw it end ([`MockRc::ddp_spans`], [`MockRc::ddp_overlap`]).
//! - **Interception**: [`MockRc::intercept`] sees every REST request before
//!   its route and may answer in its place, or hold or lose the route's answer.
//! - **After an answer**: [`Reply::then`] runs once the answer is written or
//!   broken off.
//! - **Log**: every REST request ([`MockRc::requests`]; a body over 1 MiB is
//!   left out) and every client DDP
//!   frame ([`MockRc::ddp_frames`]), with bounded waits that fail the test
//!   instead of hanging.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as Ws;

/// The user of `login_success.json` and `me.json`.
pub const UID: &str = "Er3h8XYKahaopbSA7";
/// The token of `login_success.json`.
pub const TOKEN: &str = "C5uOer_1-xJf6DBAgdPSOWfFWJPFL76k7wC_qx64k42";
/// How long the `wait_*` helpers wait before failing the test.
pub const WAIT: Duration = Duration::from_secs(10);
/// The most unread bytes [`MockRc::unread_ddp_bytes`] counts.
pub const UNREAD_PEEK: usize = 64 << 10;
/// The longest body that the log of requests keeps.
const MOST_LOGGED: usize = 1 << 20;
/// The longest body that is read: a file of the server's default limit of
/// 100 MiB and what a form puts around it. A longer one drops the connection.
const MOST_READ: usize = 101 << 20;
/// A part of a held body ([`Reply::body_held`]) longer than this comes with
/// its last [`SLOW_END`] bytes in pieces of [`SLOW_PIECE`], 150 ms apart,
/// until the gate opens: for 77 seconds, longer than a test waits.
const SLOW_FROM: usize = 64 << 10;
const SLOW_END: usize = 10 << 10;
const SLOW_PIECE: usize = 20;

/// A fixture of `crates/rocketchat/tests/fixtures/`.
pub fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("rocketchat")
        .join("tests")
        .join("fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

/// Holds back the replies it was given to ([`Reply::held`]) until opened.
#[derive(Clone, Debug)]
pub struct Gate(Arc<watch::Sender<Held>>);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Held {
    Back,
    Go,
    /// The connection breaks off in place of the answer.
    Cut,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    pub fn new() -> Self {
        Self(Arc::new(watch::Sender::new(Held::Back)))
    }

    /// Lets every held reply go, now and later.
    pub fn open(&self) {
        self.0.send_replace(Held::Go);
    }

    /// Breaks off the connection of every held reply.
    pub fn cut(&self) {
        self.0.send_replace(Held::Cut);
    }

    /// Waits until the gate opens (`true`) or is cut.
    async fn wait(&self) -> bool {
        let mut rx = self.0.subscribe();
        rx.wait_for(|held| *held != Held::Back)
            .await
            .is_ok_and(|held| *held == Held::Go)
    }
}

/// What runs after an answer ([`Reply::then`]).
#[derive(Clone)]
pub struct After(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for After {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("After")
    }
}

/// An HTTP answer.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Keep the connection open and never answer.
    pub hang: bool,
    /// Close the connection once the request is read, without an answer.
    pub cut: bool,
    /// Answer only once this gate opens.
    pub gate: Option<Gate>,
    /// Answer no sooner than this.
    pub not_before: Option<Instant>,
    /// Runs once the answer is written or the connection broke off.
    pub after: Option<After>,
    /// Send no `content-length`: the body ends when the connection closes.
    pub unsized_body: bool,
    /// Send the head and this many bytes of the body, then the rest once
    /// the gate opens.
    pub body_gate: Option<(usize, Gate)>,
    /// A body of any bytes, sent instead of `body`.
    pub bytes: Option<Vec<u8>>,
}

impl Reply {
    pub fn json(status: u16, body: Value) -> Self {
        Self::raw(status, "application/json", body.to_string())
    }

    pub fn fixture(status: u16, name: &str) -> Self {
        Self::raw(status, "application/json", fixture(name))
    }

    pub fn raw(status: u16, content_type: &str, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), content_type.into())],
            body: body.into(),
            hang: false,
            cut: false,
            gate: None,
            not_before: None,
            after: None,
            unsized_body: false,
            body_gate: None,
            bytes: None,
        }
    }

    /// A reply whose body is `bytes` (a file's ciphertext).
    pub fn bytes(status: u16, content_type: &str, bytes: Vec<u8>) -> Self {
        Self {
            bytes: Some(bytes),
            ..Self::raw(status, content_type, "")
        }
    }

    /// The same reply without `content-length`, delimited by closing the
    /// connection.
    pub fn without_length(mut self) -> Self {
        self.unsized_body = true;
        self
    }

    /// The same reply, sent once `gate` opens.
    pub fn held(mut self, gate: &Gate) -> Self {
        self.gate = Some(gate.clone());
        self
    }

    /// The same reply, sent at `at` or later; a held one once its gate is
    /// open too.
    pub fn no_sooner(mut self, at: Instant) -> Self {
        self.not_before = Some(at);
        self
    }

    /// The same reply; `f` runs once it is written, or once the connection
    /// broke off without it.
    pub fn then(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.after = Some(After(Arc::new(f)));
        self
    }

    /// The same reply with only its head and the first `sent` bytes of its
    /// body sent, the rest once `gate` opens. Of more than 64 KiB the last
    /// 10 KiB trickle until then: a client that counts only now and then what
    /// it has always gets another piece to count by, whatever held it up.
    pub fn body_held(mut self, sent: usize, gate: &Gate) -> Self {
        self.body_gate = Some((sent, gate.clone()));
        self
    }

    pub fn hang() -> Self {
        Self {
            hang: true,
            ..Self::raw(200, "text/plain", "")
        }
    }

    /// The request is read (and logged), then the connection closes with no
    /// answer: the request reached the server, its outcome is not known.
    pub fn cut() -> Self {
        Self {
            cut: true,
            ..Self::raw(200, "text/plain", "")
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// `429` with `x-ratelimit-reset` `retry_after_ms` from now.
    pub fn rate_limited(retry_after_ms: i64) -> Self {
        let reset = chrono_now_ms() + retry_after_ms;
        Self::json(
            429,
            json!({"success": false, "error": "error-too-many-requests"}),
        )
        .header("x-ratelimit-reset", &reset.to_string())
    }

    /// The answer of a path without a route.
    pub fn not_found() -> Self {
        Self::raw(404, "text/plain", "Not Found")
    }

    /// The answer of a `method.call` ([`method_path`]) whose DDP frame
    /// carries `result`, as Rocket.Chat 8.9 sends it.
    pub fn method_result(result: Value) -> Self {
        let frame = json!({"msg": "result", "id": "1", "result": result});
        Self::json(200, json!({"message": frame.to_string(), "success": true}))
    }

    /// The answer of a `method.call` whose method threw `error` (a
    /// `Meteor.Error` as EJSON, e.g. `{"error": "too-many-requests",
    /// "details": {"timeToReset": 1500}}`): a 400 with the frame, as
    /// Rocket.Chat 8.9 sends it.
    pub fn method_error(error: Value) -> Self {
        let frame = json!({"msg": "result", "id": "1", "error": error});
        Self::json(400, json!({"message": frame.to_string(), "success": false}))
    }
}

/// Answers to a write that failed, each with whether it may have been carried
/// out: refused, a rate limit, a two-factor challenge; a failure of the server, an
/// answer lost, one cut after its headers.
pub fn outcomes() -> [(Reply, bool); 6] {
    let refused =
        json!({"success": false, "error": "error-not-allowed", "errorType": "error-not-allowed"});
    let challenge = json!({
        "success": false, "error": "TOTP Required [totp-required]", "errorType": "totp-required",
        "details": {"method": "password", "codeGenerated": false, "availableMethods": []},
    });
    [
        (Reply::json(400, refused), false),
        (Reply::rate_limited(1000), false),
        (Reply::json(400, challenge), false),
        (Reply::json(503, json!({"success": false})), true),
        (Reply::cut(), true),
        (
            Reply::raw(200, "application/json", "{\"success\"")
                .without_length()
                .header("content-length", "100"),
            true,
        ),
    ]
}

/// The REST path of the Meteor method `name` over `method.call`
/// (`POST`).
pub fn method_path(name: &str) -> String {
    format!("/api/v1/method.call/{name}")
}

fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// A REST request as the mock received it.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// Without the query.
    pub path: String,
    /// The raw query, without `?`.
    pub query: String,
    /// Lowercased names.
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// The body as the bytes received (`body` is their lossy text).
    pub raw: Vec<u8>,
    /// When the mock had read it.
    pub at: Instant,
}

impl Request {
    pub fn is(&self, method: &str, path: &str) -> bool {
        self.method == method && self.path == path
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// A query parameter, percent-decoded.
    pub fn query_param(&self, name: &str) -> Option<String> {
        url::form_urlencoded::parse(self.query.as_bytes())
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    /// The DDP frame a `method.call` request carries in its `message`,
    /// parsed (`Null` for another request).
    pub fn method_frame(&self) -> Value {
        self.json()["message"]
            .as_str()
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or_default()
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;
type Interceptor = Arc<dyn Fn(&Request) -> Take + Send + Sync>;

/// What an interceptor ([`MockRc::intercept`]) does with a request.
pub enum Take {
    /// Its route answers.
    Route,
    /// This is the answer; the route does not see the request.
    Instead(Reply),
    /// Its route answers, and the answer is sent once the gate opens.
    Hold(Gate),
    /// Its route answers; the head and the first half of the body are sent,
    /// the end of a long half slowly ([`Reply::body_held`]), and the rest once
    /// the gate opens.
    HoldRest(Gate),
    /// Its route does its work, and the connection breaks off where the
    /// answer would be sent.
    Lose,
}

type MethodHandler = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

struct State {
    routes: HashMap<(String, String), Handler>,
    /// By method and the start of the path.
    prefixes: Vec<(String, String, Handler)>,
    intercept: Option<Interceptor>,
    logins: VecDeque<Reply>,
    settings: BTreeMap<String, Value>,
    methods: HashMap<String, MethodHandler>,
    /// DDP methods that are logged and never answered.
    unanswered: Vec<String>,
    /// Every `login` method is refused for the caller's address
    /// (`HTTP_FORWARDED_COUNT`); REST works.
    sign_ins_refused: bool,
    refuse: bool,
    /// [`MockRc::shut`]: a DDP socket that was still being made is dropped.
    shut: bool,
    /// WebSocket upgrades are answered as REST (a 404): a proxy that passes
    /// only REST.
    no_websocket: bool,
    stall: bool,
    /// [`TOKEN`] is accepted (REST and the DDP resume).
    token_ok: bool,
    /// The tokens of [`MockRc::new_token`] that are still valid.
    tokens: Vec<String>,
    /// 16 random hex digits: the part of its tokens no other server has.
    mark: String,
    /// How many tokens [`MockRc::new_token`] made.
    tokens_made: usize,
    /// The user [`TOKEN`] belongs to ([`UID`] unless [`MockRc::set_user`]).
    uid: String,
    requests: Vec<Request>,
    /// Requests answered [`Reply::hang`] whose connection the client closed.
    abandoned: usize,
    /// `(connection index, client frame)`; a `{"msg": "closed"}` entry when a
    /// socket ended.
    frames: Vec<(usize, Value)>,
    /// Senders to the live DDP sockets.
    conns: Vec<mpsc::UnboundedSender<Ctl>>,
    /// The next client frame matching it freezes its socket (once).
    freeze_after: Option<FramePred>,
    /// `sub` frames matching a predicate get their `ready` once its gate opens.
    held_ready: Vec<(FramePred, Gate)>,
    /// `sub` frames matching it are refused with the error.
    refused_subs: Option<(FramePred, Value)>,
    /// `connect` frames get their `connected` once this gate opens.
    held_connected: Option<Gate>,
    ddp_connections: usize,
    /// When each DDP socket was accepted and when it ended, by index.
    spans: Vec<(Instant, Option<Instant>)>,
    /// The most bytes seen waiting unread on a frozen or stalled DDP
    /// socket, by index (at most [`UNREAD_PEEK`]).
    unread: HashMap<usize, usize>,
}

impl State {
    /// The route of exactly this path, else that of its longest prefix.
    fn handler(&self, method: &str, path: &str) -> Option<Handler> {
        let exact = self.routes.get(&(method.to_owned(), path.to_owned()));
        let by_prefix = || {
            let all = self.prefixes.iter();
            all.filter(|(m, prefix, _)| m == method && path.starts_with(prefix.as_str()))
                .max_by_key(|(_, prefix, _)| prefix.len())
                .map(|(_, _, f)| f)
        };
        exact.or_else(by_prefix).cloned()
    }

    /// For a wait that failed: every DDP socket with the kinds of its last
    /// frames, and the last requests. Names only, no token.
    fn seen(&self) -> String {
        let ago = |t: &Instant| format!("{:.1} s ago", t.elapsed().as_secs_f32());
        let last = |all: Vec<String>| all[all.len().saturating_sub(8)..].join(", ");
        let sockets = self.spans.iter().enumerate().map(|(idx, (opened, ended))| {
            let frames = self.frames.iter().filter(|(i, _)| *i == idx);
            let kinds: Vec<_> = frames
                .map(|(_, v)| match v["msg"].as_str().unwrap_or_default() {
                    "method" => format!("method {}", v["method"]),
                    "sub" => format!("sub {}", v["params"][0]),
                    other => other.to_owned(),
                })
                .collect();
            let end = ended.as_ref().map_or("open".into(), ago);
            let n = kinds.len();
            format!(
                "socket {idx} from {}, end {end}, {n} frames: {}",
                ago(opened),
                last(kinds)
            )
        });
        let requests = self.requests.iter();
        let requests = requests.map(|r| format!("{} {} {}", r.method, r.path, ago(&r.at)));
        format!(
            "{} sockets [{}]; requests: {}",
            self.ddp_connections,
            sockets.collect::<Vec<_>>().join("; "),
            last(requests.collect())
        )
    }

    fn accepts(&self, token: &str) -> bool {
        (self.token_ok && token == TOKEN) || self.tokens.iter().any(|t| t == token)
    }
}

type FramePred = Box<dyn Fn(&Value) -> bool + Send>;

/// What the test tells a live DDP socket.
enum Ctl {
    Frame(Value),
    Kill,
    Freeze,
    /// Send a `ping` with this id, then stop reading (as `Freeze`).
    PingThenFreeze(String),
    Mute,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Whether the port is to listen ([`MockRc::close`], [`MockRc::reopen`]).
    listening: watch::Sender<bool>,
    /// Whether it does.
    listens: Mutex<bool>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn listens(&self, on: bool) {
        *self.listens.lock().unwrap() = on;
    }
}

/// The mock server. Lives until the test process ends.
#[derive(Clone)]
pub struct MockRc {
    port: u16,
    tls: bool,
    shared: Arc<Shared>,
}

impl MockRc {
    /// Plain HTTP and WebSocket on a free port of 127.0.0.1.
    pub fn start() -> Self {
        Self::spawn(None)
    }

    /// HTTPS (REST only, no DDP) with a self-signed certificate for
    /// `localhost`: every client that checks certificates rejects it. Use
    /// [`Self::url_localhost`].
    pub fn start_tls() -> Self {
        Self::spawn(Some(self_signed(&["localhost"])))
    }

    fn spawn(cert: Option<(Vec<u8>, Vec<u8>)>) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                routes: HashMap::new(),
                prefixes: Vec::new(),
                intercept: None,
                logins: VecDeque::new(),
                settings: default_settings(),
                methods: HashMap::new(),
                unanswered: Vec::new(),
                sign_ins_refused: false,
                refuse: false,
                shut: false,
                no_websocket: false,
                stall: false,
                token_ok: true,
                tokens: Vec::new(),
                mark: format!("{:016x}", RandomState::new().build_hasher().finish()),
                tokens_made: 0,
                uid: UID.to_owned(),
                requests: Vec::new(),
                abandoned: 0,
                frames: Vec::new(),
                conns: Vec::new(),
                freeze_after: None,
                held_ready: Vec::new(),
                refused_subs: None,
                held_connected: None,
                ddp_connections: 0,
                spans: Vec::new(),
                unread: HashMap::new(),
            }),
            changed: Condvar::new(),
            listening: watch::Sender::new(true),
            listens: Mutex::new(true),
        });
        let tls = cert.is_some();
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let server = shared.clone();
        std::thread::Builder::new()
            .name("mock-rc".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let mut listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let address = listener.local_addr().unwrap();
                    port_tx.send(address.port()).unwrap();
                    let mut listening = server.listening.subscribe();
                    let acceptor = cert.map(|(c, k)| tls_acceptor(c, k));
                    loop {
                        let stream = tokio::select! {
                            r = listener.accept() => match r {
                                Ok((stream, _)) => stream,
                                // Said, and on: a mock that ends without a
                                // word looks like an app that does not come
                                // back.
                                Err(e) => {
                                    eprintln!("mock: a connection was not accepted: {e}");
                                    tokio::time::sleep(Duration::from_millis(10)).await;
                                    continue;
                                }
                            },
                            _ = async { listening.wait_for(|on| !on).await.is_ok() } => {
                                // New connections are refused by the system;
                                // the live ones (the DDP sockets) go on.
                                // The port is not kept bound meanwhile:
                                // macOS drops a connection to a bound port
                                // that does not listen, and answers nothing.
                                drop(listener);
                                server.listens(false);
                                let _ = listening.wait_for(|on| *on).await;
                                listener = bind(address).await;
                                server.listens(true);
                                continue;
                            }
                        };
                        let server = server.clone();
                        let acceptor = acceptor.clone();
                        tokio::spawn(async move {
                            if server.lock().refuse {
                                return;
                            }
                            match acceptor {
                                Some(a) => {
                                    if let Ok(s) = a.accept(stream).await {
                                        serve_http(&server, s).await;
                                    }
                                }
                                None => serve_plain(server, stream).await,
                            }
                        });
                    }
                });
            })
            .unwrap();
        let mock = Self {
            port: port_rx.recv().unwrap(),
            tls,
            shared,
        };
        mock.install_default_routes();
        mock
    }

    fn install_default_routes(&self) {
        for (method, path, fixture_name) in [
            ("GET", "/api/info", "info.json"),
            ("GET", "/api/v1/settings.oauth", "settings_oauth.json"),
            ("GET", "/api/v1/subscriptions.get", "subscriptions_get.json"),
            ("GET", "/api/v1/rooms.get", "rooms_get.json"),
            (
                "GET",
                "/api/v1/permissions.listAll",
                "permissions_list_all.json",
            ),
            ("GET", "/api/v1/roles.list", "roles_list.json"),
            ("GET", "/api/v1/rooms.history", "rooms_history_unread.json"),
            (
                "GET",
                "/api/v1/chat.syncMessages",
                "chat_sync_messages.json",
            ),
            ("POST", "/api/v1/chat.sendMessage", "chat_send_message.json"),
        ] {
            self.route(method, path, Reply::fixture(200, fixture_name));
        }
        self.route(
            "POST",
            "/api/v1/logout",
            Reply::json(
                200,
                json!({"status": "success", "data": {"message": "You've been logged out!"}}),
            ),
        );
        self.route(
            "POST",
            "/api/v1/users.setPreferences",
            Reply::json(200, json!({"success": true})),
        );
        // The fixtures of `uid`.
        let of_user = |shared: &Arc<Shared>, name: &str| {
            let uid = shared.lock().uid.clone();
            Reply::raw(200, "application/json", fixture(name).replace(UID, &uid))
        };
        let shared = self.shared.clone();
        self.route_fn("GET", "/api/v1/me", move |_| of_user(&shared, "me.json"));
        let shared = self.shared.clone();
        self.route_fn("POST", "/api/v1/login", move |_| {
            let queued = shared.lock().logins.pop_front();
            queued.unwrap_or_else(|| of_user(&shared, "login_success.json"))
        });
        let shared = self.shared.clone();
        self.route_fn("GET", "/api/v1/settings.public", move |r| {
            let wanted: Vec<String> = r
                .query_param("_id")
                .map(|ids| ids.split(',').map(str::to_owned).collect())
                .unwrap_or_default();
            let st = shared.lock();
            let settings: Vec<Value> = st
                .settings
                .iter()
                .filter(|(id, _)| wanted.is_empty() || wanted.contains(id))
                .map(|(id, v)| json!({"_id": id, "value": v}))
                .collect();
            let n = settings.len();
            Reply::json(
                200,
                json!({"settings": settings, "count": n, "offset": 0, "total": n, "success": true}),
            )
        });
        // The same list in one request: what the route above answers now, also
        // once a test has replaced it.
        let shared = self.shared.clone();
        self.route_fn("POST", &method_path("public-settings:get"), move |r| {
            let pages = shared.lock().handler("GET", "/api/v1/settings.public");
            let Some(page) = pages.map(|f| f(r)) else {
                return Reply::not_found();
            };
            let settings = serde_json::from_str::<Value>(&page.body)
                .ok()
                .and_then(|v| v.get("settings").cloned());
            match settings {
                Some(list) if page.status == 200 => Reply {
                    gate: page.gate,
                    ..Reply::method_result(list)
                },
                _ => page,
            }
        });
    }

    /// `http://127.0.0.1:<port>` (`https://` for [`Self::start_tls`]).
    pub fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://127.0.0.1:{}", self.port)
    }

    /// The same server under the name `localhost` (the TLS certificate's name).
    pub fn url_localhost(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://localhost:{}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Answers `method path` with `reply`.
    pub fn route(&self, method: &str, path: &str, reply: Reply) {
        self.route_fn(method, path, move |_| reply.clone());
    }

    /// Answers `method path` with what `f` returns for the request.
    pub fn route_fn(
        &self,
        method: &str,
        path: &str,
        f: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) {
        self.shared
            .lock()
            .routes
            .insert((method.to_owned(), path.to_owned()), Arc::new(f));
    }

    /// Answers `method` on every path that starts with `prefix` and has no
    /// route of its own (a token at its end); of two prefixes the longer one.
    pub fn route_prefix(
        &self,
        method: &str,
        prefix: &str,
        f: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    ) {
        self.shared
            .lock()
            .prefixes
            .push((method.to_owned(), prefix.to_owned(), Arc::new(f)));
    }

    /// `f` decides about every later REST request before its route sees it.
    pub fn intercept(&self, f: impl Fn(&Request) -> Take + Send + Sync + 'static) {
        self.shared.lock().intercept = Some(Arc::new(f));
    }

    /// Queues the answer to the next `POST /api/v1/login` (2FA, a wrong code,
    /// rate limiting); after the queue, logins succeed.
    pub fn push_login(&self, reply: Reply) {
        self.shared.lock().logins.push_back(reply);
    }

    /// Sets a public setting (defaults: `Site_Name` "Mock Chat",
    /// `Accounts_ShowFormLogin` true, `LDAP_Enable` false,
    /// `UI_Use_Real_Name` false).
    pub fn set_setting(&self, id: &str, value: Value) {
        self.shared.lock().settings.insert(id.to_owned(), value);
    }

    /// A public setting's value, `None` when it is not set.
    pub fn setting(&self, id: &str) -> Option<Value> {
        self.shared.lock().settings.get(id).cloned()
    }

    /// The `result` of the DDP method `name` (`f` gets the method frame).
    pub fn method_result(&self, name: &str, f: impl Fn(&Value) -> Value + Send + Sync + 'static) {
        self.shared
            .lock()
            .methods
            .insert(name.to_owned(), Arc::new(f));
    }

    /// The DDP method `name` is logged and never answered.
    pub fn never_answer(&self, name: &str) {
        self.shared.lock().unanswered.push(name.to_owned());
    }

    /// Whether every sign-in over the live connection is refused, as by a
    /// server that cannot tell the caller's address.
    pub fn refuse_sign_ins(&self, refuse: bool) {
        self.shared.lock().sign_ins_refused = refuse;
    }

    /// Sends `frame` on every live DDP socket.
    pub fn push(&self, frame: Value) {
        for c in &self.shared.lock().conns {
            let _ = c.send(Ctl::Frame(frame.clone()));
        }
    }

    /// A stream event (`changed` on `collection` with `eventName` and `args`),
    /// e.g. `("stream-room-messages", "__my_messages__", json!([msg]))` or
    /// `("stream-notify-user", "<uid>/subscriptions-changed", json!(["updated", sub]))`.
    pub fn stream(&self, collection: &str, event: &str, args: Value) {
        self.push(
            json!({"msg": "changed", "collection": collection, "id": "id",
                         "fields": {"eventName": event, "args": args}}),
        );
    }

    /// Drops every live DDP socket (the client sees a network failure).
    pub fn kill(&self) {
        for c in self.shared.lock().conns.drain(..) {
            let _ = c.send(Ctl::Kill);
        }
    }

    /// The live DDP sockets stop reading; they stay open until
    /// [`Self::kill`]. What the client writes then waits in the socket
    /// buffers, so its close still finishes at once unless they are full
    /// (see [`Self::freeze_after`]).
    pub fn freeze(&self) {
        for c in &self.shared.lock().conns {
            let _ = c.send(Ctl::Freeze);
        }
    }

    /// Every live DDP socket sends a `ping` whose id is `id_len` bytes, then
    /// stops reading (as [`Self::freeze`]). The client echoes the id in its
    /// `pong`: with more bytes than the socket buffers take in, its writer
    /// blocks in that frame and its close waits behind it.
    pub fn ping_then_freeze(&self, id_len: usize) {
        let id = "p".repeat(id_len);
        for c in &self.shared.lock().conns {
            let _ = c.send(Ctl::PingThenFreeze(id.clone()));
        }
    }

    /// The DDP socket that sends the next client frame matching `pred`
    /// answers it, then stops reading (as [`Self::freeze`]); once. With
    /// enough data still to write behind that frame, the client's writer
    /// blocks on the full socket and its close waits behind it.
    pub fn freeze_after(&self, pred: impl Fn(&Value) -> bool + Send + 'static) {
        self.shared.lock().freeze_after = Some(Box::new(pred));
    }

    /// Every later `sub` frame matching `pred` is answered with `ready` only
    /// once `gate` opens (a subscription the server is slow to confirm, e.g.
    /// one renewed after a reconnect); the other frames are answered as
    /// usual meanwhile. A held frame is never checked against
    /// [`Self::freeze_after`].
    pub fn hold_ready(&self, pred: impl Fn(&Value) -> bool + Send + 'static, gate: &Gate) {
        self.shared
            .lock()
            .held_ready
            .push((Box::new(pred), gate.clone()));
    }

    /// Every later `sub` frame matching `pred` is refused as by the DDP rate
    /// limiter (until the next call of this).
    pub fn refuse_subs(&self, pred: impl Fn(&Value) -> bool + Send + 'static) {
        let reason = "Error, too many requests. Please slow down.";
        let error = json!({"isClientSafe": true, "error": "too-many-requests", "reason": reason,
                           "details": {"timeToReset": 1000},
                           "message": format!("{reason} [too-many-requests]"),
                           "errorType": "Meteor.Error"});
        self.shared.lock().refused_subs = Some((Box::new(pred), error));
    }

    /// Every later `sub` frame matching `pred` is refused as not allowed
    /// (until the next call of this or of [`Self::refuse_subs`]).
    pub fn forbid_subs(&self, pred: impl Fn(&Value) -> bool + Send + 'static) {
        let error = json!({"isClientSafe": true, "error": "not-allowed",
                           "message": "[not-allowed]", "errorType": "Meteor.Error"});
        self.shared.lock().refused_subs = Some((Box::new(pred), error));
    }

    /// Every later `connect` frame is answered with `connected` only once
    /// `gate` opens (a reconnect that waits for the server); the frame is
    /// logged at once.
    pub fn hold_connected(&self, gate: &Gate) {
        self.shared.lock().held_connected = Some(gate.clone());
    }

    /// The live DDP sockets go on reading but drop every frame and answer
    /// nothing (not even a close); each ends when the client drops it.
    pub fn mute(&self) {
        for c in &self.shared.lock().conns {
            let _ = c.send(Ctl::Mute);
        }
    }

    /// Closes the listening port until [`Self::reopen`]: a new connection
    /// (REST or DDP) cannot be made, the live DDP sockets stay. Returns once
    /// a connection to the port is refused (the listener goes in the mock's
    /// own task: a connection made before would be reset after it was made,
    /// which reads as a lost answer); panics when the port is still open after 10 s.
    pub fn close(&self) {
        self.listen(false);
    }

    /// [`Self::close`], and the live DDP sockets end. A REST request that is
    /// under way (a held one) goes on.
    pub fn shut(&self) {
        self.shared.lock().shut = true;
        self.listen(false);
        self.kill();
    }

    /// Opens the port that [`Self::close`] or [`Self::shut`] closed. Returns
    /// once a connection can be made.
    pub fn reopen(&self) {
        self.shared.lock().shut = false;
        self.listen(true);
    }

    /// The mock's own task says when it is done. No connection is tried for it:
    /// Windows takes 2 s to refuse one, and half a second more to make one that
    /// began before the port was open. By then the client has connected by
    /// itself, and a test's `reconnect` would end that connection.
    fn listen(&self, on: bool) {
        self.shared.listening.send_replace(on);
        let deadline = Instant::now() + WAIT;
        while *self.shared.listens.lock().unwrap() != on {
            let is = if on { "closed" } else { "open" };
            assert!(
                Instant::now() < deadline,
                "the mock's port is still {is} after {WAIT:?}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// While on, every new connection is dropped at once.
    pub fn refuse(&self, on: bool) {
        self.shared.lock().refuse = on;
    }

    /// While on, a WebSocket upgrade is answered like any unknown REST path
    /// (404): a proxy in front that passes only REST.
    pub fn refuse_websocket(&self, on: bool) {
        self.shared.lock().no_websocket = on;
    }

    /// While off, [`TOKEN`] is refused like a revoked token: REST answers 401
    /// and the DDP resume login a 403 (live sockets stay; [`Self::kill`]
    /// makes them resume). Turning it off also revokes every token of
    /// [`Self::new_token`]; turning it on brings back [`TOKEN`] only.
    pub fn accept_token(&self, on: bool) {
        let mut st = self.shared.lock();
        st.token_ok = on;
        if !on {
            st.tokens.clear();
        }
    }

    /// What this server's own credentials carry: random, so that one of another
    /// server, an earlier one on the same port too, is refused.
    pub fn mark(&self) -> String {
        self.shared.lock().mark.clone()
    }

    /// Another valid token of the user, unlike every earlier one and those of
    /// every other server, as a login of Rocket.Chat makes it.
    pub fn new_token(&self) -> String {
        let mut st = self.shared.lock();
        st.tokens_made += 1;
        let own = format!("{}{:04}", st.mark, st.tokens_made);
        let token = format!("{}{own}", &TOKEN[..TOKEN.len() - own.len()]);
        st.tokens.push(token.clone());
        token
    }

    /// Revokes this one token (a logout).
    pub fn drop_token(&self, token: &str) {
        let mut st = self.shared.lock();
        st.tokens.retain(|t| t != token);
        if token == TOKEN {
            st.token_ok = false;
        }
    }

    /// Whether a request with `token` is that of a session.
    pub fn accepts_token(&self, token: &str) -> bool {
        self.shared.lock().accepts(token)
    }

    /// The user the tokens belong to.
    pub fn user(&self) -> String {
        self.shared.lock().uid.clone()
    }

    /// The user the next logins sign in, and the only one [`TOKEN`] is
    /// accepted for (REST and the DDP resume): another user on the same
    /// server. `login_success.json` and `me.json` carry `uid` instead of
    /// [`UID`].
    pub fn set_user(&self, uid: &str) {
        self.shared.lock().uid = uid.to_owned();
    }

    /// While on, new DDP sockets are accepted and then never read (a peer
    /// whose window is full: closing them hangs).
    pub fn stall(&self, on: bool) {
        self.shared.lock().stall = on;
    }

    pub fn requests(&self) -> Vec<Request> {
        self.shared.lock().requests.clone()
    }

    /// Requests answered [`Reply::hang`] whose client gave up (closed the
    /// connection) so far.
    pub fn abandoned(&self) -> usize {
        self.shared.lock().abandoned
    }

    pub fn requests_to(&self, method: &str, path: &str) -> Vec<Request> {
        self.requests()
            .into_iter()
            .filter(|r| r.is(method, path))
            .collect()
    }

    /// `(connection index, frame)` of every client DDP frame so far.
    pub fn ddp_frames(&self) -> Vec<(usize, Value)> {
        self.shared.lock().frames.clone()
    }

    /// The most bytes the client had written to the frozen or stalled DDP
    /// socket `idx` that waited unread in it at once, at most
    /// [`UNREAD_PEEK`]: with that many, the client is writing a frame that
    /// the mock will never read.
    pub fn unread_ddp_bytes(&self, idx: usize) -> usize {
        self.shared.lock().unread.get(&idx).copied().unwrap_or(0)
    }

    /// DDP connections accepted so far.
    pub fn ddp_connections(&self) -> usize {
        self.shared.lock().ddp_connections
    }

    /// When each DDP socket was accepted and when the mock saw it end
    /// (`None`: still open, or frozen), by connection index.
    pub fn ddp_spans(&self) -> Vec<(Instant, Option<Instant>)> {
        self.shared.lock().spans.clone()
    }

    /// Two DDP sockets were open at once: one was accepted before an
    /// earlier one ended.
    pub fn ddp_overlap(&self) -> bool {
        let spans = self.ddp_spans();
        spans.iter().enumerate().any(|(i, (opened, _))| {
            spans[..i]
                .iter()
                .any(|(_, ended)| ended.is_none_or(|e| e > *opened))
        })
    }

    /// Waits (at most [`WAIT`]) until the DDP socket `idx` has ended.
    pub fn wait_ddp_end(&self, idx: usize) -> Instant {
        self.wait(|st| st.spans.get(idx).and_then(|(_, end)| *end))
            .expect("timed out waiting for a DDP socket to end")
    }

    /// Waits (at most [`WAIT`]) for a REST request matching `pred`.
    pub fn wait_request(&self, pred: impl Fn(&Request) -> bool) -> Request {
        self.wait(|st| st.requests.iter().find(|r| pred(r)).cloned())
            .expect("timed out waiting for a request")
    }

    /// Waits (at most [`WAIT`]) for a client DDP frame matching `pred`.
    pub fn wait_ddp(&self, pred: impl Fn(usize, &Value) -> bool) -> (usize, Value) {
        self.wait(|st| st.frames.iter().find(|(i, v)| pred(*i, v)).cloned())
            .unwrap_or_else(|| {
                let seen = self.shared.lock().seen();
                panic!("timed out waiting for a DDP frame; {seen}")
            })
    }

    fn wait<R>(&self, f: impl Fn(&State) -> Option<R>) -> Option<R> {
        let deadline = Instant::now() + WAIT;
        let mut st = self.shared.lock();
        loop {
            if let Some(r) = f(&st) {
                return Some(r);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            st = self
                .shared
                .changed
                .wait_timeout(st, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

fn default_settings() -> BTreeMap<String, Value> {
    [
        ("Site_Name", json!("Mock Chat")),
        ("Accounts_ShowFormLogin", json!(true)),
        ("LDAP_Enable", json!(false)),
        ("UI_Use_Real_Name", json!(false)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// A self-signed certificate for `names`: `(cert DER, PKCS#8 key DER)`.
pub fn self_signed(names: &[&str]) -> (Vec<u8>, Vec<u8>) {
    let ck = rcgen::generate_simple_self_signed(
        names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
    )
    .unwrap();
    (ck.cert.der().to_vec(), ck.signing_key.serialize_der())
}

fn tls_acceptor(cert: Vec<u8>, key: Vec<u8>) -> tokio_rustls::TlsAcceptor {
    use tokio_rustls::rustls::{self, pki_types};
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![pki_types::CertificateDer::from(cert)],
            pki_types::PrivateKeyDer::Pkcs8(pki_types::PrivatePkcs8KeyDer::from(key)),
        )
        .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

/// Listens on `address`, which an earlier listener has left.
async fn bind(address: SocketAddr) -> TcpListener {
    let deadline = Instant::now() + WAIT;
    loop {
        match TcpListener::bind(address).await {
            Ok(listener) => return listener,
            Err(e) => assert!(Instant::now() < deadline, "the mock's port is taken: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A plain connection: a WebSocket upgrade becomes DDP, anything else REST.
async fn serve_plain(server: Arc<Shared>, stream: TcpStream) {
    let mut head = [0u8; 2048];
    let n = stream.peek(&mut head).await.unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..n]).to_ascii_lowercase();
    let websocket = head.starts_with("get /websocket") || head.contains("upgrade: websocket");
    if websocket && !server.lock().no_websocket {
        serve_ddp(server, stream).await;
    } else {
        serve_http(&server, stream).await;
    }
}

/// One REST request (the answer closes the connection).
async fn serve_http<S: AsyncRead + AsyncWrite + Unpin>(server: &Arc<Shared>, mut s: S) {
    let Some(req) = read_request(&mut s).await else {
        return;
    };
    let (handler, credentials, intercept) = {
        let st = server.lock();
        let handler = st.handler(&req.method, &req.path);
        (handler, has_credentials(&req, &st), st.intercept.clone())
    };
    let route = || match handler {
        None => Reply::not_found(),
        Some(_) if needs_credentials(&req.path) && !credentials => {
            Reply::fixture(401, "error_not_logged_in.json")
        }
        Some(h) => h(&req),
    };
    let reply = match intercept.map_or(Take::Route, |f| f(&req)) {
        Take::Route => route(),
        Take::Instead(reply) => reply,
        Take::Hold(gate) => route().held(&gate),
        Take::HoldRest(gate) => {
            let reply = route();
            let len = reply.bytes.as_ref().map_or(reply.body.len(), Vec::len);
            reply.body_held(len / 2, &gate)
        }
        Take::Lose => Reply {
            cut: true,
            ..route()
        },
    };
    {
        let mut req = req;
        if req.raw.len() > MOST_LOGGED {
            (req.raw, req.body) = (Vec::new(), String::new());
        }
        let mut st = server.lock();
        st.requests.push(req);
    }
    server.changed.notify_all();
    // The connection is over when this returns.
    answer(server, s, &reply).await;
    if let Some(After(f)) = &reply.after {
        f();
    }
}

async fn answer<S: AsyncRead + AsyncWrite + Unpin>(server: &Shared, mut s: S, reply: &Reply) {
    if let Some(gate) = &reply.gate
        && !gate.wait().await
    {
        return;
    }
    if let Some(at) = reply.not_before {
        tokio::time::sleep_until(at.into()).await;
    }
    if reply.cut {
        return;
    }
    if reply.hang {
        // Held until the client gives up.
        let mut buf = [0u8; 64];
        while matches!(s.read(&mut buf).await, Ok(n) if n > 0) {}
        server.lock().abandoned += 1;
        server.changed.notify_all();
        return;
    }
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nconnection: close\r\n",
        reply.status,
        reason_phrase(reply.status),
    );
    let body = reply.bytes.as_deref().unwrap_or(reply.body.as_bytes());
    if !reply.unsized_body {
        out.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    for (k, v) in &reply.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    let rest = match &reply.body_gate {
        Some((sent, gate)) => {
            let sent = (*sent).min(body.len());
            let mut at = sent - if sent > SLOW_FROM { SLOW_END } else { 0 };
            out.extend_from_slice(&body[..at]);
            if s.write_all(&out).await.is_err() || s.flush().await.is_err() {
                return;
            }
            out.clear();
            let mut open = std::pin::pin!(gate.wait());
            let open = loop {
                if at == sent {
                    break open.await;
                }
                tokio::select! {
                    biased;
                    open = &mut open => break open,
                    () = tokio::time::sleep(Duration::from_millis(150)) => {}
                }
                let end = sent.min(at + SLOW_PIECE);
                if s.write_all(&body[at..end]).await.is_err() || s.flush().await.is_err() {
                    return;
                }
                at = end;
            };
            if !open {
                return;
            }
            &body[at..]
        }
        None => body,
    };
    out.extend_from_slice(rest);
    let _ = s.write_all(&out).await;
    let _ = s.shutdown().await;
}

/// Routes a signed-out client may call, as on the server.
fn needs_credentials(path: &str) -> bool {
    path.starts_with("/api/v1/")
        && !matches!(
            path,
            "/api/v1/login"
                | "/api/v1/settings.public"
                | "/api/v1/settings.oauth"
                | "/api/v1/users.2fa.sendEmailCode"
        )
}

fn has_credentials(req: &Request, st: &State) -> bool {
    req.header("x-user-id") == Some(st.uid.as_str())
        && req.header("x-auth-token").is_some_and(|t| st.accepts(t))
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

/// Headers plus a `Content-Length` body.
async fn read_request<S: AsyncRead + Unpin>(s: &mut S) -> Option<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    // Where the search for the end of the head goes on (long URLs).
    let mut scanned = 0;
    let (head_end, len) = loop {
        let n = s.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let found = buf[scanned..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + scanned);
        scanned = buf.len().saturating_sub(3);
        if let Some(end) = found {
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if len > MOST_READ {
                return None;
            }
            break (end, len);
        }
    };
    while buf.len() < head_end + 4 + len {
        let n = s.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let body_end = buf.len().min(head_end + 4 + len);
    let raw = buf[head_end + 4..body_end].to_vec();
    let body = String::from_utf8_lossy(&raw).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let target = first.next()?.to_owned();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (target, String::new()),
    };
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    Some(Request {
        method,
        path,
        query,
        headers,
        body,
        raw,
        at: Instant::now(),
    })
}

async fn serve_ddp(server: Arc<Shared>, stream: TcpStream) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let own = tx.clone();
    let (idx, stall) = {
        let mut st = server.lock();
        if st.shut {
            return;
        }
        st.ddp_connections += 1;
        st.conns.push(tx);
        st.spans.push((Instant::now(), None));
        (st.ddp_connections - 1, st.stall)
    };
    server.changed.notify_all();
    serve_ddp_socket(&server, &mut ws, rx, &own, idx, stall).await;
    // Its end is said before it is dropped: after a bare drop macOS now and
    // then told the client nothing, which then waited for its heartbeat.
    let _ = ws.get_mut().shutdown().await;
    drop(ws);
    if let Some(span) = server.lock().spans.get_mut(idx) {
        span.1 = Some(Instant::now());
    }
    server.changed.notify_all();
}

/// Until the socket ends or is killed.
async fn serve_ddp_socket(
    server: &Arc<Shared>,
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    mut rx: mpsc::UnboundedReceiver<Ctl>,
    own: &mpsc::UnboundedSender<Ctl>,
    idx: usize,
    stall: bool,
) {
    if stall {
        // Never read; ends when killed.
        return frozen(server, idx, ws.get_ref(), &mut rx).await;
    }
    let text = |v: Value| Ws::text(v.to_string());
    if ws.send(text(json!({"server_id": "0"}))).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            cmd = rx.recv() => match cmd {
                Some(Ctl::Frame(frame)) => {
                    if ws.send(text(frame)).await.is_err() {
                        break;
                    }
                }
                Some(Ctl::Freeze) => return frozen(server, idx, ws.get_ref(), &mut rx).await,
                Some(Ctl::PingThenFreeze(id)) => {
                    if ws.send(text(json!({"msg": "ping", "id": id}))).await.is_err() {
                        break;
                    }
                    return frozen(server, idx, ws.get_ref(), &mut rx).await;
                }
                Some(Ctl::Mute) => return muted(ws.get_mut(), &mut rx).await,
                // Killed: the socket ends without a close frame.
                Some(Ctl::Kill) | None => return,
            },
            frame = ws.next() => {
                let t = match frame {
                    Some(Ok(Ws::Text(t))) => t,
                    Some(Ok(Ws::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                };
                let v: Value = serde_json::from_str(&t).unwrap_or_default();
                if let Some((gate, answer)) = held_answer(server, idx, &v) {
                    server.changed.notify_all();
                    let own = own.clone();
                    tokio::spawn(async move {
                        gate.wait().await;
                        let _ = own.send(Ctl::Frame(answer));
                    });
                    continue;
                }
                let reply = reply_to(server, idx, &v);
                server.changed.notify_all();
                if let Some(r) = reply
                    && ws.send(text(r)).await.is_err()
                {
                    break;
                }
                let freeze = {
                    let mut st = server.lock();
                    let hit = st.freeze_after.as_ref().is_some_and(|p| p(&v));
                    if hit {
                        st.freeze_after = None;
                    }
                    hit
                };
                if freeze {
                    return frozen(server, idx, ws.get_ref(), &mut rx).await;
                }
            }
        }
    }
    server.lock().frames.push((idx, json!({"msg": "closed"})));
}

/// Reads nothing until killed; notes the bytes waiting unread in `sock`
/// ([`MockRc::unread_ddp_bytes`]).
async fn frozen(
    server: &Shared,
    idx: usize,
    sock: &TcpStream,
    rx: &mut mpsc::UnboundedReceiver<Ctl>,
) {
    let mut buf = vec![0u8; UNREAD_PEEK];
    let mut peeking = true;
    loop {
        tokio::select! {
            c = rx.recv() => {
                if matches!(c, Some(Ctl::Kill) | None) {
                    return;
                }
            }
            n = sock.peek(&mut buf), if peeking => match n {
                Ok(n) if n > 0 => {
                    {
                        let mut st = server.lock();
                        let unread = st.unread.entry(idx).or_default();
                        *unread = (*unread).max(n);
                    }
                    server.changed.notify_all();
                    // The bytes stay: peek again after a while.
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                // The client closed its side, or the socket failed.
                _ => peeking = false,
            },
        }
    }
}

/// Reads and drops raw bytes until the client ends the socket or it is
/// killed.
async fn muted(s: &mut TcpStream, rx: &mut mpsc::UnboundedReceiver<Ctl>) {
    let mut buf = [0u8; 4096];
    loop {
        tokio::select! {
            n = s.read(&mut buf) => {
                if !matches!(n, Ok(n) if n > 0) {
                    return;
                }
            }
            c = rx.recv() => {
                if matches!(c, Some(Ctl::Kill) | None) {
                    return;
                }
            }
        }
    }
}

/// The gate and the answer of a `sub` frame whose `ready` is held
/// ([`MockRc::hold_ready`]) or a `connect` frame whose `connected` is
/// ([`MockRc::hold_connected`]); the frame is logged then.
fn held_answer(server: &Shared, idx: usize, v: &Value) -> Option<(Gate, Value)> {
    let mut st = server.lock();
    let held = match v["msg"].as_str() {
        Some("sub") => st
            .held_ready
            .iter()
            .find(|(pred, _)| pred(v))
            .map(|(_, gate)| (gate.clone(), json!({"msg": "ready", "subs": [v["id"]]}))),
        Some("connect") => st.held_connected.clone().map(|gate| {
            (
                gate,
                json!({"msg": "connected", "session": format!("s{idx}")}),
            )
        }),
        _ => None,
    }?;
    st.frames.push((idx, v.clone()));
    Some(held)
}

fn reply_to(server: &Shared, idx: usize, v: &Value) -> Option<Value> {
    let mut st = server.lock();
    st.frames.push((idx, v.clone()));
    let id = v["id"].clone();
    match v["msg"].as_str().unwrap_or_default() {
        "connect" => Some(json!({"msg": "connected", "session": format!("s{idx}")})),
        "ping" => Some(json!({"msg": "pong", "id": id})),
        "method" if v["method"] == "login" && st.sign_ins_refused => Some(json!({
            "msg": "result", "id": id,
            "error": {"isClientSafe": true, "error": "error-invalid-login-attempt",
                      "reason": "Invalid login attempt",
                      "message": "Invalid login attempt [error-invalid-login-attempt]",
                      "errorType": "Meteor.Error"}
        })),
        "method" if v["method"] == "login" => {
            let token = v["params"][0]["resume"].as_str().unwrap_or_default();
            if st.accepts(token) {
                Some(json!({
                    "msg": "result", "id": id,
                    "result": {"id": st.uid, "token": token, "type": "resume"}
                }))
            } else {
                let reason = "You've been logged out by the server. Please log in again.";
                Some(json!({
                    "msg": "result", "id": id,
                    "error": {"isClientSafe": true, "error": 403, "reason": reason,
                              "message": format!("{reason} [403]"), "errorType": "Meteor.Error"}
                }))
            }
        }
        "method" => {
            let name = v["method"].as_str().unwrap_or_default();
            if st.unanswered.iter().any(|m| m == name) {
                return None;
            }
            let result = st.methods.get(name).map_or(Value::Null, |f| f(v));
            Some(json!({"msg": "result", "id": id, "result": result}))
        }
        "sub"
            if let Some((pred, error)) = &st.refused_subs
                && pred(v) =>
        {
            Some(json!({"msg": "nosub", "id": id, "error": error}))
        }
        "sub" => Some(json!({"msg": "ready", "subs": [id]})),
        _ => None,
    }
}
