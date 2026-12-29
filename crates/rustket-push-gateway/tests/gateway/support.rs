//! Fakes on loopback (Rocket.Chat's gateway, Google) and a gateway started against them.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rustket_push_gateway::clock::ManualClock;
use rustket_push_gateway::{Config, Gateway, Limits};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Notify, watch};

pub const SECRET: &str = "Secret-Path-0123456789_abcdefghijKLMN";
pub const PROJECT: &str = "test-project";
pub const START: u64 = 1_800_000_000;
pub const WAIT: Duration = Duration::from_secs(10);

pub fn push_path(service: &str) -> String {
    format!("/k/{SECRET}/push/{service}/send")
}

pub fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(p).expect("fixture")
}

pub const GCM_FIXTURES: [&str; 5] = [
    "test-push.gcm.json",
    "dm.gcm.json",
    "mention.gcm.json",
    "thread.gcm.json",
    "attachment.gcm.json",
];
pub const APN_FIXTURES: [&str; 6] = [
    "test-push.apn.json",
    "dm.apn.json",
    "mention.apn.json",
    "thread.apn.json",
    "attachment.apn.json",
    "long-text.apn.json",
];

/// The app's name in the relayed copies of the fixtures.
pub const FOREIGN_TOPIC: &str = "chat.rocket.reactnative";

/// A fixture as another app's push: an `apn` one with a foreign `topic`, every other byte
/// as captured. A `gcm` request names no app.
pub fn foreign(name: &str) -> Vec<u8> {
    let bytes = fixture(name);
    if !name.ends_with(".apn.json") {
        return bytes;
    }
    let text = String::from_utf8(bytes).expect("utf8");
    let ours = format!("\"topic\":\"{}\"", crate::fake_apple::TOPIC);
    assert_eq!(text.matches(&ours).count(), 1, "{name}");
    text.replace(&ours, &format!("\"topic\":\"{FOREIGN_TOPIC}\""))
        .into_bytes()
}

pub fn pem(kind: &str, der: &[u8]) -> String {
    let b64 = STANDARD.encode(der);
    let mut pem = format!("-----BEGIN {kind}-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).expect("ascii"));
        pem.push('\n');
    }
    pem.push_str(&format!("-----END {kind}-----\n"));
    pem
}

pub fn body(token: &str, options: Value) -> Vec<u8> {
    json!({"token": token, "options": options})
        .to_string()
        .into_bytes()
}

/// A test-only RSA key, generated per test run: (PKCS#8 PEM, public key DER).
pub fn test_key() -> &'static (String, Vec<u8>) {
    static KEY: OnceLock<(String, Vec<u8>)> = OnceLock::new();
    KEY.get_or_init(|| {
        let kp = KeyPair::generate(KeySize::Rsa2048).expect("generate test key");
        let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(&kp).expect("pkcs8");
        (
            pem("PRIVATE KEY", der.as_ref()),
            kp.public_key().as_ref().to_vec(),
        )
    })
}

static DIRS: AtomicU32 = AtomicU32::new(0);

/// A fresh directory under the system's temp dir.
pub fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "rustket-push-gateway-test-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

pub fn service_account_json(project: &str) -> String {
    json!({
        "type": "service_account",
        "project_id": project,
        "private_key_id": "test-key-id-1",
        "private_key": test_key().0,
        "client_email": "gateway@test-project.iam.gserviceaccount.com",
        "client_id": "1",
        "token_uri": "https://attacker.invalid/token",
        "universe_domain": "googleapis.com"
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// A small HTTP/1.1 fake that records raw requests.

#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Names lower-cased; values exactly as on the wire after `:` and leading spaces.
    pub headers: Vec<(String, Vec<u8>)>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("json body")
    }
}

pub enum Action {
    Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// Wait until the gate opens, then answer 200.
    Hang(watch::Receiver<bool>),
    Delay(Duration, Box<Action>),
    /// Close without an answer.
    Close,
    /// Answer bytes that are not HTTP.
    Garbage,
}

impl Action {
    pub fn status(status: u16) -> Self {
        Action::Reply {
            status,
            headers: vec![],
            body: vec![],
        }
    }

    pub fn json(status: u16, v: Value) -> Self {
        Action::Reply {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: v.to_string().into_bytes(),
        }
    }

    pub fn body(status: u16, body: Vec<u8>) -> Self {
        Action::Reply {
            status,
            headers: vec![],
            body,
        }
    }
}

type Handler = Arc<dyn Fn(&Recorded) -> Action + Send + Sync>;

pub struct Fake {
    pub addr: SocketAddr,
    records: Arc<Mutex<Vec<Recorded>>>,
    notify: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Fake {
    pub async fn start(handler: impl Fn(&Recorded) -> Action + Send + Sync + 'static) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind fake");
        let addr = listener.local_addr().expect("addr");
        let records = Arc::new(Mutex::new(Vec::new()));
        let notify = Arc::new(Notify::new());
        let handler: Handler = Arc::new(handler);
        let (r, n) = (records.clone(), notify.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let (r, n, h) = (r.clone(), n.clone(), handler.clone());
                tokio::spawn(async move { fake_conn(stream, r, n, h).await });
            }
        });
        Fake {
            addr,
            records,
            notify,
            task,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn records(&self) -> Vec<Recorded> {
        self.records.lock().expect("lock").clone()
    }

    pub fn count(&self) -> usize {
        self.records.lock().expect("lock").len()
    }

    pub fn count_path(&self, suffix: &str) -> usize {
        self.records
            .lock()
            .expect("lock")
            .iter()
            .filter(|r| r.path.ends_with(suffix))
            .count()
    }

    pub async fn wait_count(&self, n: usize) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let notified = self.notify.notified();
            if self.count() >= n {
                return;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                panic!("fake got {} requests, wanted {n}", self.count());
            }
        }
    }
}

