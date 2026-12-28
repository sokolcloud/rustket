//! Session behaviour against an in-process mock Rocket.Chat (REST `me` and
//! `settings.public` plus DDP on the same port). Runs without a live server.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "../../meteor-ddp/tests/common/proxy.rs"]
mod proxy;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use proxy::{Manner, TestProxy};
use rocketchat::models::Message as RcMessage;
use rocketchat::proxy::{ProxyFailure, Rules, SignIn};
use rocketchat::session::{
    BackoffConfig, ConnectionState, OmnichannelEvent, ResyncReason, Session, SessionEvent,
    SessionEvents, SessionOptions, global_subscriptions, room_subscriptions, stream_params,
};
use rocketchat::{ConnectFailure, ConnectFailureKind, Credentials, Error, ServerUrl, TlsConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

/// Ends a test that waits for what does not come; no correct run reaches it.
const WAIT: Duration = Duration::from_secs(120);
const UID: &str = "uid1";
const RID: &str = "room1";

/// Answer to a `sub`.
#[derive(Clone)]
enum SubReply {
    Ready,
    Nosub(Value),
    /// Never answer (the test may answer later with [`Mock::ready`]).
    Hold,
}

type SubPolicy = Box<dyn Fn(usize, &str, &str) -> SubReply + Send>;
/// `Value::Null`: no answer (the test may give one with [`Mock::answer_login`]).
type LoginPolicy = Box<dyn Fn(usize) -> Value + Send>;
/// Answer (`result`/`error` fields) to a method call other than `login`;
/// `None`: an empty result.
type MethodPolicy = Box<dyn Fn(&Value) -> Option<Value> + Send>;

struct State {
    sub: SubPolicy,
    login: LoginPolicy,
    method: MethodPolicy,
    real_name: bool,
    /// Read receipts and encryption, as `settings.public` answers them.
    receipts: bool,
    encryption: bool,
    username: String,
    name: String,
    /// `GET /api/v1/me` requests served.
    me_calls: usize,
    /// `GET /api/v1/me` is answered 401 with this body.
    me_refused: Option<&'static str>,
    /// The next `GET /api/v1/me` requests are answered with these statuses.
    me_fails: Vec<&'static str>,
    /// `GET /api/v1/me` is answered only while this is `false`.
    me_held: watch::Sender<bool>,
    /// Held `GET /api/v1/me` requests whose client went away.
    me_abandoned: usize,
    /// The `status` and the `statusDefault` of the user.
    status: (Option<&'static str>, Option<&'static str>),
    /// REST paths, `login` and `sub`, in the order they arrived.
    order: Vec<String>,
    /// REST connections stay open for the next request.
    keep_rest: bool,
    /// REST connections accepted, and the one of the last request.
    rest_conns: (usize, usize),
    /// Drop every new socket (server unreachable).
    refuse: bool,
    /// `(connection index, client frame)`.
    log: Vec<(usize, Value)>,
    conns: Vec<mpsc::UnboundedSender<Option<Out>>>,
    /// The `result` of a `bb4probe` method call, written as raw bytes.
    raw_result: Option<Arc<Vec<u8>>>,
}

/// A frame the mock sends.
enum Out {
    Json(Value),
    /// A text frame of `prefix`, `body` and `suffix`, written to the socket
    /// as they are (no copy of `body` on the server's side).
    Raw(String, Arc<Vec<u8>>, String),
}

#[derive(Clone)]
struct Mock {
    port: u16,
    state: Arc<Mutex<State>>,
    notify: Arc<Notify>,
}

fn login_ok(_: usize) -> Value {
    json!({"result": {"id": UID, "token": "t", "type": "resume"}})
}

impl Mock {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mock = Mock {
            port,
            state: Arc::new(Mutex::new(State {
                sub: Box::new(|_, _, _| SubReply::Ready),
                login: Box::new(login_ok),
                method: Box::new(|_| None),
                real_name: false,
                receipts: true,
                encryption: true,
                username: "alice".into(),
                name: "Alice A".into(),
                me_calls: 0,
                me_refused: None,
                me_fails: Vec::new(),
                me_held: watch::channel(false).0,
                me_abandoned: 0,
                status: (None, None),
                order: Vec::new(),
                keep_rest: false,
                rest_conns: (0, 0),
                refuse: false,
                log: Vec::new(),
                conns: Vec::new(),
                raw_result: None,
            })),
            notify: Arc::new(Notify::new()),
        };
        let m = mock.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(m.clone().handle(stream));
            }
        });
        mock
    }

    fn server(&self) -> ServerUrl {
        ServerUrl::parse(&format!("http://127.0.0.1:{}", self.port)).unwrap()
    }

    fn set_sub(&self, f: impl Fn(usize, &str, &str) -> SubReply + Send + 'static) {
        self.state.lock().unwrap().sub = Box::new(f);
    }

    fn set_login(&self, f: impl Fn(usize) -> Value + Send + 'static) {
        self.state.lock().unwrap().login = Box::new(f);
    }

    async fn handle(self, mut stream: TcpStream) {
        let mut head = [0u8; 64];
        let n = stream.peek(&mut head).await.unwrap_or(0);
        let head = String::from_utf8_lossy(&head[..n]).to_string();
        let mut rest_conn = None;
        if head.starts_with("HEAD ") {
            // What a proxy is asked about its sign-in with.
            common::read_request(&mut stream).await;
            let answer = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
            let _ = stream.write_all(answer).await;
            let _ = stream.shutdown().await;
            return;
        }
        while head.starts_with("GET /api/") {
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let keep = {
                let mut st = self.state.lock().unwrap();
                let conn = *rest_conn.get_or_insert_with(|| {
                    st.rest_conns.0 += 1;
                    st.rest_conns.0
                });
                st.rest_conns.1 = conn;
                st.keep_rest
            };
            let head = String::from_utf8_lossy(&req);
            let mut status = "200 OK";
            let path = head.split([' ', '?']).nth(1).unwrap_or_default().to_owned();
            self.state.lock().unwrap().order.push(path);
            let body = if head.starts_with("GET /api/v1/me") {
                let mut held = {
                    let mut st = self.state.lock().unwrap();
                    st.me_calls += 1;
                    st.me_held.subscribe()
                };
                self.notify.notify_waiters();
                tokio::select! {
                    _ = held.wait_for(|held| !held) => {}
                    _ = stream.read(&mut buf) => {
                        self.state.lock().unwrap().me_abandoned += 1;
                        return;
                    }
                }
                let mut st = self.state.lock().unwrap();
                if !st.me_fails.is_empty() {
                    status = st.me_fails.remove(0);
                    "{}".to_owned()
                } else if let Some(body) = st.me_refused {
                    status = "401 Unauthorized";
                    body.to_owned()
                } else {
                    let mut me = json!({"_id": UID, "username": st.username, "name": st.name,
                                        "success": true});
                    let (status, chosen) = st.status;
                    for (field, value) in [("status", status), ("statusDefault", chosen)] {
                        if let Some(value) = value {
                            me[field] = json!(value);
                        }
                    }
                    me.to_string()
                }
            } else {
                let st = self.state.lock().unwrap();
                json!({"settings": [{"_id": "UI_Use_Real_Name", "value": st.real_name},
                                    {"_id": "Message_Read_Receipt_Enabled", "value": st.receipts},
                                    {"_id": "E2E_Enable", "value": st.encryption}],
                       "count": 3, "offset": 0, "total": 3, "success": true})
                .to_string()
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: {}\r\n\r\n{body}",
                body.len(),
                if keep { "keep-alive" } else { "close" },
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            if keep {
                continue;
            }
            let _ = stream.shutdown().await;
            return;
        }
        if self.state.lock().unwrap().refuse {
            return;
        }
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let idx = {
            let mut st = self.state.lock().unwrap();
            st.conns.push(cmd_tx);
            st.conns.len() - 1
        };
        let send = |v: Value| Message::text(v.to_string());
        if ws.send(send(json!({"server_id": "0"}))).await.is_err() {
            return;
        }
        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(Some(Out::Json(v))) => { let _ = ws.send(send(v)).await; }
                    Some(Some(Out::Raw(prefix, body, suffix))) => {
                        let _ = write_raw(&mut ws, &prefix, &body, &suffix).await;
                    }
                    // Killed. The end is said first: after a bare drop macOS now
                    // and then told the client nothing.
                    _ => {
                        let _ = ws.get_mut().shutdown().await;
                        return;
                    }
                },
                frame = ws.next() => {
                    let Some(Ok(Message::Text(t))) = frame else {
                        if matches!(frame, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                            self.state.lock().unwrap().log.push((idx, json!({"msg": "closed"})));
                            self.notify.notify_waiters();
                            return;
                        }
                        continue;
                    };
                    let v: Value = serde_json::from_str(&t).unwrap();
                    let reply = {
                        let mut st = self.state.lock().unwrap();
                        st.log.push((idx, v.clone()));
                        match v["msg"].as_str().unwrap_or_default() {
                            "connect" => Some(Out::Json(json!({"msg": "connected", "session": format!("s{idx}")}))),
                            "ping" => Some(Out::Json(json!({"msg": "pong", "id": v["id"]}))),
                            "method" if v["method"] == "bb4probe" && st.raw_result.is_some() => {
                                let body = st.raw_result.clone().unwrap();
                                let prefix = format!(r#"{{"msg":"result","id":{},"result":["#, v["id"]);
                                Some(Out::Raw(prefix, body, "]}".into()))
                            }
                            "method" if v["method"] == "login" => {
                                st.order.push("login".into());
                                let mut r = (st.login)(idx);
                                if r.is_null() {
                                    None
                                } else {
                                    r["msg"] = json!("result");
                                    r["id"] = v["id"].clone();
                                    Some(Out::Json(r))
                                }
                            }
                            "method" => {
                                let mut r = (st.method)(&v).unwrap_or_else(|| json!({"result": null}));
                                r["msg"] = json!("result");
                                r["id"] = v["id"].clone();
                                Some(Out::Json(r))
                            }
                            "sub" => {
                                st.order.push("sub".into());
                                let name = v["name"].as_str().unwrap_or_default();
                                let event = v["params"][0].as_str().unwrap_or_default();
                                match (st.sub)(idx, name, event) {
                                    SubReply::Ready => Some(Out::Json(json!({"msg": "ready", "subs": [v["id"]]}))),
                                    SubReply::Nosub(e) => Some(Out::Json(json!({"msg": "nosub", "id": v["id"], "error": e}))),
                                    SubReply::Hold => None,
                                }
                            }
                            _ => None,
                        }
                    };
                    self.notify.notify_waiters();
                    let sent = match reply {
                        Some(Out::Json(r)) => ws.send(send(r)).await.is_ok(),
                        Some(Out::Raw(prefix, body, suffix)) => {
                            write_raw(&mut ws, &prefix, &body, &suffix).await.is_ok()
                        }
                        None => true,
                    };
                    if !sent {
                        return;
                    }
                }
            }
        }
    }

    fn frames(&self, pred: impl Fn(usize, &Value) -> bool) -> Vec<(usize, Value)> {
        self.state
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|(i, v)| pred(*i, v))
            .cloned()
            .collect()
    }

    /// Waits until at least `n` logged frames match.
    async fn wait_frames(
        &self,
        n: usize,
        pred: impl Fn(usize, &Value) -> bool,
    ) -> Vec<(usize, Value)> {
        tokio::time::timeout(WAIT, async {
            loop {
                let notified = self.notify.notified();
                let got = self.frames(&pred);
                if got.len() >= n {
                    return got;
                }
                let _ = tokio::time::timeout(Duration::from_millis(50), notified).await;
            }
        })
        .await
        .expect("timed out waiting for client frames")
    }

    /// Answers the login a policy left without an answer.
    async fn answer_login(&self, mut answer: Value) {
        let login = self.wait_frames(1, |_, v| v["method"] == "login").await;
        answer["msg"] = json!("result");
        answer["id"] = login[0].1["id"].clone();
        self.send(answer);
    }

    /// Waits until `pred` holds for the mock's state.
    async fn until(&self, what: &str, pred: impl Fn(&State) -> bool) {
        let wait = async {
            while !pred(&self.state.lock().unwrap()) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waited = tokio::time::timeout(WAIT, wait).await;
        assert!(waited.is_ok(), "timed out: {what}");
    }

    fn hold_me(&self, held: bool) {
        self.state.lock().unwrap().me_held.send_replace(held);
    }

    fn conn_count(&self) -> usize {
        self.state.lock().unwrap().conns.len()
    }

    fn send(&self, v: Value) {
        let st = self.state.lock().unwrap();
        let _ = st.conns.last().unwrap().send(Some(Out::Json(v)));
    }

    /// Sends one text frame of `prefix`, `body` and `suffix` as raw bytes.
    fn send_raw(&self, prefix: &str, body: Arc<Vec<u8>>, suffix: &str) {
        let st = self.state.lock().unwrap();
        let out = Out::Raw(prefix.to_owned(), body, suffix.to_owned());
        let _ = st.conns.last().unwrap().send(Some(out));
    }

    fn kill(&self) {
        let st = self.state.lock().unwrap();
        let _ = st.conns.last().unwrap().send(None);
    }

    fn ready(&self, sub_id: &Value) {
        self.send(json!({"msg": "ready", "subs": [sub_id]}));
    }

    fn event(&self, collection: &str, event: &str, args: Value) {
        self.send(
            json!({"msg": "changed", "collection": collection, "id": "id",
                         "fields": {"eventName": event, "args": args}}),
        );
    }
}

/// Writes one unmasked text frame straight to the socket, after the mock's
/// earlier sends are flushed (so at a frame boundary).
async fn write_raw(
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    prefix: &str,
    body: &[u8],
    suffix: &str,
) -> std::io::Result<()> {
    ws.flush().await.map_err(std::io::Error::other)?;
    let len = prefix.len() + body.len() + suffix.len();
    let mut head = vec![0x81_u8];
    if len < 126 {
        head.push(len as u8);
    } else if let Ok(short) = u16::try_from(len) {
        head.push(126);
        head.extend(short.to_be_bytes());
    } else {
        head.push(127);
        head.extend((len as u64).to_be_bytes());
    }
    let s = ws.get_mut();
    s.write_all(&head).await?;
    s.write_all(prefix.as_bytes()).await?;
    s.write_all(body).await?;
    s.write_all(suffix.as_bytes()).await?;
    s.flush().await
}

