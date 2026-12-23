//! A fake of one of Apple's hosts: HTTP/2 in the clear on loopback. It checks each JWT with
//! the public half of the test key and, as Apple, allows a new connection one stream until
//! it has seen a valid one.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _,
    UnparsedPublicKey,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use h2::Reason;
use h2::server::SendResponse;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};

use crate::support::pem;

pub const TEAM_ID: &str = "TEAMMARK01";
pub const KEY_ID: &str = "KEYIDMARK1";
pub const SANDBOX_KEY_ID: &str = "KEYIDMARK2";
pub const TOPIC: &str = "io.github.sokolcloud.rustket";

/// A P-256 key of this test run: (the `.p8` text, the public key).
pub fn apple_key(which: usize) -> &'static (String, Vec<u8>) {
    static KEYS: [OnceLock<(String, Vec<u8>)>; 2] = [OnceLock::new(), OnceLock::new()];
    KEYS[which].get_or_init(|| {
        let der =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("generate");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.as_ref())
            .expect("parse");
        (
            pem("PRIVATE KEY", der.as_ref()),
            pair.public_key().as_ref().to_vec(),
        )
    })
}

#[derive(Clone)]
pub enum Say {
    /// A status with Apple's `reason`.
    No(u16, &'static str),
    /// A status and this body.
    Raw(u16, Vec<u8>),
    /// 200, when the gate opens.
    Hold(watch::Receiver<bool>),
    /// The gate of [`Say::Hold`], then this answer.
    HoldThen(watch::Receiver<bool>, Box<Say>),
    /// This status, and a body that never ends.
    Endless(u16),
    /// No answer at all.
    Silence,
    /// The stream is reset.
    Reset,
    /// The stream is refused, which HTTP/2 allows to repeat.
    Refuse,
    /// The TCP connection is dropped.
    Drop,
}

/// One request that was let in (a stream refused at the gate is not).
#[derive(Clone)]
pub struct Seen {
    pub connection: usize,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Header and claims; `None` when the signature is not the key's.
    pub jwt: Option<(Value, Value)>,
}

impl Seen {
    pub fn token(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or("")
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json")
    }

    pub fn iat(&self) -> u64 {
        self.jwt.as_ref().expect("signed").1["iat"]
            .as_u64()
            .expect("iat")
    }
}

#[derive(Clone, Copy)]
enum Order {
    GoAway,
    Close,
}

struct State {
    key: usize,
    seen: Mutex<Vec<Seen>>,
    /// Paths of the streams refused at the gate.
    refused: Mutex<Vec<String>>,
    /// Device tokens answered 200, in order.
    taken: Mutex<Vec<String>>,
    say: Mutex<HashMap<String, VecDeque<Say>>>,
    /// For every token without a word of its own; stays.
    always: Mutex<Option<Say>>,
    /// The right time; a JWT more than an hour off is refused.
    time: AtomicU64,
    slow_settings: Mutex<Duration>,
    /// Connections up to this number do not know the app.
    unknown_topic: AtomicUsize,
    connections: AtomicUsize,
    orders: broadcast::Sender<Order>,
}

pub struct FakeApple {
    pub addr: SocketAddr,
    state: Arc<State>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeApple {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeApple {
    pub async fn start() -> Self {
        Self::with_key(0).await
    }

    pub async fn with_key(key: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state = Arc::new(State {
            key,
            seen: Mutex::default(),
            refused: Mutex::default(),
            taken: Mutex::default(),
            say: Mutex::default(),
            always: Mutex::default(),
            time: AtomicU64::new(0),
            slow_settings: Mutex::default(),
            unknown_topic: AtomicUsize::new(0),
            connections: AtomicUsize::new(0),
            orders: broadcast::channel(64).0,
        });
        let st = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else {
                    continue;
                };
                let number = st.connections.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::spawn(connection(s, number, st.clone()));
            }
        });
        Self { addr, state, task }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The next answers for one device token; after them 200.
    pub fn say(&self, token: &str, answers: impl IntoIterator<Item = Say>) {
        self.state
            .say
            .lock()
            .expect("lock")
            .insert(token.into(), answers.into_iter().collect());
    }