async fn fake_conn(
    mut s: TcpStream,
    records: Arc<Mutex<Vec<Recorded>>>,
    notify: Arc<Notify>,
    handler: Handler,
) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut raw = buf[..head_end].split(|b| *b == b'\n').skip(1);
    for _ in lines.by_ref() {
        let Some(line) = raw.next() else { break };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(colon) = line.iter().position(|b| *b == b':') {
            let name = String::from_utf8_lossy(&line[..colon]).to_ascii_lowercase();
            let mut v = &line[colon + 1..];
            while let [b' ', rest @ ..] = v {
                v = rest;
            }
            headers.push((name, v.to_vec()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| std::str::from_utf8(v).ok()?.trim().parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    let rec = Recorded {
        method,
        path,
        headers,
        body,
    };
    let mut action = handler(&rec);
    records.lock().expect("lock").push(rec);
    notify.notify_waiters();
    loop {
        match action {
            Action::Delay(d, next) => {
                tokio::time::sleep(d).await;
                action = *next;
            }
            Action::Hang(mut gate) => {
                let _ = gate.wait_for(|open| *open).await;
                action = Action::status(200);
            }
            Action::Close => return,
            Action::Garbage => {
                let _ = s.write_all(b"this is not HTTP\r\n\r\n").await;
                let _ = s.shutdown().await;
                return;
            }
            Action::Reply {
                status,
                headers,
                body,
            } => {
                let mut out = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (n, v) in headers {
                    out.push_str(&format!("{n}: {v}\r\n"));
                }
                out.push_str("\r\n");
                let mut bytes = out.into_bytes();
                bytes.extend_from_slice(&body);
                let _ = s.write_all(&bytes).await;
                let _ = s.shutdown().await;
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Fake Google: token endpoint and messages:send.

#[derive(Clone)]
pub enum Fcm {
    Ok,
    Code(u16, &'static str),
    Raw(u16, Vec<u8>),
    Delay(Duration),
    Close,
    /// The first for the first request, the second from then on.
    Once(Box<Fcm>, Box<Fcm>),
}

impl Fcm {
    pub fn once(first: Fcm, then: Fcm) -> Fcm {
        Fcm::Once(Box::new(first), Box::new(then))
    }

    fn action(&self) -> Action {
        match self {
            Fcm::Ok => Action::json(200, json!({"name": "projects/test-project/messages/1"})),
            Fcm::Code(status, code) => Action::json(
                *status,
                json!({"error": {"code": status, "message": "echo of fake-gcm-token TOKENECHO", "status": "X",
                    "details": [{"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code}]}}),
            ),
            Fcm::Raw(status, body) => Action::body(*status, body.clone()),
            Fcm::Delay(d) => Action::Delay(*d, Box::new(Action::status(200))),
            Fcm::Close => Action::Close,
            Fcm::Once(first, _) => first.action(),
        }
    }
}

#[derive(Clone)]
pub enum TokenMode {
    Ok {
        expires_in: u64,
    },
    Fail(u16),
    Delay(Duration, u64),
    /// This status and body, as they are.
    Raw(u16, Vec<u8>),
}

pub struct GoogleState {
    pub token_mode: Mutex<TokenMode>,
    pub probe: Mutex<HashMap<String, Fcm>>,
    pub send: Mutex<HashMap<String, Fcm>>,
    pub issued: AtomicU32,
    pub token_calls: AtomicUsize,
    pub valid: Mutex<Vec<String>>,
    /// Decoded (header, claims) of each assertion; `None` when the signature failed.
    pub assertions: Mutex<Vec<Option<(Value, Value)>>>,
    pub forms_ok: Mutex<Vec<bool>>,
    pub probes: Mutex<Vec<Value>>,
    pub sends: Mutex<Vec<(String, Value)>>,
}

pub const ACCESS_PREFIX: &str = "ya29.ACCESSMARKER-";

pub struct Google {
    pub fake: Fake,
    pub state: Arc<GoogleState>,
}

impl Google {
    pub async fn start() -> Google {
        let state = Arc::new(GoogleState {
            token_mode: Mutex::new(TokenMode::Ok { expires_in: 3600 }),
            probe: Mutex::new(HashMap::new()),
            send: Mutex::new(HashMap::new()),
            issued: AtomicU32::new(0),
            token_calls: AtomicUsize::new(0),
            valid: Mutex::new(Vec::new()),
            assertions: Mutex::new(Vec::new()),
            forms_ok: Mutex::new(Vec::new()),
            probes: Mutex::new(Vec::new()),
            sends: Mutex::new(Vec::new()),
        });
        let st = state.clone();
        let fake = Fake::start(move |r| google_handle(&st, r)).await;
        Google { fake, state }
    }

    pub fn set_probe(&self, token: &str, a: Fcm) {
        self.state
            .probe
            .lock()
            .expect("lock")
            .insert(token.into(), a);
    }

    pub fn set_send(&self, token: &str, a: Fcm) {
        self.state
            .send
            .lock()
            .expect("lock")
            .insert(token.into(), a);
    }

    pub fn set_token_mode(&self, m: TokenMode) {
        *self.state.token_mode.lock().expect("lock") = m;
    }

    pub fn token_calls(&self) -> usize {
        self.state.token_calls.load(Ordering::SeqCst)
    }

    pub fn probes(&self) -> Vec<Value> {
        self.state.probes.lock().expect("lock").clone()
    }

    pub fn sends(&self) -> Vec<(String, Value)> {
        self.state.sends.lock().expect("lock").clone()
    }

    pub fn probes_for(&self, token: &str) -> usize {
        self.probes()
            .iter()
            .filter(|p| p["message"]["token"] == token)
            .count()
    }

    pub fn sends_for(&self, token: &str) -> usize {
        self.sends()
            .iter()
            .filter(|(_, p)| p["message"]["token"] == token)
            .count()
    }
}

fn verify_assertion(jwt: &str) -> Option<(Value, Value)> {
    let mut parts = jwt.split('.');
    let (h, c, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let sig = URL_SAFE_NO_PAD.decode(s).ok()?;
    let input = format!("{h}.{c}");
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &test_key().1)
        .verify(input.as_bytes(), &sig)
        .ok()?;
    let header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(h).ok()?).ok()?;
    let claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(c).ok()?).ok()?;
    Some((header, claims))
}

fn google_handle(st: &GoogleState, r: &Recorded) -> Action {
    if r.path == "/token" {
        st.token_calls.fetch_add(1, Ordering::SeqCst);
        let form = String::from_utf8_lossy(&r.body).to_string();
        let mut grant_ok = false;
        let mut assertion = None;
        for pair in form.split('&') {
            match pair.split_once('=') {
                Some(("grant_type", v)) => {
                    grant_ok = v == "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer"
                }
                Some(("assertion", v)) => assertion = Some(v.to_string()),
                _ => {}
            }
        }
        st.forms_ok.lock().expect("lock").push(
            grant_ok && r.header("content-type") == Some(&b"application/x-www-form-urlencoded"[..]),
        );
        let verified = assertion.as_deref().and_then(verify_assertion);
        let good = verified.is_some();
        st.assertions.lock().expect("lock").push(verified);
        if !good {
            return Action::json(400, json!({"error": "invalid_grant"}));
        }
        let mode = st.token_mode.lock().expect("lock").clone();
        let issue = |expires_in: u64| {
            let n = st.issued.fetch_add(1, Ordering::SeqCst) + 1;
            let t = format!("{ACCESS_PREFIX}{n}");
            st.valid.lock().expect("lock").push(t.clone());
            Action::json(
                200,
                json!({"access_token": t, "expires_in": expires_in, "token_type": "Bearer"}),
            )
        };
        return match mode {
            TokenMode::Ok { expires_in } => issue(expires_in),
            TokenMode::Fail(status) => Action::json(status, json!({"error": "x"})),
            TokenMode::Delay(d, expires_in) => Action::Delay(d, Box::new(issue(expires_in))),
            TokenMode::Raw(status, body) => Action::body(status, body),
        };
    }
    if r.path == format!("/v1/projects/{PROJECT}/messages:send") {
        let auth = String::from_utf8_lossy(r.header("authorization").unwrap_or(b"")).to_string();
        let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let token = body["message"]["token"].as_str().unwrap_or("").to_string();
        let probe = body.get("validate_only") == Some(&Value::Bool(true));
        if probe {
            st.probes.lock().expect("lock").push(body.clone());
        } else {
            st.sends
                .lock()
                .expect("lock")
                .push((auth.clone(), body.clone()));
        }
        let authorized = auth
            .strip_prefix("Bearer ")
            .is_some_and(|t| st.valid.lock().expect("lock").iter().any(|v| v == t));
        if !authorized {
            return Action::json(
                401,
                json!({"error": {"code": 401, "status": "UNAUTHENTICATED"}}),
            );
        }
        let table = if probe { &st.probe } else { &st.send };
        let mut table = table.lock().expect("lock");
        let a = table.get(&token).cloned().unwrap_or(Fcm::Ok);
        if let Fcm::Once(_, then) = &a {
            table.insert(token, (**then).clone());
        }
        return a.action();
    }
    Action::status(404)
}

// ---------------------------------------------------------------------------
// The gateway under test.

pub struct Gw {
    pub addr: SocketAddr,
    pub gateway: Arc<Gateway>,
    pub clock: Arc<ManualClock>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    dir: PathBuf,
}

impl Drop for Gw {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Gw {
    pub async fn stop(mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.task.take() {
            let _ = tokio::time::timeout(WAIT, t).await;
        }
    }

    pub async fn post(&self, service: &str, auth: Option<&str>, body: &[u8]) -> (u16, Vec<u8>) {
        post_raw(
            self.addr,
            &push_path(service),
            auth.map(str::as_bytes),
            body,
        )
        .await
    }

    pub fn cache_set(&self, token: &str, known: rustket_push_gateway::cache::Known) {
        use sha2::Digest;
        let h: [u8; 32] = sha2::Sha256::digest(token.as_bytes()).into();
        self.gateway.cache().set(h, known);
    }

    pub fn cache_get(&self, token: &str) -> Option<rustket_push_gateway::cache::Known> {
        use sha2::Digest;
        let h: [u8; 32] = sha2::Sha256::digest(token.as_bytes()).into();
        self.gateway.cache().get(&h)
    }
}

#[derive(Default)]
pub struct Setup {
    pub upstream: String,
    pub google: Option<String>,
    /// Where messages go when not to `google`.
    pub api_base: Option<String>,
    pub content: Option<&'static str>,
    pub workspaces: Option<Vec<String>>,
    pub allow_from: Option<Vec<String>>,
    pub limits: Option<Limits>,
    pub apns: Option<Apns>,
    /// Seconds the gateway's wall clock starts ahead of [`START`].
    pub wall_ahead: u64,
}

/// The `[apns]` table: the addresses of the environments with a key.
#[derive(Clone, Default)]
pub struct Apns {
    pub production: Option<String>,
    pub sandbox: Option<String>,
    pub topic: Option<&'static str>,
    pub content: Option<&'static str>,
}

impl Apns {
    /// The table's text; the key files go into `dir`.
    pub fn text(&self, dir: &std::path::Path) -> String {
        use crate::fake_apple::{KEY_ID, SANDBOX_KEY_ID, TEAM_ID, apple_key};
        let mut text = format!("[apns]\nteam_id = \"{TEAM_ID}\"\n");
        if let Some(t) = self.topic {
            text.push_str(&format!("topic = \"{t}\"\n"));
        }
        if let Some(c) = self.content {
            text.push_str(&format!("content = \"{c}\"\n"));
        }
        for (name, url, id, key) in [
            ("production", &self.production, KEY_ID, 0),
            ("sandbox", &self.sandbox, SANDBOX_KEY_ID, 1),
        ] {
            let Some(url) = url else { continue };
            let file = dir.join(format!("{name}.p8"));
            std::fs::write(&file, &apple_key(key).0).expect("write key");
            text.push_str(&format!(
                "[apns.{name}]\nkey_file = {}\nkey_id = \"{id}\"\napi_base = \"{url}\"\n",
                json!(file.to_str().expect("utf8 path"))
            ));
        }
        text
    }
}

/// The binary's limits with a short wait before a second try at Google.
pub fn quick_limits() -> Limits {
    Limits {
        retry_wait: (Duration::from_millis(1), Duration::from_millis(5)),
        ..Limits::default()
    }
}

pub async fn start_gateway(setup: Setup) -> Gw {
    let dir = temp_dir();
    let mut text = format!(
        "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstream = \"{}\"\n",
        setup.upstream
    );
    if let Some(ws) = &setup.workspaces {
        text.push_str(&format!("workspaces = {}\n", json!(ws)));
    }
    if let Some(a) = &setup.allow_from {
        text.push_str(&format!("allow_from = {}\n", json!(a)));
    }
    if let Some(g) = &setup.google {
        let sa = dir.join("sa.json");
        std::fs::write(&sa, service_account_json(PROJECT)).expect("write sa");
        let api = setup.api_base.as_ref().unwrap_or(g);
        text.push_str(&format!(
            "[fcm]\nservice_account = {}\ntoken_url = \"{g}/token\"\napi_base = \"{api}\"\n",
            json!(sa.to_str().expect("utf8 path"))
        ));
        if let Some(c) = setup.content {
            text.push_str(&format!("content = \"{c}\"\n"));
        }
    }
    if let Some(a) = &setup.apns {
        text.push_str(&a.text(&dir));
    }
    let config = Config::from_toml(&text).expect("test config");
    let clock = Arc::new(ManualClock::new(START + setup.wall_ahead));
    let gateway = Arc::new(
        Gateway::new(
            config,
            setup.limits.unwrap_or_else(quick_limits),
            clock.clone(),
        )
        .expect("gateway"),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let gw = gateway.clone();
    let task = tokio::spawn(async move {
        rustket_push_gateway::http::serve(listener, gw, async {
            let _ = rx.await;
        })
        .await;
    });
    Gw {
        addr,
        gateway,
        clock,
        stop: Some(tx),
        task: Some(task),
        dir,
    }
}

/// A request as Rocket.Chat sends it (node-fetch's headers), over a fresh connection.
pub async fn post_raw(
    addr: SocketAddr,
    path: &str,
    auth: Option<&[u8]>,
    body: &[u8],
) -> (u16, Vec<u8>) {
    let mut req = format!("POST {path} HTTP/1.1\r\n").into_bytes();
    if let Some(a) = auth {
        req.extend_from_slice(b"Authorization: ");
        req.extend_from_slice(a);
        req.extend_from_slice(b"\r\n");
    }
    req.extend_from_slice(
        format!(
            "Content-Type: application/json\r\nAccept: application/x-inbound-marker\r\n\
             Content-Length: {}\r\nUser-Agent: node-fetch/1.0 (+https://github.com/bitinn/node-fetch)\r\n\
             Accept-Encoding: gzip,deflate\r\nX-Inbound-Marker: 1\r\nHost: {addr}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    );
    req.extend_from_slice(body);
    raw(addr, &req).await
}

/// Writes `bytes`, then reads the answer until the server closes.
pub async fn raw(addr: SocketAddr, bytes: &[u8]) -> (u16, Vec<u8>) {
    let mut s = connect(addr).await;
    let _ = s.write_all(bytes).await;
    read_answer(&mut s).await
}

/// Thousands of connections in one test can use up what the system has for
/// them (Windows: `WSAENOBUFS`), for as long as the closed ones linger.
async fn connect(addr: SocketAddr) -> TcpStream {
    const WSAENOBUFS: i32 = 10055;
    let until = std::time::Instant::now() + Duration::from_secs(120);
    loop {
        match TcpStream::connect(addr).await {
            Ok(s) => return s,
            Err(e)
                if std::time::Instant::now() < until
                    && (e.raw_os_error() == Some(WSAENOBUFS)
                        || e.kind() == std::io::ErrorKind::AddrNotAvailable) =>
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => panic!("connect: {e}"),
        }
    }
}

pub async fn read_answer(s: &mut TcpStream) -> (u16, Vec<u8>) {
    let mut out = Vec::new();
    // longer than the gateway's deadline: its answer comes, however late
    let _ = tokio::time::timeout(2 * WAIT, s.read_to_end(&mut out)).await;
    parse_answer(&out)
}

pub fn parse_answer(out: &[u8]) -> (u16, Vec<u8>) {
    let Some(end) = out.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (0, Vec::new());
    };
    let head = String::from_utf8_lossy(&out[..end]);
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, out[end + 4..].to_vec())
}

pub async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "waited for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// An address nothing listens on. Nobody else gets its port while the socket is held.
pub fn closed_addr() -> (SocketAddr, TcpSocket) {
    let s = TcpSocket::new_v4().expect("socket");
    s.bind(([127, 0, 0, 1], 0).into()).expect("bind");
    (s.local_addr().expect("addr"), s)
}