fn is_sub(event: &'static str) -> impl Fn(usize, &Value) -> bool {
    move |_, v| v["msg"] == "sub" && v["params"][0] == event
}

fn options() -> SessionOptions {
    SessionOptions {
        backoff: BackoffConfig {
            initial: Duration::from_millis(50),
            max: Duration::from_millis(200),
            ..BackoffConfig::default()
        },
        subscribe_timeout: Duration::from_secs(3),
        resync_wait: Duration::from_secs(3),
        stream_retry_min: Duration::from_millis(50),
        stream_retry_max: Duration::from_millis(200),
        ..SessionOptions::default()
    }
}

async fn start_with(mock: &Mock, opts: SessionOptions) -> Result<(Session, SessionEvents), Error> {
    let tls = TlsConfig::new().build().unwrap();
    tokio::time::timeout(
        WAIT,
        Session::start(mock.server(), &tls, Credentials::new(UID, "tok"), opts),
    )
    .await
    .expect("start timed out")
}

async fn start(mock: &Mock) -> (Session, SessionEvents) {
    let (s, mut e) = start_with(mock, options()).await.unwrap();
    expect(&mut e, |e| matches!(e, SessionEvent::Ready { .. })).await;
    (s, e)
}

async fn expect(events: &mut SessionEvents, pred: impl Fn(&SessionEvent) -> bool) -> SessionEvent {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.recv().await {
                Some(e) if pred(&e) => return e,
                Some(_) => {}
                None => panic!("event stream ended"),
            }
        }
    })
    .await
    .expect("timed out waiting for an event")
}

async fn collect_for(events: &mut SessionEvents, window: Duration) -> Vec<SessionEvent> {
    let deadline = tokio::time::Instant::now() + window;
    let mut out = Vec::new();
    while let Ok(Some(e)) = tokio::time::timeout_at(deadline, events.recv()).await {
        out.push(e);
    }
    out
}

async fn drain_until_end(events: &mut SessionEvents) -> Vec<SessionEvent> {
    tokio::time::timeout(WAIT, async {
        let mut out = Vec::new();
        while let Some(e) = events.recv().await {
            out.push(e);
        }
        out
    })
    .await
    .expect("event stream did not end")
}

fn is_resync(e: &SessionEvent) -> bool {
    matches!(e, SessionEvent::Resync { .. })
}

#[tokio::test]
async fn subscribes_every_stream_with_exact_params() {
    let mock = Mock::start().await;
    let (session, _events) = start(&mock).await;

    let subs: BTreeSet<String> = mock
        .frames(|i, v| i == 0 && v["msg"] == "sub")
        .into_iter()
        .map(|(_, v)| format!("{}|{}", v["name"].as_str().unwrap(), v["params"]))
        .collect();
    let golden: BTreeSet<String> =
        ["stream-room-messages|[\"__my_messages__\",{\"args\":[],\"useCollection\":false}]"]
            .into_iter()
            .map(str::to_owned)
            .chain(
                [
                    "message",
                    "notification",
                    "rooms-changed",
                    "subscriptions-changed",
                    "uiInteraction",
                    "e2ekeyRequest",
                    "userData",
                    "video-conference",
                    "force_logout",
                    "calendar",
                    "banners",
                    "webdav",
                    "departmentAgentData",
                ]
                .iter()
                .map(|e| {
                    format!(
                        "stream-notify-user|[\"{UID}/{e}\",{{\"args\":[],\"useCollection\":false}}]"
                    )
                }),
            )
            .chain(
                [
                    "user-status",
                    "Users:NameChanged",
                    "Users:Deleted",
                    "updateAvatar",
                    "updateEmojiCustom",
                    "deleteEmojiCustom",
                    "roles-change",
                    "permissions-changed",
                    "private-settings-changed",
                    "updateCustomUserStatus",
                    "deleteCustomUserStatus",
                    "banner-changed",
                    "new-banner",
                    "omnichannel.priority-changed",
                ]
                .iter()
                .map(|e| {
                    format!(
                        "stream-notify-logged|[\"{e}\",{{\"args\":[],\"useCollection\":false}}]"
                    )
                }),
            )
            .chain(
                [
                    "public-settings-changed",
                    "updateCustomSound",
                    "deleteCustomSound",
                ]
                .iter()
                .map(|e| {
                    format!("stream-notify-all|[\"{e}\",{{\"args\":[],\"useCollection\":false}}]")
                }),
            )
            .chain(["stream-roles|[\"roles\",{\"args\":[],\"useCollection\":false}]".to_owned()])
            .chain(["stream-apps|[\"apps\",{\"args\":[],\"useCollection\":false}]".to_owned()])
            .collect();
    assert_eq!(subs, golden);
    assert_eq!(global_subscriptions(UID).len(), golden.len());

    // Room streams, then unsub on drop.
    let watch = session.watch_room(RID).await.unwrap();
    assert!(watch.missing().is_empty());
    let room: Vec<(usize, Value)> =
        mock.frames(|_, v| v["msg"] == "sub" && v["name"] == "stream-notify-room");
    let got: BTreeSet<String> = room.iter().map(|(_, v)| v["params"].to_string()).collect();
    let want: BTreeSet<String> = [
        "deleteMessage",
        "deleteMessageBulk",
        "user-activity",
        "messagesRead",
        "videoconf",
        "messagesImported",
        "e2e.keyRequest",
    ]
    .iter()
    .map(|e| serde_json::to_string(&stream_params(&format!("{RID}/{e}"))).unwrap())
    .collect();
    assert_eq!(got, want);
    assert_eq!(room_subscriptions(RID, false).len(), want.len());
    assert_eq!(room_subscriptions(RID, true).len(), want.len() + 1);
    let ids: BTreeSet<String> = room.iter().map(|(_, v)| v["id"].to_string()).collect();
    drop(watch);
    let unsubs = mock
        .wait_frames(ids.len(), |_, v| v["msg"] == "unsub")
        .await;
    let unsub_ids: BTreeSet<String> = unsubs.iter().map(|(_, v)| v["id"].to_string()).collect();
    assert_eq!(unsub_ids, ids);
    session.close().await;
}