    pub fn always(&self, answer: Option<Say>) {
        *self.state.always.lock().expect("lock") = answer;
    }

    pub fn set_time(&self, now: u64) {
        self.state.time.store(now, Ordering::SeqCst);
    }

    pub fn slow_settings(&self, by: Duration) {
        *self.state.slow_settings.lock().expect("lock") = by;
    }

    /// Apple's rule: which apps a connection takes is settled at its first push. The app
    /// is known only to connections after the first `n`.
    pub fn topic_unknown_to(&self, n: usize) {
        self.state.unknown_topic.store(n, Ordering::SeqCst);
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.seen.lock().expect("lock").clone()
    }

    pub fn count(&self) -> usize {
        self.state.seen.lock().expect("lock").len()
    }

    pub fn seen_for(&self, token: &str) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|s| s.token() == token)
            .collect()
    }

    pub fn refused(&self) -> Vec<String> {
        self.state.refused.lock().expect("lock").clone()
    }

    pub fn taken(&self) -> Vec<String> {
        self.state.taken.lock().expect("lock").clone()
    }

    pub fn connections(&self) -> usize {
        self.state.connections.load(Ordering::SeqCst)
    }

    /// Says goodbye on every connection.
    pub fn go_away(&self) {
        let _ = self.state.orders.send(Order::GoAway);
    }

    /// Closes every connection without a word.
    pub fn close_all(&self) {
        let _ = self.state.orders.send(Order::Close);
    }
}

async fn connection(s: TcpStream, number: usize, st: Arc<State>) {
    let mut orders = st.orders.subscribe();
    let slow = *st.slow_settings.lock().expect("lock");
    if !slow.is_zero() {
        tokio::time::sleep(slow).await;
    }
    let Ok(mut conn) = h2::server::handshake(s).await else {
        return;
    };
    let gate = Arc::new(Gate::default());
    let (drop_it, mut dropped) = tokio::sync::mpsc::unbounded_channel::<()>();
    loop {
        tokio::select! {
            next = conn.accept() => {
                let Some(Ok((request, mut respond))) = next else { return };
                if !gate.enter() {
                    st.refused.lock().expect("lock").push(request.uri().path().to_string());
                    respond.send_reset(Reason::REFUSED_STREAM);
                    continue;
                }
                let work = stream(request, respond, number, st.clone(), gate.clone(), drop_it.clone());
                tokio::spawn(work);
            }
            order = orders.recv() => match order {
                Ok(Order::GoAway) => conn.graceful_shutdown(),
                _ => return,
            },
            _ = dropped.recv() => return,
        }
    }
}

/// One stream at a time until a valid JWT was seen.
#[derive(Default)]
struct Gate(Mutex<(bool, bool)>);

impl Gate {
    fn enter(&self) -> bool {
        let mut g = self.0.lock().expect("lock");
        let (valid, busy) = *g;
        g.1 = true;
        valid || !busy
    }

    fn leave(&self, valid: bool) {
        let mut g = self.0.lock().expect("lock");
        g.0 |= valid;
        g.1 = false;
    }

    fn is_valid(&self) -> bool {
        self.0.lock().expect("lock").0
    }
}