/// A session that starts with one stream's `ready` held back while the server
/// streams messages `m0`, `m1`, ... of 16 KiB: `sent` of them are read by the
/// client before the `ready`. The unread frames may weigh 1 MiB.
async fn started_late(sent: usize) -> (Mock, Session, SessionEvents) {
    let mock = Mock::start().await;
    mock.set_sub(|_, _, event| {
        if event == "roles" {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    let opts = SessionOptions {
        max_frame_weight: 1 << 20,
        // The start waits for the held stream, however slow the machine.
        subscribe_timeout: WAIT,
        ..options()
    };
    let held = |v: &Value| v["msg"] == "sub" && v["name"] == "stream-roles";
    let server = async {
        let frames = mock.wait_frames(1, |_, v| held(v)).await;
        for n in 0..sent {
            stream_message(&mock, n);
        }
        // Answered in turn: every message before it was read.
        mock.send(json!({"msg": "ping", "id": "read"}));
        mock.wait_frames(1, |_, v| v["msg"] == "pong" && v["id"] == "read")
            .await;
        mock.ready(&frames[0].1["id"]);
    };
    let (started, ()) = tokio::join!(start_with(&mock, opts), server);
    let (session, events) = started.unwrap();
    (mock, session, events)
}

fn stream_message(mock: &Mock, n: usize) {
    mock.event(
        "stream-room-messages",
        "__my_messages__",
        json!([{"_id": format!("m{n}"), "rid": RID, "msg": "x".repeat(16 << 10),
                "ts": {"$date": 1_765_700_000_000_i64 + n as i64},
                "u": {"_id": "u2", "username": "bob"}},
               {"roomParticipant": true, "roomType": "c"}]),
    );
}

/// The events up to message `last`: `Ok` a message's number, `Err` a resync.
async fn numbers_until(
    events: &mut SessionEvents,
    last: usize,
) -> Vec<Result<usize, ResyncReason>> {
    let mut out = Vec::new();
    while out.last() != Some(&Ok(last)) {
        match expect(events, |_| true).await {
            SessionEvent::Message { message, .. } => {
                out.push(Ok(message.id[1..].parse().unwrap()));
            }
            SessionEvent::Resync { reason, .. } => out.push(Err(reason)),
            _ => {}
        }
    }
    out
}

/// What the server streams while a session waits for its streams is held up
/// to the weight of one frame, whatever their number.
#[tokio::test]
async fn a_held_ready_does_not_fill_the_memory() {
    let sent = 400;
    let (mock, session, mut events) = started_late(sent).await;
    stream_message(&mock, sent);
    let seen = numbers_until(&mut events, sent).await;
    let kept = seen.iter().filter(|e| e.is_ok()).count() - 1;
    // 1 MiB over a message of 16 KiB and some 5 KB of nodes.
    assert!((40..64).contains(&kept), "{kept} of {sent} held");
    session.close().await;
}

/// Past the weight the frames are dropped with one resync, in their place:
/// after everything kept and before everything streamed later, so that the
/// catch-up it asks for covers what was dropped. Below it nothing is lost
/// and no resync is asked.
#[tokio::test]
async fn a_heavy_queue_ends_in_a_resync_without_loss() {
    let (mock, session, mut events) = started_late(400).await;
    for n in 400..410 {
        stream_message(&mock, n);
    }
    let seen = numbers_until(&mut events, 409).await;
    let resyncs: Vec<usize> = (0..seen.len()).filter(|&i| seen[i].is_err()).collect();
    assert_eq!(resyncs.len(), 1, "{seen:?}");
    let at = resyncs[0];
    let Err(ResyncReason::Lagged { dropped, .. }) = seen[at] else {
        panic!("{:?}", seen[at]);
    };
    assert_eq!(dropped, 400 - at as u64);
    assert!(at > 0, "nothing kept");
    assert_eq!(seen[..at], (0..at).map(Ok).collect::<Vec<_>>());
    assert_eq!(seen[at + 1..], (400..410).map(Ok).collect::<Vec<_>>());
    session.close().await;

    let (mock, session, mut events) = started_late(30).await;
    stream_message(&mock, 30);
    let seen = numbers_until(&mut events, 30).await;
    assert_eq!(seen, (0..=30).map(Ok).collect::<Vec<_>>());
    session.close().await;
}

#[tokio::test]
async fn start_fails_without_a_required_stream() {
    let mock = Mock::start().await;
    mock.set_sub(|_, _, event| {
        if event == "__my_messages__" {
            SubReply::Nosub(json!({"error": "too-many-requests", "reason": "slow down",
                                   "details": {"timeToReset": 5000}}))
        } else {
            SubReply::Ready
        }
    });
    match start_with(&mock, options()).await {
        Err(Error::RateLimited { retry_after, .. }) => {
            assert_eq!(retry_after, Some(Duration::from_millis(5000)));
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    // The connection is closed again.
    mock.wait_frames(1, |_, v| v["msg"] == "closed").await;

    // A stream that never answers fails start too (after subscribe_timeout).
    let mock = Mock::start().await;
    mock.set_sub(|_, _, event| {
        if event == format!("{UID}/subscriptions-changed") {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    let opts = SessionOptions {
        subscribe_timeout: Duration::from_millis(500),
        ..options()
    };
    let err = start_with(&mock, opts).await.expect_err("start succeeded");
    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
}

#[tokio::test]
async fn refused_optional_stream_is_accepted_silently() {
    let mock = Mock::start().await;
    mock.set_sub(|_, _, event| {
        if event == "private-settings-changed" {
            SubReply::Nosub(json!({"error": "not-allowed", "reason": "Not allowed"}))
        } else {
            SubReply::Ready
        }
    });
    let (session, mut events) = start(&mock).await;
    let got = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(
        !got.iter()
            .any(|e| matches!(e, SessionEvent::Degraded { .. })),
        "{got:?}"
    );
    assert!(session.degraded_streams().is_empty());
    // Not retried.
    assert_eq!(
        mock.frames(|_, v| is_sub("private-settings-changed")(0, v))
            .len(),
        1
    );
    session.close().await;
}

#[tokio::test]
async fn resync_after_reconnect_waits_for_renewed_streams() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    // On the second connection, hold `user-status` until the test releases it.
    mock.set_sub(|conn, _, event| {
        if conn >= 1 && event == "user-status" {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    mock.kill();
    expect(&mut events, |e| {
        matches!(
            e,
            SessionEvent::Connection(ConnectionState::Reconnecting { .. })
        )
    })
    .await;
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    let held = mock
        .wait_frames(1, |i, v| i == 1 && is_sub("user-status")(i, v))
        .await;
    let early = collect_for(&mut events, Duration::from_millis(700)).await;
    assert!(
        !early.iter().any(is_resync),
        "resync before renewal: {early:?}"
    );
    mock.ready(&held[0].1["id"]);
    let ev = expect(&mut events, is_resync).await;
    assert_eq!(
        ev,
        SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: true,
        }
    );
    session.close().await;
}

#[tokio::test]
async fn resync_timeout_emits_again_when_streams_are_ready() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        resync_wait: Duration::from_millis(400),
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    mock.set_sub(|conn, _, event| {
        if conn >= 1 && event == "user-status" {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    mock.kill();
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    // That was start()'s Connected; now the reconnect.
    expect(&mut events, |e| {
        matches!(
            e,
            SessionEvent::Connection(ConnectionState::Reconnecting { .. })
        )
    })
    .await;
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    let t0 = tokio::time::Instant::now();
    let ev = expect(&mut events, is_resync).await;
    assert!(
        t0.elapsed() >= Duration::from_millis(300),
        "{:?}",
        t0.elapsed()
    );
    // Sent at the deadline with a stream still pending: not complete.
    assert_eq!(
        ev,
        SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: false,
        }
    );
    let held = mock
        .wait_frames(1, |i, v| i == 1 && is_sub("user-status")(i, v))
        .await;
    mock.ready(&held[0].1["id"]);
    let ev = expect(&mut events, is_resync).await;
    assert_eq!(
        ev,
        SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: true,
        }
    );
    session.close().await;
}

#[tokio::test]
async fn stopped_stream_is_resubscribed_and_reported() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let first = mock.wait_frames(1, is_sub("__my_messages__")).await;
    // The server stops the subscription (rate limiter).
    mock.send(json!({"msg": "nosub", "id": first[0].1["id"],
                     "error": {"error": "too-many-requests", "details": {"timeToReset": 100}}}));
    let ev = expect(&mut events, |e| matches!(e, SessionEvent::Degraded { .. })).await;
    assert_eq!(
        ev,
        SessionEvent::Degraded {
            streams: vec!["stream-room-messages:__my_messages__".into()]
        }
    );
    // Re-subscribed after timeToReset, then healthy again plus a resync.
    mock.wait_frames(2, is_sub("__my_messages__")).await;
    expect(
        &mut events,
        |e| matches!(e, SessionEvent::Degraded { streams } if streams.is_empty()),
    )
    .await;
    assert_eq!(
        expect(&mut events, is_resync).await,
        SessionEvent::Resync {
            reason: ResyncReason::StreamsRestored,
            complete: true,
        }
    );
    assert!(session.degraded_streams().is_empty());
    // Events flow through the new subscription.
    mock.event(
        "stream-room-messages",
        "__my_messages__",
        json!([{"_id": "m1", "rid": RID, "msg": "hi"}, {"roomParticipant": true}]),
    );
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Message { message, room_participant: true } if message.id == "m1")
    })
    .await;
    session.close().await;
}

#[tokio::test]
async fn watch_room_partial_and_total_failure() {
    let mock = Mock::start().await;
    let (session, _events) = start(&mock).await;
    let allow = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let allow2 = allow.clone();
    mock.set_sub(move |_, _, event| {
        if event.ends_with("/messagesRead") && !allow2.load(std::sync::atomic::Ordering::SeqCst) {
            SubReply::Nosub(json!({"error": "error-not-allowed"}))
        } else {
            SubReply::Ready
        }
    });
    let watch = session.watch_room(RID).await.unwrap();
    assert_eq!(
        watch.missing(),
        vec![format!("stream-notify-room:{RID}/messagesRead")]
    );
    // Retried in the background until it succeeds.
    mock.wait_frames(2, |_, v| {
        v["msg"] == "sub" && v["params"][0] == format!("{RID}/messagesRead")
    })
    .await;
    allow.store(true, std::sync::atomic::Ordering::SeqCst);
    tokio::time::timeout(WAIT, async {
        while !watch.missing().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("room stream not restored");
    drop(watch);

    mock.set_sub(|_, name, _| {
        if name == "stream-notify-room" {
            SubReply::Nosub(json!({"error": "error-not-allowed", "reason": "Not allowed"}))
        } else {
            SubReply::Ready
        }
    });
    let err = session
        .watch_room("other")
        .await
        .expect_err("watch succeeded");
    assert!(matches!(err, Error::Method(_)), "{err:?}");
    session.close().await;
}

#[tokio::test]
async fn logged_out_is_the_last_event() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    mock.set_login(|conn| {
        if conn >= 1 {
            json!({"error": {"error": 403, "reason": "You've been logged out by the server"}})
        } else {
            login_ok(conn)
        }
    });
    for i in 0..20 {
        mock.event(
            "stream-notify-room",
            &format!("{RID}/deleteMessage"),
            json!([{"_id": format!("d{i}")}]),
        );
    }
    mock.kill();
    let rest = drain_until_end(&mut events).await;
    assert!(
        matches!(rest.last(), Some(SessionEvent::LoggedOut { reason }) if reason.contains("403")
            || reason.contains("logged out")),
        "{rest:?}"
    );
    assert_eq!(session.connection_state(), ConnectionState::Closed);
    // No reconnect attempts afterwards.
    let conns = mock.conn_count();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(mock.conn_count(), conns);
}

#[tokio::test]
async fn token_revoked_during_start_is_unauthorized() {
    let mock = Mock::start().await;
    mock.set_sub(|conn, _, _| {
        if conn == 0 {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    mock.set_login(|conn| {
        if conn >= 1 {
            json!({"error": {"error": 403, "reason": "You've been logged out by the server"}})
        } else {
            login_ok(conn)
        }
    });
    let m = mock.clone();
    tokio::spawn(async move {
        m.wait_frames(1, |_, v| v["msg"] == "sub").await;
        m.kill();
    });
    let err = start_with(&mock, options())
        .await
        .expect_err("start succeeded");
    assert!(err.is_unauthorized(), "{err:?}");
}

#[tokio::test]
async fn user_activity_identity() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    session
        .set_user_activity(RID, None, &["user-typing"])
        .await
        .unwrap();
    session
        .set_user_activity(RID, Some("t1"), &[])
        .await
        .unwrap();
    let calls = mock
        .wait_frames(2, |_, v| v["method"] == "stream-notify-room")
        .await;
    assert_eq!(
        calls[0].1["params"],
        json!([format!("{RID}/user-activity"), "alice", ["user-typing"], {}])
    );
    assert_eq!(
        calls[1].1["params"],
        json!([format!("{RID}/user-activity"), "alice", [], {"tmid": "t1"}])
    );

    // A username change of the own user is picked up (re-read from `/me`).
    mock.state.lock().unwrap().username = "alice2".into();
    mock.event(
        "stream-notify-user",
        &format!("{UID}/userData"),
        json!([{"id": UID, "type": "updated", "diff": {"username": "alice2"}}]),
    );
    expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
    assert_eq!(session.me().unwrap().username.as_deref(), Some("alice2"));
    session
        .set_user_activity(RID, None, &["user-typing"])
        .await
        .unwrap();
    let calls = mock
        .wait_frames(3, |_, v| v["method"] == "stream-notify-room")
        .await;
    assert_eq!(calls[2].1["params"][1], "alice2");

    // UI_Use_Real_Name switched on: the real name is published.
    mock.event(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "UI_Use_Real_Name", "value": true}]),
    );
    expect(&mut events, |e| {
        matches!(e, SessionEvent::SettingChanged { .. })
    })
    .await;
    session
        .set_user_activity(RID, None, &["user-typing"])
        .await
        .unwrap();
    let calls = mock
        .wait_frames(4, |_, v| v["method"] == "stream-notify-room")
        .await;
    assert_eq!(calls[3].1["params"][1], "Alice A");
    session.close().await;

    // Read at start.
    let mock = Mock::start().await;
    mock.state.lock().unwrap().real_name = true;
    let (session, _events) = start(&mock).await;
    session
        .set_user_activity(RID, None, &["user-typing"])
        .await
        .unwrap();
    let calls = mock
        .wait_frames(1, |_, v| v["method"] == "stream-notify-room")
        .await;
    assert_eq!(calls[0].1["params"][1], "Alice A");
}

#[tokio::test]
async fn dropping_and_closing_end_everything() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let _watch = session.watch_room(RID).await.unwrap();
    drop(session);
    let rest = drain_until_end(&mut events).await;
    assert_eq!(
        rest.last(),
        Some(&SessionEvent::Connection(ConnectionState::Closed)),
        "{rest:?}"
    );
    // The socket is closed even though the RoomWatch is still alive.
    mock.wait_frames(1, |_, v| v["msg"] == "closed").await;

    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    session.close().await;
    let rest = drain_until_end(&mut events).await;
    assert_eq!(
        rest.last(),
        Some(&SessionEvent::Connection(ConnectionState::Closed))
    );
    assert_eq!(
        rest.iter()
            .filter(|e| matches!(e, SessionEvent::Connection(ConnectionState::Closed)))
            .count(),
        1
    );
}

#[tokio::test]
async fn non_participant_messages_are_flagged() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    mock.event(
        "stream-room-messages",
        "__my_messages__",
        json!([{"_id": "p1", "rid": "pub", "msg": "x"}, {"roomParticipant": false, "roomType": "c"}]),
    );
    let ev = expect(&mut events, |e| matches!(e, SessionEvent::Message { .. })).await;
    assert!(matches!(
        ev,
        SessionEvent::Message {
            room_participant: false,
            ..
        }
    ));
    session.close().await;
}

/// `readMessages` / `readThreads` go out on the session's connection with
/// the server's parameter shapes; a server without the method answers 404.
#[tokio::test]
async fn read_methods() {
    let mock = Mock::start().await;
    let (session, _events) = start(&mock).await;
    session.read_messages(RID, true).await.unwrap();
    session.read_messages(RID, false).await.unwrap();
    session.read_thread_method("t1").await.unwrap();
    let calls = mock
        .wait_frames(3, |_, v| {
            v["msg"] == "method" && (v["method"] == "readMessages" || v["method"] == "readThreads")
        })
        .await;
    let shapes: Vec<(Value, Value)> = calls
        .iter()
        .map(|(_, v)| (v["method"].clone(), v["params"].clone()))
        .collect();
    assert_eq!(
        shapes,
        [
            (json!("readMessages"), json!([RID, true])),
            (json!("readMessages"), json!([RID, false])),
            (json!("readThreads"), json!(["t1"])),
        ]
    );
    mock.state.lock().unwrap().method = Box::new(|v| {
        (v["method"] == "readMessages").then(|| {
            json!({"error": {"isClientSafe": true, "error": 404,
                "reason": "Method 'readMessages' not found", "errorType": "Meteor.Error"}})
        })
    });
    let e = session.read_messages(RID, true).await.unwrap_err();
    assert!(e.is_method_not_found(), "{e:?}");
    session.close().await;
}

fn set_refuse(mock: &Mock, refuse: bool) {
    mock.state.lock().unwrap().refuse = refuse;
}

#[tokio::test]
async fn watch_room_offline_subscribes_when_back() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        subscribe_timeout: Duration::from_millis(500),
        // A retry backoff would show up as a long delay below.
        stream_retry_min: Duration::from_secs(30),
        stream_retry_max: Duration::from_secs(60),
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    set_refuse(&mock, true);
    mock.kill();
    expect(&mut events, |e| {
        matches!(
            e,
            SessionEvent::Connection(ConnectionState::Reconnecting { .. })
        )
    })
    .await;
    let t0 = tokio::time::Instant::now();
    let watch = session.watch_room(RID).await.unwrap();
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    assert_eq!(watch.missing().len(), room_subscriptions(RID, false).len());
    // Offline for several subscribe timeouts: nothing is reported as degraded.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(session.degraded_streams().is_empty());
    set_refuse(&mock, false);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !watch.missing().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("room streams not subscribed after reconnect");
    let ev = expect(&mut events, is_resync).await;
    assert_eq!(
        ev,
        SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: true,
        }
    );
    let got = collect_for(&mut events, Duration::from_millis(300)).await;
    assert!(
        !got.iter()
            .any(|e| matches!(e, SessionEvent::Degraded { .. })),
        "{got:?}"
    );
    session.close().await;
}

#[tokio::test]
async fn failed_watch_room_reports_nothing() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    mock.set_sub(|_, name, _| {
        if name == "stream-notify-room" {
            SubReply::Nosub(json!({"error": "error-not-allowed"}))
        } else {
            SubReply::Ready
        }
    });
    session.watch_room(RID).await.expect_err("watch succeeded");
    let got = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(
        !got.iter()
            .any(|e| matches!(e, SessionEvent::Degraded { .. }) || is_resync(e)),
        "{got:?}"
    );

    // Dropping a watch with a down stream is not a restoration either.
    mock.set_sub(|_, _, event| {
        if event.ends_with("/messagesRead") {
            SubReply::Nosub(json!({"error": "error-not-allowed"}))
        } else {
            SubReply::Ready
        }
    });
    let watch = session.watch_room(RID).await.unwrap();
    expect(
        &mut events,
        |e| matches!(e, SessionEvent::Degraded { streams } if streams.len() == 1),
    )
    .await;
    drop(watch);
    let got = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(!got.iter().any(is_resync), "{got:?}");
    session.close().await;
}

/// Refuses the room streams of `RID` as the DDP rate limiter does while the
/// returned switch is on.
fn limit_room(mock: &Mock, ms: i64) -> Arc<std::sync::atomic::AtomicBool> {
    let limited = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let on = limited.clone();
    mock.set_sub(move |_, name, _| {
        if name == "stream-notify-room" && on.load(std::sync::atomic::Ordering::SeqCst) {
            SubReply::Nosub(json!({"error": "too-many-requests", "details": {"timeToReset": ms}}))
        } else {
            SubReply::Ready
        }
    });
    limited
}

fn room_names() -> Vec<String> {
    let mut names: Vec<String> = room_subscriptions(RID, false)
        .into_iter()
        .map(|(s, e)| format!("{s}:{e}"))
        .collect();
    names.sort();
    names
}

async fn nothing_missing(watch: &rocketchat::session::RoomWatch) {
    tokio::time::timeout(WAIT, async {
        while !watch.missing().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("room streams not subscribed");
}

const RESTORED: SessionEvent = SessionEvent::Resync {
    reason: ResyncReason::StreamsRestored,
    complete: true,
};

/// A room refused only for the server's rate limit keeps its watch: its
/// streams are asked again after `timeToReset`, and a `Resync` follows.
#[tokio::test]
async fn a_room_over_the_rate_limit_keeps_its_watch() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let limited = limit_room(&mock, 300);
    let watch = session.watch_room(RID).await.unwrap();
    assert_eq!(watch.missing(), room_names());
    let degraded = expect(&mut events, |e| matches!(e, SessionEvent::Degraded { .. })).await;
    assert_eq!(
        degraded,
        SessionEvent::Degraded {
            streams: room_names()
        }
    );
    limited.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(expect(&mut events, is_resync).await, RESTORED);
    nothing_missing(&watch).await;
    assert!(session.degraded_streams().is_empty());
    session.close().await;
}

/// One stream refused for another reason: the room is not to be had.
#[tokio::test]
async fn a_forbidden_room_over_the_rate_limit_is_an_error() {
    let mock = Mock::start().await;
    let (session, _events) = start(&mock).await;
    mock.set_sub(|_, _, event| {
        SubReply::Nosub(if event.ends_with("/videoconf") {
            json!({"error": "not-allowed"})
        } else {
            json!({"error": "too-many-requests", "details": {"timeToReset": 300}})
        })
    });
    let err = session.watch_room(RID).await.expect_err("watch succeeded");
    assert!(matches!(err, Error::Method(_)), "{err:?}");
    session.close().await;
}

/// A room closed while it waits for the limiter asks for nothing any more
/// and brings no `Resync`; opened again it brings one: what its new timeline
/// holds was read while its streams were named as down. A `Resync` in
/// between is enough: none follows then.
#[tokio::test]
async fn a_room_closed_over_the_rate_limit_asks_nothing() {
    for resynced in [false, true] {
        let mock = Mock::start().await;
        let (session, mut events) = start(&mock).await;
        let limited = limit_room(&mock, 100);
        let watch = session.watch_room(RID).await.unwrap();
        expect(&mut events, |e| matches!(e, SessionEvent::Degraded { .. })).await;
        drop(watch);
        limited.store(false, std::sync::atomic::Ordering::SeqCst);
        // The latest retry: `timeToReset` and 2 s of jitter. One that was on
        // its way at the close is unsubscribed.
        let got = collect_for(&mut events, Duration::from_millis(2500)).await;
        assert!(!got.iter().any(is_resync), "{got:?}");
        let ids = |msg: &str| -> BTreeSet<String> {
            let mine = |v: &Value| msg == "unsub" || v["name"] == "stream-notify-room";
            mock.frames(|_, v| v["msg"] == msg && mine(v))
                .iter()
                .map(|(_, v)| v["id"].as_str().unwrap().to_owned())
                .collect()
        };
        let (asked, ended) = (ids("sub"), ids("unsub"));
        let live = asked.difference(&ended).count();
        assert!(live <= room_names().len(), "asked after the close");

        if resynced {
            mock.kill();
            expect(&mut events, is_resync).await;
        }
        let watch = session.watch_room(RID).await.unwrap();
        if resynced {
            let got = collect_for(&mut events, Duration::from_millis(500)).await;
            assert!(!got.iter().any(is_resync), "{got:?}");
        } else {
            assert_eq!(expect(&mut events, is_resync).await, RESTORED);
        }
        assert!(watch.missing().is_empty());
        session.close().await;
    }
}

/// Two watches of one room, the first over the rate limit: once it is
/// dropped, the other has the streams and a `Resync` follows.
#[tokio::test]
async fn a_second_watch_of_a_room_brings_its_streams_back() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let limited = limit_room(&mock, 86_400_000);
    let first = session.watch_room(RID).await.unwrap();
    expect(&mut events, |e| matches!(e, SessionEvent::Degraded { .. })).await;
    limited.store(false, std::sync::atomic::Ordering::SeqCst);
    let second = session.watch_room(RID).await.unwrap();
    assert!(second.missing().is_empty());
    drop(first);
    assert_eq!(expect(&mut events, is_resync).await, RESTORED);
    assert!(session.degraded_streams().is_empty());
    session.close().await;
}

/// The streams of a room let in one after the other bring one `Resync`
/// between them, once the last is back.
#[tokio::test]
async fn streams_let_in_one_by_one_bring_one_resync() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    // Each refused once: their retries are spread over 2 s.
    let refused = Mutex::new(BTreeSet::new());
    mock.set_sub(move |_, name, event| {
        if name == "stream-notify-room" && refused.lock().unwrap().insert(event.to_owned()) {
            SubReply::Nosub(json!({"error": "too-many-requests", "details": {"timeToReset": 100}}))
        } else {
            SubReply::Ready
        }
    });
    let watch = session.watch_room(RID).await.unwrap();
    assert_eq!(watch.missing(), room_names());
    assert_eq!(expect(&mut events, is_resync).await, RESTORED);
    assert!(watch.missing().is_empty(), "{:?}", watch.missing());
    let got = collect_for(&mut events, Duration::from_millis(2500)).await;
    assert!(!got.iter().any(is_resync), "{got:?}");
    session.close().await;
}

/// A room refused with read receipts and encryption off is not to be had
/// either: the streams that are not asked do not count as had.
#[tokio::test]
async fn a_forbidden_room_that_needs_fewer_streams_is_an_error() {
    let mock = Mock::start().await;
    {
        let mut st = mock.state.lock().unwrap();
        st.receipts = false;
        st.encryption = false;
    }
    let (session, _events) = start(&mock).await;
    mock.set_sub(|_, _, _| SubReply::Nosub(json!({"error": "not-allowed"})));
    let err = session.watch_room(RID).await.expect_err("watch succeeded");
    assert!(matches!(err, Error::Method(_)), "{err:?}");
    session.close().await;
}

/// A room let in gets its `Resync` soon, whole, while another room still
/// waits for the limiter.
#[tokio::test]
async fn a_room_let_in_does_not_wait_for_another() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        // Waited for, it would end the test.
        resync_wait: WAIT * 2,
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    let limited = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let on = limited.clone();
    mock.set_sub(move |_, name, event| {
        let mine = event.starts_with(&format!("{RID}/"));
        let ms = if mine { 100 } else { 86_400_000 };
        let refused = !mine || on.load(std::sync::atomic::Ordering::SeqCst);
        if name == "stream-notify-room" && refused {
            SubReply::Nosub(json!({"error": "too-many-requests", "details": {"timeToReset": ms}}))
        } else {
            SubReply::Ready
        }
    });
    let watch = session.watch_room(RID).await.unwrap();
    let other = session.watch_room("room2").await.unwrap();
    limited.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(expect(&mut events, is_resync).await, RESTORED);
    nothing_missing(&watch).await;
    assert_eq!(other.missing().len(), room_names().len());
    session.close().await;
}