async fn stream(
    request: http::Request<h2::RecvStream>,
    mut respond: SendResponse<Bytes>,
    connection: usize,
    st: Arc<State>,
    gate: Arc<Gate>,
    drop_it: tokio::sync::mpsc::UnboundedSender<()>,
) {
    let (head, mut incoming) = request.into_parts();
    let mut body = Vec::new();
    while let Some(Ok(chunk)) = incoming.data().await {
        let _ = incoming.flow_control().release_capacity(chunk.len());
        body.extend_from_slice(&chunk);
    }
    let headers: Vec<(String, String)> = head
        .headers
        .iter()
        .map(|(n, v)| {
            (
                n.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let jwt = headers
        .iter()
        .find(|(n, _)| n == "authorization")
        .and_then(|(_, v)| verify(v, &apple_key(st.key).1));
    let seen = Seen {
        connection,
        method: head.method.to_string(),
        path: head.uri.path().to_string(),
        headers,
        body,
        jwt,
    };
    let token = seen.token().to_string();
    let good = seen.jwt.is_some();
    let iat = seen.jwt.as_ref().and_then(|j| j.1["iat"].as_u64());
    st.seen.lock().expect("lock").push(seen);
    if !gate.is_valid() {
        // Long enough that the requests behind it would come before its answer.
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let mut say = st
        .say
        .lock()
        .expect("lock")
        .get_mut(&token)
        .and_then(VecDeque::pop_front)
        .or_else(|| st.always.lock().expect("lock").clone());
    let now = st.time.load(Ordering::SeqCst);
    if !good {
        say = Some(Say::No(403, "InvalidProviderToken"));
    } else if now != 0 && iat.is_none_or(|i| i.abs_diff(now) > 3600) {
        say = Some(Say::No(403, "ExpiredProviderToken"));
    }
    if connection <= st.unknown_topic.load(Ordering::SeqCst) {
        say = Some(Say::No(400, "TopicDisallowed"));
    }
    while let Some(Say::HoldThen(mut open, then)) = say {
        let _ = open.wait_for(|o| *o).await;
        say = Some(*then);
    }
    let (status, body) = match say {
        None => (200, Vec::new()),
        Some(Say::Hold(mut open)) => {
            let _ = open.wait_for(|o| *o).await;
            (200, Vec::new())
        }
        Some(Say::HoldThen(..)) => return,
        Some(Say::No(status, reason)) => {
            (status, json!({"reason": reason}).to_string().into_bytes())
        }
        Some(Say::Raw(status, body)) => (status, body),
        Some(Say::Endless(status)) => {
            gate.leave(status != 403);
            let answer = http::Response::builder()
                .status(status)
                .body(())
                .expect("answer");
            let mut send = respond.send_response(answer, false).expect("head");
            let _ = send.send_data(Bytes::from_static(b"{\"reason\":"), false);
            std::future::pending::<()>().await;
            return;
        }
        Some(Say::Silence) => {
            std::future::pending::<()>().await;
            return;
        }
        Some(Say::Reset) => {
            gate.leave(false);
            respond.send_reset(Reason::INTERNAL_ERROR);
            return;
        }
        Some(Say::Refuse) => {
            gate.leave(false);
            respond.send_reset(Reason::REFUSED_STREAM);
            return;
        }
        Some(Say::Drop) => {
            let _ = drop_it.send(());
            return;
        }
    };
    gate.leave(status != 403);
    let answer = http::Response::builder()
        .status(status)
        .body(())
        .expect("answer");
    // Counted before the client can have read the answer, and only if there is one.
    let mut taken = st.taken.lock().expect("lock");
    if let Ok(mut send) = respond.send_response(answer, body.is_empty()) {
        if status == 200 {
            taken.push(token);
        }
        if !body.is_empty() {
            let _ = send.send_data(Bytes::from(body), true);
        }
    }
}

fn verify(authorization: &str, public: &[u8]) -> Option<(Value, Value)> {
    let jwt = authorization.strip_prefix("bearer ")?;
    let (input, sig) = jwt.rsplit_once('.')?;
    let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public)
        .verify(input.as_bytes(), &sig)
        .ok()?;
    let (h, c) = input.split_once('.')?;
    let part = |p: &str| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).ok()?).ok();
    Some((part(h)?, part(c)?))
}