/// The limiter counts for each connection: a new one is asked at once, and
/// a room that waits there too does not hold back the reconnect's `Resync`.
/// Asked there and not answered yet, it does.
#[tokio::test]
async fn a_reconnect_does_not_wait_for_the_rate_limit() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        // Waited for, it would end the test.
        resync_wait: WAIT * 2,
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    limit_room(&mock, 86_400_000);
    let watch = session.watch_room(RID).await.unwrap();
    let reconnected = SessionEvent::Resync {
        reason: ResyncReason::Reconnected,
        complete: true,
    };
    mock.kill();
    assert_eq!(expect(&mut events, is_resync).await, reconnected);
    assert_eq!(watch.missing(), room_names());

    mock.set_sub(|_, name, _| {
        if name == "stream-notify-room" {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    let conn = mock.conn_count();
    mock.kill();
    let room = mock
        .wait_frames(room_names().len(), |i, v| {
            i >= conn && v["msg"] == "sub" && v["name"] == "stream-notify-room"
        })
        .await;
    let got = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(!got.iter().any(is_resync), "{got:?}");
    for (_, sub) in room {
        mock.ready(&sub["id"]);
    }
    assert_eq!(expect(&mut events, is_resync).await, reconnected);
    nothing_missing(&watch).await;
    session.close().await;
}

/// Read receipts turned off while that stream waits for the limiter: nothing
/// more is missed, so a `Resync` follows as when it comes back.
#[tokio::test]
async fn a_stream_no_longer_needed_counts_as_back() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    mock.set_sub(|_, _, event| {
        if event.ends_with("/messagesRead") {
            SubReply::Nosub(json!({"error": "too-many-requests", "details": {"timeToReset": 100}}))
        } else {
            SubReply::Ready
        }
    });
    let watch = session.watch_room(RID).await.unwrap();
    expect(&mut events, |e| matches!(e, SessionEvent::Degraded { .. })).await;
    mock.event(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Message_Read_Receipt_Enabled", "value": false}]),
    );
    assert_eq!(expect(&mut events, is_resync).await, RESTORED);
    assert!(watch.missing().is_empty());
    session.close().await;
}

/// A setting whose change was among the events dropped by a lag is read
/// again: the open room asks for the stream.
#[tokio::test]
async fn a_setting_changed_in_a_lag_is_learnt() {
    let (mock, session, _events) = started_late(400).await;
    let read = |mock: &Mock| mock.frames(|_, v| v["params"][0] == "room1/messagesRead");
    // Nothing of the session runs before the next `await`.
    mock.state.lock().unwrap().receipts = false;
    let watch = session.watch_room(RID).await.unwrap();
    assert_eq!(read(&mock).len(), 1);
    drop(watch);
    tokio::time::timeout(WAIT, async {
        loop {
            let asked = read(&mock).len();
            let _watch = session.watch_room(RID).await.unwrap();
            if read(&mock).len() == asked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the setting was not read again");
    session.close().await;
}

/// A room asks for read marks and key requests only while the server has
/// read receipts and encryption on. Receipts turned on: the open room asks
/// for them, and a `Resync` brings the marks made before; turned off and on
/// again it has them still.
#[tokio::test]
async fn a_room_asks_only_for_the_streams_it_needs() {
    let mock = Mock::start().await;
    {
        let mut st = mock.state.lock().unwrap();
        st.receipts = false;
        st.encryption = false;
    }
    let (session, mut events) = start(&mock).await;
    let asked = |mock: &Mock| -> Vec<String> {
        mock.frames(|_, v| v["msg"] == "sub" && v["name"] == "stream-notify-room")
            .iter()
            .map(|(_, v)| v["params"][0].as_str().unwrap().replace("room1/", ""))
            .collect()
    };
    let watch = session.watch_room(RID).await.unwrap();
    assert!(watch.missing().is_empty(), "{:?}", watch.missing());
    let mut first = asked(&mock);
    first.sort();
    assert_eq!(
        first,
        [
            "deleteMessage",
            "deleteMessageBulk",
            "messagesImported",
            "user-activity",
            "videoconf"
        ]
    );
    let set = |mock: &Mock, id: &str, on: bool| {
        mock.event(
            "stream-notify-all",
            "public-settings-changed",
            json!(["updated", {"_id": id, "value": on}]),
        );
    };
    set(&mock, "E2E_Enable", true);
    mock.wait_frames(1, |_, v| v["params"][0] == "room1/e2e.keyRequest")
        .await;
    set(&mock, "Message_Read_Receipt_Enabled", true);
    let mut got = Vec::new();
    loop {
        let ev = expect(&mut events, |_| true).await;
        got.push(ev.clone());
        if is_resync(&ev) {
            break;
        }
    }
    assert_eq!(got.last(), Some(&RESTORED));
    let name = "stream-notify-room:room1/messagesRead".to_owned();
    assert!(
        got.contains(&SessionEvent::Degraded {
            streams: vec![name]
        }),
        "{got:?}"
    );
    assert_eq!(asked(&mock).len(), 7);
    for on in [false, true, false, true] {
        set(&mock, "Message_Read_Receipt_Enabled", on);
    }
    let got = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(!got.iter().any(is_resync), "{got:?}");
    assert_eq!(asked(&mock).len(), 7);
    session.close().await;
}

#[tokio::test]
async fn restoration_resyncs_while_another_stream_stays_down() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        resync_wait: Duration::from_millis(300),
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    // `webdav` is refused for good from now on; `calendar` only once.
    let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let once2 = once.clone();
    mock.set_sub(move |_, _, event| {
        let limited = json!({"error": "too-many-requests", "details": {"timeToReset": 50}});
        let refused = event.ends_with("/webdav")
            || (event.ends_with("/calendar")
                && !once2.swap(true, std::sync::atomic::Ordering::SeqCst));
        if refused {
            SubReply::Nosub(limited)
        } else {
            SubReply::Ready
        }
    });
    let stop = |mock: &Mock, event: &str| {
        let ev = format!("{UID}/{event}");
        let sub = mock
            .frames(|_, v| v["msg"] == "sub" && v["params"][0] == ev.as_str())
            .pop()
            .unwrap();
        mock.send(json!({"msg": "nosub", "id": sub.1["id"],
                         "error": {"error": "too-many-requests"}}));
    };
    stop(&mock, "webdav");
    expect(
        &mut events,
        |e| matches!(e, SessionEvent::Degraded { streams } if streams.len() == 1),
    )
    .await;
    for round in 0..2 {
        stop(&mock, "calendar");
        // calendar comes back (after one refusal in the first round); the
        // Resync comes at the deadline, webdav still down: not complete.
        let ev = expect(&mut events, is_resync).await;
        assert_eq!(
            ev,
            SessionEvent::Resync {
                reason: ResyncReason::StreamsRestored,
                complete: false,
            },
            "round {round}"
        );
    }
    assert_eq!(
        session.degraded_streams(),
        vec![format!("stream-notify-user:{UID}/webdav")]
    );
    session.close().await;
}

/// After a reconnect the user is read again, once the streams that tell the
/// later changes are renewed, and told.
#[tokio::test]
async fn the_user_is_read_again_after_a_reconnect() {
    let mock = Mock::start().await;
    let opts = SessionOptions {
        subscribe_timeout: WAIT,
        resync_wait: WAIT,
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    let before = me_calls(&mock);
    mock.state.lock().unwrap().username = "renamed".into();
    mock.set_sub(|_, _, event| {
        if event.ends_with("/userData") {
            SubReply::Hold
        } else {
            SubReply::Ready
        }
    });
    mock.kill();
    let renewed = |i: usize, v: &Value| {
        i == 1 && v["msg"] == "sub" && v["params"][0] == format!("{UID}/userData")
    };
    let sub = mock.wait_frames(1, renewed).await;
    collect_for(&mut events, Duration::from_millis(600)).await;
    assert_eq!(me_calls(&mock), before, "/me asked before the streams");
    mock.ready(&sub[0].1["id"]);
    let ev = expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
    assert!(
        matches!(ev, SessionEvent::MeChanged(me, _) if me.username.as_deref() == Some("renamed"))
    );
    session
        .set_user_activity(RID, None, &["user-typing"])
        .await
        .unwrap();
    let calls = mock
        .wait_frames(1, |_, v| v["method"] == "stream-notify-room")
        .await;
    assert_eq!(calls[0].1["params"][1], "renamed");
    session.close().await;
}

/// Who listens may hold another user than the session does (the load reads
/// its own; an answer older than a change is not taken): each one read again
/// is told, also when the session knows no other, with when it was asked.
#[tokio::test]
async fn a_user_read_again_is_told_when_nothing_differs() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let hint = || {
        let event = format!("{UID}/userData");
        mock.event("stream-notify-user", &event, user_data(json!({})));
    };
    let mut last = std::time::Instant::now();
    for _ in 0..2 {
        hint();
        let ev = expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
        let SessionEvent::MeChanged(me, asked) = ev else {
            unreachable!()
        };
        assert_eq!(Some(*me), session.me());
        assert!(last < asked && asked < std::time::Instant::now());
        last = asked;
    }
    session.close().await;
}

/// A `/me` read again is given up with the session, not waited for.
#[tokio::test]
async fn a_closed_session_ends_the_user_read_again() {
    let mock = Mock::start().await;
    let (session, _events) = start(&mock).await;
    mock.hold_me(true);
    let (calls, given_up) = {
        let st = mock.state.lock().unwrap();
        (st.me_calls, st.me_abandoned)
    };
    let event = format!("{UID}/userData");
    mock.event("stream-notify-user", &event, user_data(json!({})));
    mock.until("/me", |st| st.me_calls == calls + 1).await;
    session.close().await;
    // Well within the request's own limit of a minute.
    let dropped = mock.until("the request dropped", |st| st.me_abandoned == given_up + 1);
    let dropped = tokio::time::timeout(Duration::from_secs(20), dropped).await;
    assert!(dropped.is_ok(), "the request went on");
}

/// The server sends no `userData` for a role, and a sync under way may bring
/// the user of before a change: after one of the own roles or name the user
/// is read again and told. Not for a role in a room, or another's.
#[tokio::test]
async fn an_own_role_or_name_reads_the_user_again() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let role = |uid: &str, scope: Option<&str>| {
        let mut change = json!({"type": "added", "_id": "maker", "u": {"_id": uid}});
        if let Some(scope) = scope {
            change["scope"] = json!(scope);
        }
        mock.event("stream-notify-logged", "roles-change", json!([change]));
    };
    let told = |e: &SessionEvent| matches!(e, SessionEvent::MeChanged(..));
    let before = me_calls(&mock);
    role("uid2", None);
    role(UID, Some(RID));
    let seen = collect_for(&mut events, Duration::from_millis(600)).await;
    assert!(!seen.iter().any(told), "{seen:?}");
    assert_eq!(me_calls(&mock), before);
    role(UID, None);
    expect(&mut events, told).await;
    assert_eq!(me_calls(&mock), before + 1);

    mock.state.lock().unwrap().username = "renamed".into();
    let name = json!([{"_id": UID, "name": "Alice A", "username": "renamed"}]);
    mock.event("stream-notify-logged", "Users:NameChanged", name);
    expect(&mut events, |e| {
        matches!(e, SessionEvent::UserNameChanged { .. })
    })
    .await;
    expect(&mut events, told).await;
    session.close().await;
}

// ===== `/me` at the start =====

const REFUSED: &str = "You've been logged out by the server";

fn login_refused() -> Value {
    json!({"error": {"error": 403, "reason": REFUSED}})
}

/// `/me` is on its way while the live connection is still being made, once,
/// and nothing is subscribed before the login.
#[tokio::test]
async fn the_user_is_asked_beside_the_connect() {
    let mock = Mock::start().await;
    mock.set_login(|_| Value::Null);
    let answers = async {
        mock.until("/me beside the login", |st| st.me_calls == 1)
            .await;
        mock.answer_login(login_ok(0)).await;
    };
    let ((session, _events), ()) = tokio::join!(start(&mock), answers);
    let order = mock.state.lock().unwrap().order.clone();
    let count = |what: &str| order.iter().filter(|o| *o == what).count();
    assert_eq!((count("/api/v1/me"), count("login")), (1, 1), "{order:?}");
    assert_eq!(count("/api/v1/settings.public"), 1, "{order:?}");
    let at = |what: &str| order.iter().position(|o| o == what).unwrap();
    assert!(at("login") < at("sub"), "{order:?}");
    assert!(at("/api/v1/me") < at("sub"), "{order:?}");
    session.close().await;
}

/// Who ends the session in every order of the answers: a refused login, or
/// after a good one Rocket.Chat's own words to `/me`; never another 401.
#[tokio::test]
async fn a_refusal_of_me_counts_only_after_the_login() {
    let html = "<html><h1>401 Authorization Required</h1></html>";
    let json = r#"{"success":false,"error":"Unauthorized","message":"Unauthorized"}"#;
    for (body, own) in [(NOT_LOGGED_IN, true), (html, false), (json, false)] {
        for login_good in [true, false] {
            for me_first in [true, false] {
                let case = format!("{body}, login {login_good}, /me first {me_first}");
                let mock = Mock::start().await;
                mock.state.lock().unwrap().me_refused = Some(body);
                mock.set_login(|_| Value::Null);
                mock.hold_me(!me_first);
                let login = if login_good {
                    login_ok(0)
                } else {
                    login_refused()
                };
                let mut starting = Box::pin(start_with(&mock, options()));
                let one_answer = async {
                    mock.until("both asked", |st| {
                        st.me_calls == 1 && st.order.iter().any(|o| o == "login")
                    })
                    .await;
                    if me_first || login_good {
                        if !me_first {
                            mock.answer_login(login.clone()).await;
                        }
                        // Nothing is decided by the first of the two alone.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                };
                tokio::select! {
                    biased;
                    r = &mut starting => panic!("{case}: decided too early: {:?}", r.err()),
                    () = one_answer => {}
                }
                if me_first || !login_good {
                    // A refused login is enough: `/me` may still be held.
                    mock.answer_login(login).await;
                } else {
                    mock.hold_me(false);
                }
                let result = starting.await;
                let e = result.err().unwrap_or_else(|| panic!("{case}: started"));
                assert_eq!(e.is_unauthorized(), !login_good || own, "{case}: {e:?}");
                assert_eq!(e.to_string().contains(REFUSED), !login_good, "{case}: {e}");
                assert_eq!(mock.state.lock().unwrap().me_calls, 1, "{case}");
            }
        }
    }
}

/// A `/me` that hangs holds back what needs the user, and nothing else.
#[tokio::test]
async fn a_me_that_hangs_holds_the_streams_only() {
    let mock = Mock::start().await;
    mock.hold_me(true);
    let answers = async {
        mock.until("the login", |st| st.order.iter().any(|o| o == "login"))
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!mock.state.lock().unwrap().order.iter().any(|o| o == "sub"));
        mock.hold_me(false);
    };
    let ((session, _events), ()) = tokio::join!(start(&mock), answers);
    session.close().await;
}

/// A start dropped while `/me` is under way takes the request with it, and
/// nothing is asked afterwards.
#[tokio::test]
async fn a_dropped_start_leaves_no_request() {
    for logged_in in [false, true] {
        let mock = Mock::start().await;
        mock.hold_me(true);
        mock.set_login(move |i| if logged_in { login_ok(i) } else { Value::Null });
        let asked = mock.until("both asked", |st| {
            st.me_calls == 1 && st.order.iter().any(|o| o == "login")
        });
        tokio::select! {
            _ = start_with(&mock, options()) => panic!("it ended"),
            () = asked => {}
        }
        mock.until("the request dropped", |st| st.me_abandoned == 1)
            .await;
        mock.wait_frames(1, |_, v| v["msg"] == "closed").await;
        mock.hold_me(false);
        let order = mock.state.lock().unwrap().order.clone();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(mock.state.lock().unwrap().order, order);
        assert_eq!(mock.conn_count(), 1);
    }
}

/// A running session closed while a `/me` is under way: its answer brings
/// nothing after the end.
#[tokio::test]
async fn a_session_closed_during_me_says_nothing_more() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    mock.hold_me(true);
    mock.state.lock().unwrap().name = "Alice B".into();
    let before = me_calls(&mock);
    let event = format!("{UID}/userData");
    mock.event("stream-notify-user", &event, user_data(json!({})));
    mock.until("/me again", |st| st.me_calls == before + 1)
        .await;
    session.close().await;
    mock.hold_me(false);
    let rest = drain_until_end(&mut events).await;
    assert_eq!(
        rest.last(),
        Some(&SessionEvent::Connection(ConnectionState::Closed))
    );
    assert!(
        !rest
            .iter()
            .any(|e| matches!(e, SessionEvent::MeChanged(..))),
        "{rest:?}"
    );
}

/// A `/me` that fails in passing is asked again once, whether the login had
/// ended by then or not. One refused for asking too often is not: the login
/// was accepted, and the session starts without the user.
#[tokio::test]
async fn a_me_that_did_not_get_through_is_asked_again() {
    const DOWN: &str = "503 Unavailable";
    for (fails, asked, started) in [
        (vec![DOWN], 2, true),
        (vec![DOWN, DOWN], 2, false),
        (vec!["429 Too Many"], 1, true),
    ] {
        for me_first in [true, false] {
            let case = format!("{fails:?}, /me first {me_first}");
            let mock = Mock::start().await;
            mock.state.lock().unwrap().me_fails = fails.clone();
            mock.set_login(|_| Value::Null);
            mock.hold_me(!me_first);
            let answers = async {
                mock.until("/me asked", |st| st.me_calls == 1).await;
                if me_first {
                    mock.until("/me answered", |st| st.me_fails.len() < fails.len())
                        .await;
                }
                mock.answer_login(login_ok(0)).await;
                mock.hold_me(false);
            };
            let (start, ()) = tokio::join!(start_with(&mock, options()), answers);
            assert_eq!(start.is_ok(), started, "{case}");
            assert_eq!(me_calls(&mock), asked, "{case}");
        }
    }
}

/// A 429 whose limit resets `after` from now.
fn too_many(after: Duration) -> &'static str {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let reset = (now.unwrap() + after).as_millis();
    format!("429 Too Many\r\nx-ratelimit-reset: {reset}").leak()
}

/// The user refused for asking too often costs no connection: the session
/// runs, and `/me` is asked again once the server allows it.
#[tokio::test]
async fn a_rate_limited_me_keeps_the_connection() {
    let mock = Mock::start().await;
    let limit = Duration::from_secs(3);
    let asked = std::time::Instant::now();
    mock.state.lock().unwrap().me_fails = vec![too_many(limit)];
    let (session, mut events) = start_with(&mock, options()).await.unwrap();
    assert!(session.me().is_none());
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    // The streams run without the user.
    let event = format!("{UID}/userData");
    mock.event("stream-notify-user", &event, user_data(json!({})));
    let told = expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
    let SessionEvent::MeChanged(me, _) = told else {
        unreachable!()
    };
    assert_eq!(me.username.as_deref(), Some("alice"));
    assert!(session.me().is_some());
    // The reset is told in whole milliseconds.
    assert!(asked.elapsed() + Duration::from_millis(5) >= limit);
    assert_eq!((me_calls(&mock), mock.conn_count()), (2, 1));
    session.close().await;
}

/// A gateway's 401 to the repeated `/me` is a failure like the others: the
/// user is asked for again without a hint.
#[tokio::test]
async fn a_gateways_401_to_the_owed_me_is_no_end_of_it() {
    let mock = Mock::start().await;
    let limited = too_many(Duration::from_secs(1));
    mock.state.lock().unwrap().me_fails = vec![limited, "401 Unauthorized"];
    let (session, mut events) = start_with(&mock, options()).await.unwrap();
    assert!(session.me().is_none());
    let told = expect(&mut events, |e| {
        is_resync(e) || matches!(e, SessionEvent::MeChanged(..))
    });
    assert!(matches!(told.await, SessionEvent::MeChanged(..)));
    assert_eq!(me_calls(&mock), 3);
    session.close().await;
}

/// A start that follows a failed one asks `/me` only after the login.
#[tokio::test]
async fn a_later_start_asks_me_after_the_login() {
    let mock = Mock::start().await;
    mock.set_login(|_| login_refused());
    let late = || SessionOptions {
        early_me: false,
        ..options()
    };
    assert!(start_with(&mock, late()).await.is_err());
    assert_eq!(me_calls(&mock), 0);
    mock.set_login(login_ok);
    let (session, _events) = start_with(&mock, late()).await.unwrap();
    assert_eq!(me_calls(&mock), 1);
    assert!(session.me().is_some());
    session.close().await;
}

/// Whose token it is, the live login says: a rate limit of `/me` lets no
/// other user in.
#[tokio::test]
async fn another_user_is_refused_also_when_me_is_rate_limited() {
    let mock = Mock::start().await;
    mock.state.lock().unwrap().me_fails = vec!["429 Too Many"; 2];
    mock.set_login(
        |_| json!({"result": {"id": "somebody-else", "token": "tok", "type": "resume"}}),
    );
    let refused = start_with(&mock, options()).await.err();
    let e = refused.unwrap_or_else(|| panic!("started"));
    assert!(e.is_unauthorized(), "{e:?}");
}

/// "Offline" from before the login that brings the user online stands for
/// the status they chose; any other one stays.
#[tokio::test]
async fn offline_from_before_the_login_is_the_chosen_status() {
    use rocketchat::models::UserStatus as S;
    for (status, chosen, shown) in [
        ("offline", Some("busy"), Some(S::Busy)),
        ("offline", Some("away"), Some(S::Away)),
        // Invisible.
        ("offline", Some("offline"), Some(S::Offline)),
        ("offline", Some("online"), Some(S::Online)),
        ("offline", None, None),
        ("away", Some("online"), Some(S::Away)),
    ] {
        let mock = Mock::start().await;
        mock.state.lock().unwrap().status = (Some(status), chosen);
        let (session, _events) = start(&mock).await;
        assert_eq!(session.me().unwrap().status, shown, "{status}, {chosen:?}");
        session.close().await;
    }
}

/// The REST connection the next request goes over.
async fn rest_conn(mock: &Mock, session: &Session) -> usize {
    session.rest().me().await.unwrap();
    mock.state.lock().unwrap().rest_conns.1
}

/// The connection an anonymous download of the server goes over.
async fn anonymous_conn(mock: &Mock, session: &Session) -> usize {
    let file = session.rest().download("/api/v1/info").await.unwrap();
    assert!(file.stream().count().await > 0);
    mock.state.lock().unwrap().rest_conns.1
}

/// What was found out about the server's place while it was not reached is
/// forgotten at the return: anonymous downloads have new clients then too.
#[tokio::test]
async fn a_return_renews_the_anonymous_clients() {
    let mock = Mock::start().await;
    mock.state.lock().unwrap().keep_rest = true;
    let (session, mut events) = start(&mock).await;
    set_refuse(&mock, true);
    mock.kill();
    expect(&mut events, |e| {
        matches!(
            e,
            SessionEvent::Connection(ConnectionState::Reconnecting { .. })
        )
    })
    .await;
    let away = anonymous_conn(&mock, &session).await;
    assert_eq!(anonymous_conn(&mock, &session).await, away, "used again");
    set_refuse(&mock, false);
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    assert_ne!(anonymous_conn(&mock, &session).await, away);
    session.close().await;
}

/// A server that refuses every sign-in is tried again, and the state says why
/// from the first refusal on, at the start of a session and in a running one;
/// nobody is signed out, and once it lets the session in the reason is gone.
#[tokio::test]
async fn a_server_that_refuses_every_sign_in_is_named() {
    let refuse = |_: usize| {
        json!({"error": {"isClientSafe": true, "error": "error-invalid-login-attempt",
            "reason": "Invalid login attempt",
            "message": "Invalid login attempt [error-invalid-login-attempt]",
            "errorType": "Meteor.Error"}})
    };
    let mock = Mock::start().await;
    mock.set_login(refuse);
    let e = start_with(&mock, options()).await.unwrap_err();
    assert_eq!(
        ConnectFailure::of(&e).kind,
        ConnectFailureKind::SignInsRefused
    );

    mock.set_login(login_ok);
    let (session, mut events) = start(&mock).await;
    mock.set_login(refuse);
    mock.kill();
    // The first is the loss itself.
    for refused in [false, true, true] {
        let e = expect(&mut events, |e| {
            matches!(
                e,
                SessionEvent::Connection(ConnectionState::Reconnecting { .. })
            )
        })
        .await;
        let SessionEvent::Connection(ConnectionState::Reconnecting { failure, .. }) = e else {
            unreachable!();
        };
        assert_eq!(
            failure.map(|f| f.kind),
            refused.then_some(ConnectFailureKind::SignInsRefused)
        );
    }
    mock.set_login(login_ok);
    expect(&mut events, |e| {
        matches!(e, SessionEvent::Connection(ConnectionState::Connected))
    })
    .await;
    session.close().await;
}

/// A session with the server `url` over `rules`, trusting `pin` for `chat.test`.
async fn start_over(
    url: &str,
    rules: &Rules,
    pin: Option<[u8; 32]>,
) -> Result<(Session, SessionEvents), Error> {
    let mut tls = TlsConfig::new().proxy(rules.clone());
    if let Some(pin) = pin {
        tls = tls.trust("chat.test", pin);
    }
    let (tls, server) = (tls.build().unwrap(), ServerUrl::parse(url).unwrap());
    let start = Session::start(server, &tls, Credentials::new(UID, "tok"), options());
    tokio::time::timeout(WAIT, start).await.expect("start")
}

/// `mock` behind TLS for the name `chat.test`: the port, and the certificate's fingerprint.
async fn over_tls(mock: &Mock) -> (u16, [u8; 32]) {
    use tokio_rustls::rustls::{ServerConfig, crypto, pki_types};
    let (cert, key) = common::self_signed(&["chat.test"]);
    let pin = rocketchat::tls::fingerprint(&cert);
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.into()],
            pki_types::PrivateKeyDer::Pkcs8(key.into()),
        )
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let to = mock.port;
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(tcp).await?;
                let mut plain = TcpStream::connect(("127.0.0.1", to)).await?;
                tokio::io::copy_bidirectional(&mut tls, &mut plain).await
            });
        }
    });
    (port, pin)
}

/// REST and the live connection go the same way: through the proxy, which alone knows the
/// server's name, or both past it where the server is an exception.
#[tokio::test]
async fn rest_and_the_live_connection_go_one_way() {
    let mock = Mock::start().await;
    let (secure, pin) = over_tls(&mock).await;
    let sign_in = || SignIn::Basic {
        user: "ann".into(),
        password: "p%41 ü".into(),
    };
    for (scheme, url, wanted) in [
        ("http", "https://chat.test", "CONNECT chat.test:443 "),
        ("socks5", "https://chat.test", "SOCKS5 chat.test:443"),
        ("socks5", "http://chat.test", "SOCKS5 chat.test:80"),
    ] {
        let port = if url.starts_with("https") {
            secure
        } else {
            mock.port
        };
        let proxy = TestProxy::start(&[("chat.test", port)], Manner::SignIn("ann", "p%41 ü")).await;
        let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
        let rules = Rules::manual(&address, "", sign_in());
        let (session, _events) = start_over(url, &rules, Some(pin)).await.unwrap();
        session.rest().me().await.unwrap();
        // The questions about the sign-in, the live connection, and REST.
        let heads = proxy.heads();
        assert!(heads.len() >= 3, "{heads:?}");
        assert!(heads.iter().all(|h| h.starts_with(wanted)), "{heads:?}");
        let right = ("ann".to_owned(), "p%41 ü".to_owned());
        assert!(proxy.signed().iter().all(|s| *s == right));
        assert_ne!(session.link().unwrap().route, 0);
        session.close().await;
    }

    let proxy = TestProxy::start(&[], Manner::Pass).await;
    let address = format!("127.0.0.1:{}", proxy.port);
    for (bypass, past) in [
        ("<-loopback>", false),
        ("<-loopback>, 127.0.0.1", true),
        ("", true),
    ] {
        let before = proxy.heads().len();
        let rules = Rules::manual(&address, bypass, SignIn::None);
        let url = format!("http://127.0.0.1:{}", mock.port);
        let (session, _events) = start_over(&url, &rules, None).await.unwrap();
        session.rest().me().await.unwrap();
        let heads = proxy.heads().split_off(before);
        let seen = |what: &str| heads.iter().any(|h| h.starts_with(what));
        assert_eq!(seen("CONNECT "), !past, "{heads:?}");
        assert_eq!(seen("GET http://127.0.0.1:"), !past, "{heads:?}");
        assert_eq!(session.link().unwrap().route == 0, past);
        session.close().await;
    }
}

/// Where nothing can go out neither REST nor the live connection reaches the server.
#[tokio::test]
async fn an_unusable_proxy_lets_nothing_out() {
    let mock = Mock::start().await;
    let rules = Rules::manual("http://proxy corp:80", "<-loopback>", SignIn::None);
    let url = format!("http://127.0.0.1:{}", mock.port);
    let e = start_over(&url, &rules, None).await.unwrap_err();
    let failure = ConnectFailure::of(&e);
    let unusable = ConnectFailureKind::Proxy(ProxyFailure::Unusable);
    assert_eq!(failure.kind, unusable);
    assert!(failure.is_standing());
    let tls = TlsConfig::new().proxy(rules).build().unwrap();
    let rest = rocketchat::RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
    let e = rest.me().await.unwrap_err();
    assert!(matches!(e, Error::Proxy(ProxyFailure::Unusable)), "{e:?}");
    assert_eq!(
        (mock.conn_count(), mock.state.lock().unwrap().me_calls),
        (0, 0)
    );
}

/// A proxy that carries requests and opens no tunnel: REST works, and the live connection says
/// why it does not. As an exception the server is reached both ways.
#[tokio::test]
async fn a_proxy_without_tunnels_is_named() {
    let mock = Mock::start().await;
    let proxy = TestProxy::start(&[], Manner::NoTunnel).await;
    let address = format!("127.0.0.1:{}", proxy.port);
    let url = format!("http://127.0.0.1:{}", mock.port);
    let rules = Rules::manual(&address, "<-loopback>", SignIn::None);
    let e = start_over(&url, &rules, None).await.unwrap_err();
    let failure = ConnectFailure::of(&e);
    assert_eq!(
        failure.kind,
        ConnectFailureKind::Proxy(ProxyFailure::Refused)
    );
    assert!(!failure.is_standing());
    let tls = TlsConfig::new().proxy(rules).build().unwrap();
    let rest = rocketchat::RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
    rest.me().await.unwrap();
    assert!(
        proxy
            .heads()
            .last()
            .unwrap()
            .starts_with("GET http://127.0.0.1:")
    );

    let rules = Rules::manual(&address, "<-loopback>, 127.0.0.1", SignIn::None);
    let (session, _events) = start_over(&url, &rules, None).await.unwrap();
    session.close().await;
}

/// A running session says what the proxy does to its reconnects, and comes back with the proxy.
/// A sign-in that is no longer accepted is sent once more by the live connection and by nobody
/// after it.
#[tokio::test]
async fn a_running_session_names_the_proxys_failure() {
    let mock = Mock::start().await;
    let names = [("chat.test", mock.port)];
    let right = Manner::SignIn("ann", "old");
    let proxy = TestProxy::start(&names, right.clone()).await;
    let sign_in = SignIn::Basic {
        user: "ann".into(),
        password: "old".into(),
    };
    let rules = Rules::manual(&format!("127.0.0.1:{}", proxy.port), "", sign_in);
    let (session, mut events) = start_over("http://chat.test", &rules, None).await.unwrap();
    let refused = ProxyFailure::SignIn { refused: true };
    for (manner, failure) in [
        (Manner::Status(503), ProxyFailure::Refused),
        (Manner::SignIn("ann", "new"), refused),
    ] {
        let before = proxy.signed().len();
        proxy.set(manner);
        proxy.cut();
        let named = |e: &SessionEvent| {
            matches!(e, SessionEvent::Connection(ConnectionState::Reconnecting {
                attempt, failure: Some(f), ..
            }) if *attempt > 3 && f.kind == ConnectFailureKind::Proxy(failure))
        };
        expect(&mut events, named).await;
        if failure == refused {
            assert_eq!(proxy.signed().len(), before + 1);
            let e = session.rest().me().await.unwrap_err();
            assert!(matches!(e, Error::Proxy(f) if f == refused), "{e:?}");
            assert!(e.is_transient() && !e.is_unauthorized());
            assert_eq!(proxy.signed().len(), before + 1);
            // As `proxy::retry_sign_in` does for the rules of the process.
            break;
        }
        proxy.set(right.clone());
        expect(&mut events, |e| {
            matches!(e, SessionEvent::Connection(ConnectionState::Connected))
        })
        .await;
    }
    session.close().await;
}

/// What ends the realtime connection mostly ended the REST client's too: a
/// loss, and a reconnect asked for, give the client new ones.
#[tokio::test]
async fn a_lost_connection_renews_the_rest_client() {
    let mock = Mock::start().await;
    mock.state.lock().unwrap().keep_rest = true;
    let (session, mut events) = start(&mock).await;
    let first = rest_conn(&mock, &session).await;
    assert_eq!(rest_conn(&mock, &session).await, first, "used again");
    let opened = mock.state.lock().unwrap().rest_conns.0;

    // As soon as the loss is known, while the session still reconnects.
    set_refuse(&mock, true);
    mock.kill();
    expect(&mut events, |e| {
        matches!(
            e,
            SessionEvent::Connection(ConnectionState::Reconnecting { .. })
        )
    })
    .await;
    let second = rest_conn(&mock, &session).await;
    assert!(second > opened, "{second} of {opened}");
    let opened = mock.state.lock().unwrap().rest_conns.0;

    // At once, also while it was not connected.
    session.reconnect_now();
    let third = rest_conn(&mock, &session).await;
    assert!(third > opened, "{third} of {opened}");
    set_refuse(&mock, false);
    expect(&mut events, is_resync).await;
    assert_eq!(session.link().unwrap().peer.port(), mock.port);
    session.close().await;
}

fn user_data(diff: Value) -> Value {
    json!([{"id": UID, "type": "updated", "diff": diff}])
}

fn me_calls(mock: &Mock) -> usize {
    mock.state.lock().unwrap().me_calls
}

/// Rocket.Chat's answer to a dead token (`authenticationHono.ts`).
const NOT_LOGGED_IN: &str = r#"{"status":"error","message":"You must be logged in to do this."}"#;

/// Any member of a shared room can publish `{rid}/userData`, which the server
/// relays to the user's `{uid}/userData`: its fields are never applied.
#[tokio::test]
async fn forged_user_data_does_not_change_the_user() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let before = me_calls(&mock);
    mock.event(
        "stream-notify-user",
        &format!("{UID}/userData"),
        user_data(json!({"name": "SPOOF", "username": "spoof", "roles": ["admin"]})),
    );
    let seen = collect_for(&mut events, Duration::from_millis(1500)).await;
    assert!(
        !seen.iter().any(|e| matches!(e, SessionEvent::UserData(_))),
        "{seen:?}"
    );
    assert_eq!(me_calls(&mock), before + 1, "the hint re-read /me once");
    let me = session.me().unwrap();
    assert_eq!(me.name.as_deref(), Some("Alice A"));
    assert_eq!(me.username.as_deref(), Some("alice"));
    assert_eq!(me.roles, None);
    session.close().await;
}

/// A real change is fetched from `/me`; bursts share one request and
/// requests are at least `ME_REFRESH_INTERVAL` apart.
#[tokio::test]
async fn user_data_hints_refresh_me_rate_limited() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let before = me_calls(&mock);
    mock.state.lock().unwrap().name = "Alice B".into();
    for _ in 0..5 {
        mock.event(
            "stream-notify-user",
            &format!("{UID}/userData"),
            user_data(json!({"name": "ignored"})),
        );
    }
    let ev = expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
    let first = std::time::Instant::now();
    let SessionEvent::MeChanged(me, _) = ev else {
        unreachable!()
    };
    assert_eq!(me.name.as_deref(), Some("Alice B"));
    assert_eq!(session.me().unwrap().name.as_deref(), Some("Alice B"));
    assert_eq!(me_calls(&mock), before + 1, "one request for the burst");

    // The next hint waits for the interval.
    mock.state.lock().unwrap().name = "Alice C".into();
    mock.event(
        "stream-notify-user",
        &format!("{UID}/userData"),
        user_data(json!({})),
    );
    let ev = expect(&mut events, |e| matches!(e, SessionEvent::MeChanged(..))).await;
    assert!(
        first.elapsed() >= rocketchat::session::ME_REFRESH_INTERVAL - Duration::from_millis(400),
        "{:?}",
        first.elapsed()
    );
    assert!(matches!(ev, SessionEvent::MeChanged(me, _) if me.name.as_deref() == Some("Alice C")));
    assert_eq!(me_calls(&mock), before + 2);
    session.close().await;
}

/// A `/me` answered 401 after a hint (a deleted user's socket stays open)
/// asks for one resync. More hints while it is still refused re-read `/me`
/// but ask for no other within the interval, and a `/me` that answers again
/// is picked up at the next hint.
#[tokio::test]
async fn a_refused_me_asks_for_one_resync() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let before = me_calls(&mock);
    let hint = |change: Value| {
        mock.event(
            "stream-notify-user",
            &format!("{UID}/userData"),
            json!([change]),
        );
    };
    mock.state.lock().unwrap().me_refused = Some(NOT_LOGGED_IN);
    hint(json!({"id": UID, "type": "removed"}));
    let ev = expect(&mut events, is_resync).await;
    assert_eq!(
        ev,
        SessionEvent::Resync {
            reason: ResyncReason::TokenRefused,
            complete: true,
        }
    );
    assert_eq!(me_calls(&mock), before + 1);

    for n in 2..=3 {
        hint(json!({"id": UID, "type": "updated", "diff": {}}));
        tokio::time::timeout(WAIT, async {
            while me_calls(&mock) < before + n {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no re-read of /me");
    }
    let seen = collect_for(&mut events, Duration::from_millis(500)).await;
    assert!(!seen.iter().any(is_resync), "{seen:?}");

    {
        let mut st = mock.state.lock().unwrap();
        st.me_refused = None;
        st.name = "Alice B".into();
    }
    hint(json!({"id": UID, "type": "updated", "diff": {}}));
    let ev = expect(&mut events, |e| {
        is_resync(e) || matches!(e, SessionEvent::MeChanged(..))
    })
    .await;
    assert!(matches!(ev, SessionEvent::MeChanged(..)), "{ev:?}");
    session.close().await;
}

/// A 401 that is not Rocket.Chat's own (a proxy's page or JSON) says nothing
/// of the token: no resync, and `/me` is not asked again at once.
#[tokio::test]
async fn a_proxys_401_to_me_asks_for_no_resync() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let event = format!("{UID}/userData");
    for body in [
        "<html><h1>401 Authorization Required</h1></html>",
        "",
        r#"{"success":false,"error":"Unauthorized","message":"Unauthorized"}"#,
    ] {
        let before = me_calls(&mock);
        mock.state.lock().unwrap().me_refused = Some(body);
        mock.event("stream-notify-user", &event, user_data(json!({})));
        tokio::time::timeout(WAIT, async {
            while me_calls(&mock) == before {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no re-read of /me");
        let seen = collect_for(&mut events, Duration::from_millis(500)).await;
        assert!(!seen.iter().any(is_resync), "{body}: {seen:?}");
        assert_eq!(me_calls(&mock), before + 1, "{body}");
    }
    // The server's own answer still asks for one.
    mock.state.lock().unwrap().me_refused = Some(NOT_LOGGED_IN);
    mock.event("stream-notify-user", &event, user_data(json!({})));
    expect(&mut events, is_resync).await;
    session.close().await;
}

/// A 401 within the interval is not lost: without another hint `/me` is
/// asked again at its end, and a second resync follows; then nothing more is
/// asked while no hint comes.
#[tokio::test]
async fn a_me_refused_again_resyncs_at_the_end_of_the_interval() {
    let interval = Duration::from_secs(3);
    let mock = Mock::start().await;
    let opts = SessionOptions {
        token_refused_interval: interval,
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    expect(&mut events, |e| matches!(e, SessionEvent::Ready { .. })).await;
    let before = me_calls(&mock);
    mock.state.lock().unwrap().me_refused = Some(NOT_LOGGED_IN);
    let event = format!("{UID}/userData");
    // The session starts its interval after this, however late the events
    // are read here.
    let sent = std::time::Instant::now();
    mock.event("stream-notify-user", &event, user_data(json!({})));
    expect(&mut events, is_resync).await;
    mock.event("stream-notify-user", &event, user_data(json!({})));
    expect(&mut events, is_resync).await;
    assert!(sent.elapsed() >= interval, "{:?}", sent.elapsed());
    let asked = me_calls(&mock);
    assert!(asked > before + 1);
    let seen = collect_for(&mut events, interval + Duration::from_millis(500)).await;
    assert!(!seen.iter().any(is_resync), "{seen:?}");
    assert_eq!(me_calls(&mock), asked);
    session.close().await;
}

// ===== frames past the session's weight cap =====

/// `n` zeros, comma-separated: 2.2 million of them weigh more than the
/// default cap (`bound::ELEMENT_HARD_CAP`) in a 4.4 MB text.
fn zeros(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 * n);
    for i in 0..n {
        if i > 0 {
            out.push(b',');
        }
        out.push(b'0');
    }
    out
}

const HEAVY_ZEROS: usize = 2_200_000;
const SLOT: &str = "@@SLOT@@";

/// A fixture frame on `event` with the values at the given paths (keys from
/// its first object argument) replaced, one of them holding the placeholder
/// [`SLOT`]: the text before and after it.
fn split_fixture(name: &str, event: Option<&str>, edits: &[(&[&str], Value)]) -> (String, String) {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut v: Value = serde_json::from_str(&text).unwrap();
    if let Some(event) = event {
        v["fields"]["eventName"] = json!(event);
    }
    let args = v["fields"]["args"].as_array_mut().unwrap();
    let arg = args.iter_mut().find(|a| a.is_object()).unwrap();
    for (path, value) in edits {
        let mut at = &mut *arg;
        for key in *path {
            at = &mut at[*key];
        }
        *at = value.clone();
    }
    let text = v.to_string();
    let (a, b) = text.split_once(&format!("\"{SLOT}\"")).unwrap();
    (a.to_owned(), b.to_owned())
}

/// Sends a plain message `id` on `stream-room-messages` and returns every
/// event before it.
async fn until_marker(mock: &Mock, events: &mut SessionEvents, id: &str) -> Vec<SessionEvent> {
    mock.event(
        "stream-room-messages",
        "__my_messages__",
        json!([{"_id": id, "rid": "pub", "msg": "x"}, {"roomParticipant": true, "roomType": "c"}]),
    );
    tokio::time::timeout(WAIT, async {
        let mut seen = Vec::new();
        loop {
            match events.recv().await.expect("event stream ended") {
                SessionEvent::Message { message, .. } if message.id == id => return seen,
                e => seen.push(e),
            }
        }
    })
    .await
    .expect("timed out waiting for the marker")
}

/// Sends the frame `a` + `slot` + `b` and returns the events it gave (the
/// marker after it on the same connection, with no resync).
async fn events_of(
    mock: &Mock,
    events: &mut SessionEvents,
    (a, b): &(String, String),
    slot: &Arc<Vec<u8>>,
    marker: &str,
) -> Vec<SessionEvent> {
    mock.send_raw(a, Arc::clone(slot), b);
    let seen = until_marker(mock, events, marker).await;
    assert!(!seen.iter().any(is_resync), "{marker}");
    assert_eq!(mock.conn_count(), 1);
    seen
}

/// The room or inquiry of an event, with its last message.
fn room_or_inquiry(e: &SessionEvent) -> Option<(String, Option<RcMessage>)> {
    match e {
        SessionEvent::RoomChanged { room, .. } => {
            Some((format!("{room:?}"), room.last_message.as_deref().cloned()))
        }
        SessionEvent::Omnichannel(OmnichannelEvent::InquiryQueue { inquiry, .. }) => Some((
            format!("{inquiry:?}"),
            inquiry.last_message.as_deref().cloned(),
        )),
        _ => None,
    }
}

fn messages(seen: &[SessionEvent]) -> Vec<RcMessage> {
    seen.iter()
        .filter_map(|e| match e {
            SessionEvent::Message { message, .. } => Some((**message).clone()),
            _ => None,
        })
        .collect()
}

/// The core's `rustket_core::actions::edit_source` (out of this crate's
/// reach), for unencrypted messages.
fn edit_source(m: &RcMessage) -> &str {
    m.attachments
        .as_ref()
        .and_then(|a| a.first())
        .and_then(|a| a.description.as_deref())
        .unwrap_or(&m.msg)
}

/// What `edit_source` reads from the full message as sent: the first
/// attachment's description, otherwise `msg`.
fn edit_source_sent(msg: &Value) -> &str {
    msg["attachments"][0]["description"]
        .as_str()
        .or(msg["msg"].as_str())
        .unwrap()
}

/// A quote as the server builds one (`createQuoteAttachment`): the quoted
/// message's text, `md` and attachments copied.
fn quote_of(text: &str, md: Value, attachments: Value) -> Value {
    json!({"text": text, "md": md, "message_link": "https://chat.example/c/pub?msg=q",
        "author_name": "bob", "author_icon": "/avatar/bob", "attachments": attachments,
        "ts": "2026-01-01T00:00:00.000Z"})
}

/// A message whose `md` holds 2.2 million zeros (past the default cap)
/// arrives without its `md`, on `stream-room-messages` and as the last
/// message of a room or an inquiry; a message quoting it, or quoting one
/// heavy in its attachment's container or its `translations`, or quoting a
/// quote of it, arrives without the quote's copied part; a pin notice
/// without the pinned message's copied `content`; a message with a heavy
/// container beside its attachment's caption without that container. Each equals what the same frame gives with that
/// part `null`, the edit's source text is that of the full message, and the
/// events after it arrive on the same connection with no resync.
#[tokio::test]
async fn a_heavy_md_or_quoted_part_is_dropped_not_the_message() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let heavy =
        Arc::new(format!("[{}]", String::from_utf8(zeros(HEAVY_ZEROS)).unwrap()).into_bytes());
    let null = Arc::new(b"null".to_vec());
    let slot = json!(SLOT);
    let mut n = 0;
    let mut marker = || {
        n += 1;
        format!("marker{n}")
    };
    let msgs = "ddp/my_messages_new.json";
    let msg_key: &[&str] = &["msg"];
    let atts: &[&str] = &["attachments"];
    // A case: the parts of the frame with the heavy slot, and those of the
    // frame that gives what it must give with `null` in the slot.
    let own_md = vec![(msg_key, json!("")), (&["md"][..], slot.clone())];
    let quote = vec![(atts, json!([quote_of("big", slot.clone(), json!([]))]))];
    let quoted_file = |atts_of: Value| vec![(atts, json!([quote_of("file", json!([]), atts_of)]))];
    let quote_quote = vec![(
        atts,
        json!([quote_of(
            "outer",
            json!([]),
            json!([quote_of("big", slot.clone(), json!([]))])
        )]),
    )];
    let mut translated = quote_of("tr", json!([]), json!([]));
    translated["translations"] = json!({"en": slot});
    let translated = vec![(atts, json!([translated]))];
    let t_key: &[&str] = &["t"];
    let pin = vec![
        (msg_key, json!("")),
        (t_key, json!("message_pinned")),
        (
            atts,
            json!([{"text": "pinned", "author_name": "bob", "author_icon": "/avatar/bob",
                "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": slot},
                "ts": "2026-01-01T00:00:00.000Z"}]),
        ),
    ];
    let caption = vec![(
        atts,
        json!([{"type": "file", "title": "f.png", "description": "a caption", "x": slot}]),
    )];
    type Edits<'a> = Vec<(&'a [&'a str], Value)>;
    let quoted = quoted_file(json!([{"description": "d", "x": slot}]));
    let cases: Vec<(&str, Edits, Edits)> = vec![
        ("own md", own_md.clone(), own_md),
        ("quote", quote.clone(), quote),
        (
            "quote of one heavy in its attachment",
            quoted.clone(),
            quoted,
        ),
        ("quote of a quote", quote_quote.clone(), quote_quote),
        ("quote's translations", translated.clone(), translated),
        ("pin notice", pin.clone(), pin),
        ("caption", caption.clone(), caption),
    ];
    for (case, edits, want_edits) in cases {
        let frame = split_fixture(msgs, None, &edits);
        let want = split_fixture(msgs, None, &want_edits);
        let want = messages(&events_of(&mock, &mut events, &want, &null, &marker()).await);
        let got = messages(&events_of(&mock, &mut events, &frame, &heavy, &marker()).await);
        assert_eq!(got.len(), 1, "{case}");
        // An `md` past its own limit leaves the mark of a dropped tree.
        let mut unmarked = got.clone();
        if case == "own md" {
            assert!(std::mem::take(&mut unmarked[0].bounded.md_dropped));
        }
        // It is gone; the `null` of the other frame weighs as a value.
        unmarked[0].weight = want[0].weight;
        assert_eq!(format!("{unmarked:?}"), format!("{want:?}"), "{case}");
        let full: Value = serde_json::from_str(&format!(
            "{}{}{}",
            frame.0,
            String::from_utf8_lossy(&heavy),
            frame.1
        ))
        .unwrap();
        assert_eq!(
            edit_source(&got[0]),
            edit_source_sent(&full["fields"]["args"][0]),
            "{case}"
        );
        let m = &got[0];
        match case {
            "own md" => {
                assert!(m.md.is_none() && m.attachments.is_none(), "{case}");
                continue;
            }
            "pin notice" => {
                let a = &m.attachments.as_ref().unwrap()[0];
                assert_eq!(a.text.as_deref(), Some("pinned"));
                assert!(
                    a.content
                        .as_ref()
                        .is_some_and(|c| c["ciphertext"].is_null())
                );
                continue;
            }
            "caption" => {
                assert_eq!(edit_source(m), "a caption");
                continue;
            }
            _ => {}
        }
        assert_eq!(m.msg, "hello @cap-a-1794072787233", "{case}");
        let q = &m.attachments.as_ref().unwrap()[0];
        assert_eq!(q.author_name.as_deref(), Some("bob"), "{case}");
        assert!(
            q.message_link.as_deref().unwrap().ends_with("msg=q"),
            "{case}"
        );
        match case {
            "quote" => assert!(q.text.as_deref() == Some("big") && q.md.is_none()),
            "quote of a quote" => {
                assert_eq!(q.text.as_deref(), Some("outer"));
                let inner = &q.attachments.as_ref().unwrap()[0];
                assert!(inner.text.as_deref() == Some("big") && inner.md.is_none());
            }
            "quote's translations" => assert_eq!(q.text.as_deref(), Some("tr")),
            _ => {
                assert_eq!(q.text.as_deref(), Some("file"));
                let inner = &q.attachments.as_ref().unwrap()[0];
                assert_eq!(inner.description.as_deref(), Some("d"));
            }
        }
    }
    // Rooms and inquiries: a last message heavy in its `md` is kept without
    // it; one heavy in its own keys is absent.
    let event = format!("{UID}/rooms-changed");
    let cases = [
        ("ddp/rooms_changed_updated.json", Some(event.as_str())),
        ("omnichannel/ddp/inquiry_changed_queued.json", None),
    ];
    let lm: &[&str] = &["lastMessage"];
    let lm_md: &[&str] = &["lastMessage", "md"];
    let lm_own: &[&str] = &["lastMessage", "x"];
    for (name, ev) in cases {
        let sent = |edits: &[(&[&str], Value)]| split_fixture(name, ev, edits);
        let rooms = |seen: Vec<SessionEvent>| -> Vec<_> {
            seen.iter().filter_map(room_or_inquiry).collect()
        };
        let frame = sent(&[(lm_md, slot.clone())]);
        let want = rooms(events_of(&mock, &mut events, &frame, &null, &marker()).await);
        let got = rooms(events_of(&mock, &mut events, &frame, &heavy, &marker()).await);
        assert_eq!(want.len(), 1, "{name}");
        let kept = got[0].1.as_ref().expect("the last message is kept");
        // The dropped `md` weighs nothing, the `null` as a value.
        let weight = |m: &RcMessage| format!("weight: {} }}", m.weight);
        let as_null = weight(want[0].1.as_ref().unwrap());
        assert_eq!(
            got[0].0.replace(&weight(kept), &as_null),
            want[0].0,
            "{name}"
        );
        assert!(kept.md.is_none() && !kept.id.is_empty(), "{name}");
        let frame = sent(&[(lm, slot.clone())]);
        let want = rooms(events_of(&mock, &mut events, &frame, &null, &marker()).await);
        let frame = sent(&[(lm_own, slot.clone())]);
        let got = rooms(events_of(&mock, &mut events, &frame, &heavy, &marker()).await);
        assert_eq!(want.len(), 1, "{name}");
        assert_eq!(got, want, "{name}");
        assert!(got[0].1.is_none(), "{name}");
    }
    session.close().await;
}

/// A message heavy in its own top-level keys (its `content`, or a key no
/// reader uses, 16 MiB of zeros: the gate would drop the key and keep the
/// message) gives no event; the next event arrives, on the same connection,
/// with no resync.
#[tokio::test]
async fn a_message_heavy_outside_its_md_gives_no_event() {
    let mock = Mock::start().await;
    let (session, mut events) = start(&mock).await;
    let heavy =
        Arc::new(format!("[{}]", String::from_utf8(zeros(HEAVY_ZEROS)).unwrap()).into_bytes());
    let content: &[&str] = &["content"];
    let frame = split_fixture(
        "ddp/my_messages_new.json",
        None,
        &[(
            content,
            json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": SLOT}),
        )],
    );
    let seen = events_of(&mock, &mut events, &frame, &heavy, "after own").await;
    assert!(seen.is_empty(), "{seen:?}");
    let prefix = r#"{"msg":"changed","collection":"stream-room-messages","id":"id","fields":{"eventName":"__my_messages__","args":[{"_id":"dense","rid":"pub","msg":"x","pad":["#;
    let suffix = r#"]},{"roomParticipant":true,"roomType":"c"}]}}"#;
    let n = ((16 << 20) - prefix.len() - suffix.len()) / 2;
    let frame = (prefix.to_owned(), suffix.to_owned());
    let seen = events_of(&mock, &mut events, &frame, &Arc::new(zeros(n)), "after pad").await;
    assert!(seen.is_empty(), "{seen:?}");
    session.close().await;
}

/// A method result past `SessionOptions::max_frame_weight` fails at once
/// with `Error::Refused` (the call's own timeout is a minute); the session
/// goes on.
#[tokio::test]
async fn a_result_past_the_cap_is_refused() {
    let mock = Mock::start().await;
    mock.state.lock().unwrap().method =
        Box::new(|v| (v["method"] == "big").then(|| json!({"result": "x".repeat(100_000)})));
    let opts = SessionOptions {
        max_frame_weight: 64 << 10,
        call_timeout: Duration::from_secs(60),
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    expect(&mut events, |e| matches!(e, SessionEvent::Ready { .. })).await;
    let r = tokio::time::timeout(WAIT, session.call("big", vec![]))
        .await
        .expect("the call waited");
    assert!(matches!(r, Err(Error::Refused)), "{r:?}");
    let r = tokio::time::timeout(WAIT, session.call("small", vec![]))
        .await
        .unwrap();
    assert_eq!(r.unwrap(), Value::Null);
    assert_eq!(mock.conn_count(), 1);
    session.close().await;
}

/// The JSON text of a message quoting `n` messages of 4,990 ⚡ each, as the
/// server stores it (the design's legitimate maximum is 56 quotes), written
/// as text so that no freed tree is left for the probe's parse to reuse.
/// `escaped`: as the design counted it (17,084,873 B for 56 quotes): every ⚡
/// as `\u26a1` and a space after each `,` and `:`; the same value.
#[cfg(target_os = "linux")]
fn quotes_text(n: usize, escaped: bool) -> String {
    let (zap, c, k) = if escaped {
        ("\\u26a1", ", ", ": ")
    } else {
        ("⚡", ",", ":")
    };
    let plain = |s: &str| format!(r#"{{"type"{k}"PLAIN_TEXT"{c}"value"{k}"{s}"}}"#);
    let link = |i: usize| format!("http://localhost:3000/channel/x?msg=q{i}");
    let emoji = format!(r#"{{"type"{k}"EMOJI"{c}"value"{k}null{c}"unicode"{k}"{zap}"}}"#);
    let wall = vec![emoji; 5_000].join(c);
    let zap_md = format!(r#"[{{"type"{k}"PARAGRAPH"{c}"value"{k}[{wall}]}}]"#);
    let links: Vec<String> = (0..n)
        .map(|i| {
            format!(
                r#"{{"type"{k}"LINK"{c}"value"{k}{{"src"{k}{}{c}"label"{k}[{}]}}}}"#,
                plain(&link(i)),
                plain(" ")
            )
        })
        .collect();
    let text = zap.repeat(4_990);
    let atts: Vec<String> = (0..n)
        .map(|i| {
            format!(
                r#"{{"text"{k}"{text}"{c}"md"{k}{zap_md}{c}"message_link"{k}"{}"{c}"author_name"{k}"bob"{c}"author_icon"{k}"/avatar/bob"{c}"ts"{k}"2026-11-20T10:00:00.000Z"{c}"attachments"{k}[]}}"#,
                link(i)
            )
        })
        .collect();
    let msg: String = (0..n).map(|i| format!("[ ]({}) ", link(i))).collect();
    let date = format!(r#"{{"$date"{k}1794000000000}}"#);
    format!(
        r#"{{"_id"{k}"quotes"{c}"rid"{k}"pub"{c}"msg"{k}"{msg}"{c}"ts"{k}{date}{c}"u"{k}{{"_id"{k}"u2"{c}"username"{k}"bob"{c}"name"{k}"Bob"}}{c}"_updatedAt"{k}{date}{c}"md"{k}[{{"type"{k}"PARAGRAPH"{c}"value"{k}[{}]}}]{c}"attachments"{k}[{}]}}"#,
        links.join(c),
        atts.join(c)
    )
}

/// Resident memory now and its peak since the last reset, in bytes (Linux).
#[cfg(target_os = "linux")]
fn rss() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap()
            * 1024
    };
    (kb("VmRSS:"), kb("VmHWM:"))
}

/// The elements of a node-dense array, `n` of `shape`, comma-separated.
#[cfg(target_os = "linux")]
fn dense(shape: &str, n: usize) -> Vec<u8> {
    let mix = ["0", "[0]", r#"{"":0}"#, "[]", "{}", r#""""#, "null"];
    let one = match shape {
        "zero" => "0",
        "null" => "null",
        "arr" => "[]",
        "obj" => "{}",
        "str" => r#""""#,
        "arr0" => "[0]",
        "obj0" => r#"{"":0}"#,
        "mix" => "",
        // Small containers under keys inside `attachments` (each weighed
        // apart): one per entry, eight nested, and a deep and wide mix.
        "att1" => r#"{"a":{"":0}}"#,
        "att8" => r#"{"a":{"a":{"a":{"a":{"a":{"a":{"a":{"a":{"":0}}}}}}}}}"#,
        "attmix" => r#"{"a":[{"b":{"":0}},{"c":{}}],"d":{"e":[0],"f":{"g":{"":0}}}}"#,
        _ => panic!("unknown shape {shape}"),
    };
    let mut out = Vec::new();
    for i in 0..n {
        if i > 0 {
            out.push(b',');
        }
        let e = if one.is_empty() {
            mix[i % mix.len()]
        } else {
            one
        };
        out.extend_from_slice(e.as_bytes());
    }
    out
}

/// Probe (ignored; release build, under the memory cap, one case per
/// process): the peak resident memory over one DDP frame handled end to end
/// (the driver's parse and routing, then the session's decode with the
/// borrowed gate, or the method call's caller), over the resident memory
/// before it. The frame is built before and written raw by the mock. The case
/// comes from `BB4_FRAME` (the frame cap from `BW_CAP`, `max` for none):
/// `quotes` (the 56-quote message on
/// `stream-room-messages`, as the server sends it), `quotes-esc` (the same
/// message as the design counted it, see [`quotes_text`]), or
/// `<result|changed|ping|room|att>:<shape>:<MiB>` (a frame of that size
/// whose `result`, `args`, unread key `x` of a `ping`, a room's
/// `lastMessage.md`, or a message's `attachments` is an array of `shape`,
/// see [`dense`]). `BW_COUNT`: that many copies of the frame at once.
#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore]
async fn probe_frame_memory() {
    let case = std::env::var("BB4_FRAME").unwrap_or_else(|_| "quotes".into());
    let parts: Vec<&str> = case.split(':').collect();
    let mock = Mock::start().await;
    // `BW_CAP`: the frame cap (`max`: none, the whole frame is built).
    let cap = match std::env::var("BW_CAP").as_deref() {
        Ok("max") => u64::MAX,
        Ok(n) => n.parse().unwrap(),
        Err(_) => SessionOptions::default().max_frame_weight,
    };
    let opts = SessionOptions {
        max_message_size: 32 << 20,
        max_frame_weight: cap,
        ..options()
    };
    let (session, mut events) = start_with(&mock, opts).await.unwrap();
    expect(&mut events, |e| matches!(e, SessionEvent::Ready { .. })).await;
    let changed = r#"{"msg":"changed","collection":"stream-room-messages","id":"id","fields":{"eventName":"__my_messages__","args":["#;
    let (prefix, body, suffix, kind) = if parts[0].starts_with("quotes") {
        let mut inner = quotes_text(56, parts[0] == "quotes-esc");
        inner.push_str(r#",{"roomParticipant":true,"roomType":"c"}"#);
        (
            changed.to_owned(),
            Arc::new(inner.into_bytes()),
            "]}}".to_owned(),
            "changed",
        )
    } else {
        let size = (parts[2].parse::<f64>().unwrap() * f64::from(1 << 20)) as usize;
        let (prefix, suffix) = match parts[0] {
            // `{"msg":"result","id":"N","result":[` with an id of a few digits.
            "result" => (
                r#"{"msg":"result","id":"123","result":["#.to_owned(),
                "]}".to_owned(),
            ),
            // A key no message reads.
            "ping" => (r#"{"msg":"ping","x":["#.to_owned(), "]}".to_owned()),
            // A message whose attachments are the array.
            "att" => (
                format!(
                    r#"{changed}{{"_id":"M","rid":"pub","msg":"","u":{{"_id":"u","username":"u"}},"attachments":["#
                ),
                r#"]},{"roomParticipant":true,"roomType":"c"}]}}"#.to_owned(),
            ),
            // A room whose last message holds the array.
            "room" => (
                format!(
                    r#"{{"msg":"changed","collection":"stream-notify-user","id":"id","fields":{{"eventName":"{UID}/rooms-changed","args":["updated",{{"_id":"R","t":"c","name":"r","lastMessage":{{"_id":"L","rid":"R","msg":"","md":["#
                ),
                r#"]}}]}}"#.to_owned(),
            ),
            _ => (changed.to_owned(), "]}}".to_owned()),
        };
        let one = dense(parts[1], 1).len() + 1;
        let n = (size - prefix.len() - suffix.len() + 1) / one;
        let mut body = dense(parts[1], n);
        while prefix.len() + body.len() + suffix.len() > size {
            let cut = body.iter().rposition(|b| *b == b',').unwrap();
            body.truncate(cut);
        }
        (prefix, Arc::new(body), suffix, parts[0])
    };
    let frame_len = prefix.len() + body.len() + suffix.len();
    if kind == "result" {
        mock.state.lock().unwrap().raw_result = Some(Arc::clone(&body));
    }
    // Resets the peak to the current resident memory.
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let (base, _) = rss();
    let start = std::time::Instant::now();
    let what = if kind == "result" {
        match session.call("bb4probe", vec![]).await {
            Ok(v) => format!("result of {} values", v.as_array().unwrap().len()),
            Err(e) => format!("result {e:?}"),
        }
    } else {
        let count = std::env::var("BW_COUNT").map_or(1, |n| n.parse().unwrap());
        for _ in 0..count {
            mock.send_raw(&prefix, Arc::clone(&body), &suffix);
        }
        mock.event(
            "stream-room-messages",
            "__my_messages__",
            json!([{"_id": "marker", "rid": "pub", "msg": "x"}, {"roomParticipant": true, "roomType": "c"}]),
        );
        let mut seen = Vec::new();
        loop {
            match expect(&mut events, |e| {
                matches!(
                    e,
                    SessionEvent::Message { .. } | SessionEvent::RoomChanged { .. }
                )
            })
            .await
            {
                SessionEvent::Message { message, .. } => {
                    seen.push(message.id.clone());
                    if message.id == "marker" {
                        break;
                    }
                }
                SessionEvent::RoomChanged { room, .. } => seen.push(format!(
                    "room {} last message {}",
                    room.id,
                    room.last_message.is_some()
                )),
                _ => unreachable!(),
            }
        }
        format!("events {seen:?}")
    };
    let took = start.elapsed();
    let (now, peak) = rss();
    println!(
        "PROBE frame {case}: frame {frame_len} B, base {base} B, peak {peak} B, \
         transient {} B, after {} B, {took:?}, {what}",
        peak.saturating_sub(base),
        now.saturating_sub(base)
    );
    session.close().await;
}
