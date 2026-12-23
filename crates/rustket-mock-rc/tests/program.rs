//! The program from outside, as the Swift tests use it: started with
//! `--url-file`, spoken to over HTTP and a WebSocket, killed at the end. The
//! scenes of the sign-in go through the facade that the apps use.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustket_ffi::{
    Account, AccountConfirmation, AccountPhase, AuthRejection, BrowserCompletion, Connection,
    Encryption, ErrorKind, FfiError, HostDirs, LinkOutcome, LoginOptions, LoginOutcome, Rustket,
    SignedOutReason, SyncStatus, TwoFactorMethod, TwoFactorPrompt,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, WebSocket, client};

#[cfg(target_os = "linux")]
mod chrome;
mod push;
mod rooms;

const WAIT: Duration = Duration::from_secs(20);
/// Key generation and PBKDF2 run unoptimised in the test build: how long
/// they take differs with the machine, and from one key to the next.
const KEYS_WAIT: Duration = Duration::from_secs(120);

/// A running program and its control server's address.
struct Program {
    child: Child,
    dir: PathBuf,
    url: String,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Program {
    fn start() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rustket-mock-rc-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("url");
        // A leftover of an earlier run is replaced.
        std::fs::write(&file, "old").unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_rustket-mock-rc"))
            .arg("--url-file")
            .arg(&file)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut program = Self {
            child,
            dir,
            url: String::new(),
        };
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), line);
        assert_eq!(
            std::fs::read_dir(&program.dir).unwrap().count(),
            1,
            "no other file stays beside it"
        );
        program.url = line.trim_end().to_owned();
        assert!(program.url.starts_with("http://127.0.0.1:"), "{line:?}");
        program
    }

    fn call(&self, method: &str, path: &str) -> (u16, Value) {
        let (status, body) = http(&self.url, method, path, &[], "").unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn ok(&self, method: &str, path: &str) -> Value {
        let (status, body) = self.call(method, path);
        assert_eq!(status, 200, "{method} {path}: {body}");
        body
    }

    /// A new server's id and address.
    fn server(&self, scene: &str) -> (u64, String) {
        let s = self.ok("POST", &format!("/__mock/start?scene={scene}"));
        (s["id"].as_u64().unwrap(), s["url"].as_str().unwrap().into())
    }

    fn wait_sockets(&self, id: u64, expected: &Value) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = self.ok("GET", &format!("/__mock/sockets?id={id}"));
            if now == *expected {
                return;
            }
            assert!(Instant::now() < deadline, "{now}, not {expected}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// One request; `None` when the server drops the connection unanswered.
fn http(
    url: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Option<(u16, String)> {
    let (head, body) = exchange(url, method, path, headers, body)?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, body))
}

/// The head and the body of the answer to one request.
fn exchange(
    url: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Option<(String, String)> {
    let host = url.strip_prefix("http://").unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nhost: {host}\r\ncontent-length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    s.write_all(format!("{head}\r\n{body}").as_bytes()).ok()?;
    let mut answer = String::new();
    match s.read_to_string(&mut answer) {
        Ok(_) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            // Without the path: it can hold a token.
            panic!("no answer to a {method}")
        }
        Err(_) => return None,
    }
    let (head, body) = answer.split_once("\r\n\r\n")?;
    Some((head.to_owned(), body.to_owned()))
}

/// Signs in with any password: the headers of the calls that follow.
fn sign_in(url: &str) -> (u16, [(&'static str, String); 2]) {
    let body = r#"{"user":"any","password":"any"}"#;
    let (status, body) = http(url, "POST", "/api/v1/login", &[], body).unwrap();
    let v: Value = serde_json::from_str(&body).unwrap();
    let field = |name: &str| v["data"][name].as_str().unwrap_or_default().to_owned();
    let headers = [
        ("x-user-id", field("userId")),
        ("x-auth-token", field("authToken")),
    ];
    (status, headers)
}

fn get(url: &str, path: &str, who: &[(&'static str, String); 2]) -> (u16, Value) {
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let (status, body) = http(url, "GET", path, &headers, "").unwrap();
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

/// Signs in and gives `rooms.get` and `subscriptions.get`.
fn lists(url: &str) -> (Vec<Value>, Vec<Value>) {
    let (status, who) = sign_in(url);
    assert_eq!(status, 200);
    let list = |path| {
        let (status, body) = get(url, path, &who);
        assert_eq!((status, &body["success"]), (200, &json!(true)), "{path}");
        body["update"].as_array().unwrap().clone()
    };
    (list("/api/v1/rooms.get"), list("/api/v1/subscriptions.get"))
}

type Ddp = WebSocket<TcpStream>;

fn open_ddp(url: &str) -> Ddp {
    let host = url.strip_prefix("http://").unwrap();
    let s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let (mut ws, _) = client(format!("ws://{host}/websocket"), s).unwrap();
    // The greeting.
    ws.read().unwrap();
    ws
}

fn ask(ws: &mut Ddp, frame: &Value) -> Value {
    ws.send(Message::text(frame.to_string())).unwrap();
    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
}

fn resume(ws: &mut Ddp, token: &str) -> Value {
    let frame = json!({"msg": "method", "id": "1", "method": "login",
                       "params": [{"resume": token}]});
    ask(ws, &frame)
}

#[test]
fn the_control_server_is_no_rocket_chat() {
    let p = Program::start();
    assert_eq!(p.call("GET", "/api/info").0, 404);
    let (_, url) = p.server("fixtures");
    assert_eq!(http(&url, "GET", "/api/info", &[], "").unwrap().0, 200);
}

#[test]
fn unknown_scenes_ids_and_values_are_refused() {
    let p = Program::start();
    for path in ["/__mock/start?scene=nope", "/__mock/start"] {
        let (status, body) = p.call("POST", path);
        assert_eq!(status, 400, "{path}");
        assert_eq!(
            body["scenes"],
            json!([
                "fixtures",
                "demo",
                "empty",
                "wrong-password",
                "sign-in",
                "rooms",
                "many-rooms",
                "reading",
                "many-messages",
                "two-factor-app",
                "two-factor-mail",
                "two-factor-mail-old",
                "two-factor-mail-expired",
                "two-factor-password",
                "new-keys",
                "services",
                "services-modern",
                "services-only"
            ])
        );
    }
    let (id, url) = p.server("fixtures");
    for (method, name) in [
        ("GET", "requests"),
        ("GET", "sockets"),
        ("GET", "reads"),
        ("GET", "sent"),
        ("POST", "echo"),
        ("POST", "port"),
        ("POST", "setting"),
        ("POST", "kill"),
        ("POST", "refuse"),
        ("POST", "revoke"),
        ("POST", "force-logout"),
        ("POST", "answer"),
        ("POST", "rooms"),
        ("POST", "presence"),
        ("POST", "avatar"),
        ("GET", "pushTokens"),
        ("POST", "pushServer"),
        ("POST", "push"),
    ] {
        for query in [
            "?id=2&on=true",
            "?id=0&on=true",
            "?id=x&on=true",
            "?on=true",
            "",
        ] {
            let path = format!("/__mock/{name}{query}");
            assert_eq!(p.call(method, &path).0, 404, "{path}");
        }
    }
    for query in [format!("?id={id}"), format!("?id={id}&on=1")] {
        assert_eq!(p.call("POST", &format!("/__mock/refuse{query}")).0, 400);
    }
    for query in [
        "",
        "&on=login",
        "&how=cut",
        "&on=team&how=cut",
        "&on=login&how=late",
        "&on=history&how=not-found",
    ] {
        let path = format!("/__mock/answer?id={id}{query}");
        assert_eq!(p.call("POST", &path).0, 400, "{path}");
    }
    // None of it reached the server that exists.
    assert_eq!(sign_in(&url).0, 200);
}

#[test]
fn requests_are_listed_in_order_without_headers_and_bodies() {
    let p = Program::start();
    let (id, url) = p.server("fixtures");
    let (_, who) = sign_in(&url);
    get(&url, "/api/v1/rooms.get?updatedSince=1&x=a%20b", &who);
    get(&url, "/nowhere", &who);
    assert_eq!(
        p.ok("GET", &format!("/__mock/requests?id={id}")),
        json!([
            {"method": "POST", "path": "/api/v1/login", "query": ""},
            {"method": "GET", "path": "/api/v1/rooms.get", "query": "updatedSince=1&x=a%20b"},
            {"method": "GET", "path": "/nowhere", "query": ""},
        ])
    );
}

#[test]
fn sockets_are_counted_and_killed() {
    let p = Program::start();
    let (id, url) = p.server("fixtures");
    p.wait_sockets(id, &json!({"opened": 0, "live": 0}));
    let mut ws = open_ddp(&url);
    p.wait_sockets(id, &json!({"opened": 1, "live": 1}));
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    assert!(ws.read().is_err(), "the socket was dropped");
    p.wait_sockets(id, &json!({"opened": 1, "live": 0}));
    let _second = open_ddp(&url);
    p.wait_sockets(id, &json!({"opened": 2, "live": 1}));
}

#[test]
fn a_refusing_server_drops_new_connections_and_keeps_live_sockets() {
    let p = Program::start();
    let (id, url) = p.server("fixtures");
    let mut ws = open_ddp(&url);
    p.ok("POST", &format!("/__mock/refuse?id={id}&on=true"));
    assert_eq!(http(&url, "GET", "/api/info", &[], ""), None);
    let pong = ask(&mut ws, &json!({"msg": "ping", "id": "p"}));
    assert_eq!(pong, json!({"msg": "pong", "id": "p"}));
    p.ok("POST", &format!("/__mock/refuse?id={id}&on=false"));
    assert_eq!(http(&url, "GET", "/api/info", &[], "").unwrap().0, 200);
}

#[test]
fn a_revoked_token_is_refused_and_the_live_socket_stays() {
    let p = Program::start();
    let (id, url) = p.server("fixtures");
    let (_, who) = sign_in(&url);
    let token = &who[1].1;
    let mut ws = open_ddp(&url);
    assert_eq!(resume(&mut ws, token)["result"]["id"], json!(who[0].1));
    assert_eq!(get(&url, "/api/v1/me", &who).0, 200);

    p.ok("POST", &format!("/__mock/revoke?id={id}"));
    assert_eq!(get(&url, "/api/v1/me", &who).0, 401);
    p.wait_sockets(id, &json!({"opened": 1, "live": 1}));
    ask(&mut ws, &json!({"msg": "ping"}));
    let mut again = open_ddp(&url);
    assert_eq!(resume(&mut again, token)["error"]["error"], 403);
}

#[test]
fn two_servers_do_not_share_anything() {
    let p = Program::start();
    let (one, one_url) = p.server("fixtures");
    let (two, two_url) = p.server("empty");
    assert_ne!(one, two);
    assert_ne!(one_url, two_url);
    let _ws = open_ddp(&one_url);
    let (_, who) = sign_in(&two_url);
    p.ok("POST", &format!("/__mock/revoke?id={one}"));
    p.ok("POST", &format!("/__mock/refuse?id={one}&on=true"));

    assert_eq!(get(&two_url, "/api/v1/me", &who).0, 200);
    p.wait_sockets(one, &json!({"opened": 1, "live": 1}));
    p.wait_sockets(two, &json!({"opened": 0, "live": 0}));
    assert_eq!(
        p.ok("GET", &format!("/__mock/requests?id={one}")),
        json!([])
    );
    let paths = p.ok("GET", &format!("/__mock/requests?id={two}"));
    assert_eq!(paths.as_array().unwrap().len(), 2);
}

/// The browser of a simulator keeps its sessions, and a port can come again.
#[test]
fn a_server_refuses_the_credentials_of_another() {
    let p = Program::start();
    // The same steps on each server.
    let made = |scene: &str| {
        let started = p.ok("POST", &format!("/__mock/start?scene={scene}"));
        let url = started["url"].as_str().unwrap().to_owned();
        let user = started["user"].as_str().unwrap().to_owned();
        let mut tokens = vec![started["token"].as_str().unwrap().to_owned()];
        let (_, page) = http(&url, "GET", "/home?loginClient=desktop", &[], "").unwrap();
        tokens.extend(between(&page, "\"token\":\"", "\"").map(str::to_owned));
        tokens.push(sign_in(&url).1[1].1.clone());
        let who = tokens.into_iter();
        let who = who.map(|t| [("x-user-id", user.clone()), ("x-auth-token", t)]);
        (url, who.collect::<Vec<_>>())
    };
    for scene in ["sign-in", "services", "services-modern"] {
        let (one, two) = (made(scene), made(scene));
        assert_eq!(one.1.len(), if scene == "sign-in" { 2 } else { 3 });
        for ((url, own), (_, other)) in [(&one, &two), (&two, &one)] {
            let status = |who| get(url, "/api/v1/me", who).0;
            assert!(own.iter().all(|who| status(who) == 200), "{scene}");
            assert!(other.iter().all(|who| status(who) == 401), "{scene}");
        }
    }

    // Nor the token of the scenes without one of their own.
    let mut known = sign_in(&p.server("fixtures").1).1;
    let (_, url) = p.server("sign-in");
    let own = sign_in(&url).1;
    known[0].1.clone_from(&own[0].1);
    assert_eq!(get(&url, "/api/v1/me", &own).0, 200);
    assert_eq!(get(&url, "/api/v1/me", &known).0, 401);

    // What a page gives a login, here the token of a SAML link.
    let saml = |url: &str| {
        let path = "/_saml/validate/demo-saml?SAMLResponse=ok&loginClient=desktop";
        let (head, _) = exchange(url, "GET", path, &[], "").unwrap();
        let token = between(&head, "saml_idp_credentialToken=", "&").unwrap();
        json!({"saml": true, "credentialToken": token}).to_string()
    };
    let login = |url: &str, body: &str| http(url, "POST", "/api/v1/login", &[], body).unwrap().0;
    let (one, two) = (p.server("services-modern").1, p.server("services-modern").1);
    let (of_one, of_two) = (saml(&one), saml(&two));
    assert_eq!((login(&two, &of_one), login(&one, &of_two)), (401, 401));
    assert_eq!((login(&one, &of_one), login(&two, &of_two)), (200, 200));
}

#[test]
fn the_plain_scenes() {
    let p = Program::start();
    let (rooms, subs) = lists(&p.server("fixtures").1);
    assert!(subs.iter().any(|s| s["name"] == "dev-public"));
    assert!(!rooms.is_empty());
    assert_eq!(lists(&p.server("empty").1), (vec![], vec![]));

    let (_, url) = p.server("wrong-password");
    assert_eq!(sign_in(&url).0, 401);
    assert_eq!(sign_in(&url).0, 200);
}

#[test]
fn the_demo_is_mayas_invented_workspace() {
    let p = Program::start();
    let (_, url) = p.server("demo");
    let (_, who) = sign_in(&url);
    let (_, me) = get(&url, "/api/v1/me", &who);
    assert_eq!(
        (&me["_id"], &me["username"]),
        (&json!(who[0].1), &json!("maya"))
    );
    let (_, site) = get(&url, "/api/v1/settings.public?_id=Site_Name", &who);
    assert_eq!(site["settings"][0]["value"], "Rustket Demo");
    // Off, not missing: a missing one reads as settings not loaded.
    let (_, e2e) = get(&url, "/api/v1/settings.public?_id=E2E_Enable", &who);
    assert_eq!(e2e["settings"][0]["value"], json!(false));
    let (_, oauth) = get(&url, "/api/v1/settings.oauth", &who);
    assert_eq!(oauth["services"], json!([]));

    let (rooms, subs) = lists(&url);
    let names = |pred: &dyn Fn(&Value) -> bool| -> Vec<String> {
        let hits = subs.iter().filter(|s| pred(s));
        hits.map(|s| s["fname"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        names(&|_| true),
        [
            "engineering",
            "design",
            "releases",
            "random",
            "platform-team",
            "Priya Raman",
            "Leo Fischer"
        ]
    );
    assert_eq!(names(&|s| s["f"] == true), ["engineering"]);
    assert_eq!(
        names(&|s| s["alert"] == true && s["unread"] == 0),
        ["design"]
    );
    assert_eq!(names(&|s| s["userMentions"] == 1), ["releases"]);
    assert_eq!(names(&|s| s["disableNotifications"] == true), ["random"]);
    assert_eq!(names(&|s| s["encrypted"] == true), ["platform-team"]);

    // Every subscription has its room, and a room shows only its own message.
    for (room, sub) in rooms.iter().zip(&subs) {
        assert_eq!((&room["_id"], &room["t"]), (&sub["rid"], &sub["t"]));
        let rid = room["_id"].as_str().unwrap();
        let (_, history) = get(&url, &format!("/api/v1/rooms.history?roomId={rid}"), &who);
        assert_eq!(history["messages"], json!([room["lastMessage"]]));
    }
    assert_eq!(rooms.len(), subs.len());

    let sent = json!({"message": {"_id": "m1", "rid": "demo-design", "msg": "On it"}});
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let path = "/api/v1/chat.sendMessage";
    let (status, answer) = http(&url, "POST", path, &headers, &sent.to_string()).unwrap();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    let m = &answer["message"];
    assert_eq!((status, &m["u"]["username"]), (200, &json!("maya")));
    for field in ["_id", "rid", "msg"] {
        assert_eq!(m[field], sent["message"][field], "{field}");
    }
    // The next one is later, so that the two keep their order.
    let next = json!({"message": {"_id": "m2", "rid": "demo-design", "msg": "On it"}});
    let (_, next) = http(&url, "POST", path, &headers, &next.to_string()).unwrap();
    let next: Value = serde_json::from_str(&next).unwrap();
    assert_eq!(m["ts"], "2026-12-21T10:00:00.000Z");
    assert_eq!(next["message"]["ts"], "2026-12-21T10:00:01.000Z");

    // Nobody of the dev server is in what the pictures show.
    let shown = json!([me, rooms, subs, answer]).to_string();
    for name in ["alice", "Alice", "bob", "admin", "localhost"] {
        assert!(!shown.contains(name), "{name}");
    }
}

#[test]
fn wrong_arguments_end_the_program() {
    for args in [&["--url-file"][..], &["--port", "1"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_rustket-mock-rc"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

/// The app's side of one server: the facade with a workspace added.
struct App {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    /// Goes last: the facade writes into it.
    dir: Folder,
}

struct Folder(PathBuf);

impl Drop for Folder {
    /// Windows deletes no open file, and the offline cache closes a moment
    /// after its `Rustket` is gone.
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::remove_dir_all(&self.0).is_err()
            && self.0.exists()
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for App {
    /// Once `suspend` returned, nothing opens or writes an offline cache:
    /// nothing makes the folder again.
    fn drop(&mut self) {
        let rk = self.rk.clone();
        let suspended = std::thread::spawn(move || futures::executor::block_on(rk.suspend()));
        let _ = suspended.join();
    }
}

/// Polls `fut` on a plain thread, as an app does; fails when it takes longer
/// than [`WAIT`].
fn on_app<F>(fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    join(std::thread::spawn(move || futures::executor::block_on(fut)))
}

fn join<T>(thread: std::thread::JoinHandle<T>) -> T {
    wait("the answer of a call", || thread.is_finished());
    thread.join().unwrap()
}

fn wait(what: &str, cond: impl Fn() -> bool) {
    wait_within(WAIT, what, cond);
}

fn wait_within(limit: Duration, what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + limit;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The facade's client would ask a proxy of the environment for 127.0.0.1.
fn proxied() -> bool {
    let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.trim().is_empty());
    let names = ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"];
    let no_proxy = ["NO_PROXY", "no_proxy"]
        .iter()
        .any(|n| std::env::var(n).is_ok_and(|v| v.contains("127.0.0.1") || v.trim() == "*"));
    let proxied = names.into_iter().any(set) && !no_proxy;
    if proxied {
        eprintln!("skipped: a proxy is set in the environment");
    }
    proxied
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

impl App {
    fn new(url: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("rustket-mock-rc-app-{}-{n}", std::process::id());
        let dir = Folder(std::env::temp_dir().join(name));
        let sub = |name: &str| {
            let path = dir.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path.to_string_lossy().into_owned()
        };
        let dirs = HostDirs {
            config_dir: sub("config"),
            data_dir: sub("data"),
            cache_dir: sub("cache"),
        };
        let rk = Rustket::with_memory_secrets(dirs).unwrap();
        let (r, url) = (rk.clone(), url.to_owned());
        let candidate = on_app(async move {
            r.start().await.unwrap();
            r.probe_server(url).await.unwrap()
        });
        let account = rk.add_server(candidate).unwrap();
        Self { rk, account, dir }
    }

    fn login(&self, password: &str) -> Result<LoginOutcome, FfiError> {
        let (a, password) = (self.account.clone(), password.to_owned());
        on_app(async move { a.login_password("anybody".into(), password).await })
    }

    /// Signs in up to the second factor.
    fn challenge(&self) -> TwoFactorPrompt {
        match self.login("any") {
            Ok(LoginOutcome::TwoFactorRequired { prompt }) => prompt,
            other => panic!("no second factor: {other:?}"),
        }
    }

    fn code(&self, code: &str) -> Result<LoginOutcome, FfiError> {
        let (a, code) = (self.account.clone(), code.to_owned());
        on_app(async move { a.submit_two_factor_code(code).await })
    }

    fn new_mail(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        on_app(async move { a.resend_email_code().await })
    }

    fn options(&self) -> Result<LoginOptions, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.reload_login_options().await })
    }

    fn logout(&self) {
        let a = self.account.clone();
        on_app(async move { a.logout(false).await }).unwrap();
    }

    fn unsaved_password(&self) -> bool {
        let a = self.account.clone();
        on_app(async move { a.encryption_pending_passphrase().await }).unwrap()
    }

    fn link(&self, link: String) -> Result<LinkOutcome, FfiError> {
        let rk = self.rk.clone();
        on_app(async move { rk.handle_url(link).await })
    }

    fn prompt(&self) -> Option<TwoFactorPrompt> {
        self.account.state().login?.two_factor
    }

    fn wait_online(&self) {
        wait("the session", || {
            let s = self.account.state();
            s.phase == AccountPhase::SignedIn
                && s.connection == Connection::Online
                && s.sync == SyncStatus::Idle
        });
        let me = self.account.state().me.unwrap();
        assert_eq!(me.username.as_deref(), Some("maya"));
    }

    fn wait_signed_out(&self, reason: SignedOutReason) {
        let reason = Some(reason);
        wait("the end of the session", || {
            self.account.state().phase == AccountPhase::SignedOut { reason }
        });
    }
}

const REFUSED: Result<LoginOutcome, FfiError> = Err(FfiError::Unauthorized {
    rejection: AuthRejection::InvalidCredentials,
});
const TOO_MANY: Result<LoginOutcome, FfiError> = Err(FfiError::Unauthorized {
    rejection: AuthRejection::TwoFactorAttemptsExceeded,
});
const INVALID: Result<LoginOutcome, FfiError> = Err(FfiError::TwoFactorInvalid);
const SIGNED_IN: Result<LoginOutcome, FfiError> = Ok(LoginOutcome::SignedIn);

/// A mailed code's prompt.
fn mail(code_sent: bool, expires_at_ms: Option<i64>) -> TwoFactorPrompt {
    TwoFactorPrompt {
        method: TwoFactorMethod::Email,
        available: vec![TwoFactorMethod::Email],
        email_or_username: Some("maya".into()),
        code_sent,
        expires_at_ms,
    }
}

#[test]
fn every_sign_in_scene_offers_the_form_alone_and_refuses_the_wrong_password() {
    if proxied() {
        return;
    }
    let p = Program::start();
    for scene in [
        "sign-in",
        "rooms",
        "many-rooms",
        "two-factor-app",
        "two-factor-mail",
        "two-factor-mail-old",
        "two-factor-mail-expired",
        "two-factor-password",
        "new-keys",
    ] {
        let (_, url) = p.server(scene);
        let app = App::new(&url);
        let form = LoginOptions {
            form: true,
            ldap: false,
            services: vec![],
        };
        assert_eq!(app.options(), Ok(form), "{scene}");
        let screen = app.account.state().login.unwrap();
        assert_eq!(screen.site_name, "Rustket Demo", "{scene}");
        for _ in 0..2 {
            assert_eq!(app.login("wrong"), REFUSED, "{scene}");
        }
        assert_eq!(app.prompt(), None, "{scene}");
    }
}

#[test]
fn sign_in_and_out() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let app = App::new(&url);
    // Twice: the second sign-in gets a token of its own.
    for _ in 0..2 {
        assert_eq!(app.login("any"), SIGNED_IN);
        app.wait_online();
        assert!(!app.unsaved_password());
        app.logout();
        assert_eq!(
            app.account.state().phase,
            AccountPhase::SignedOut { reason: None }
        );
    }
    let requests = p.ok("GET", &format!("/__mock/requests?id={id}"));
    let logouts = requests.as_array().unwrap().iter();
    let logouts = logouts.filter(|r| r["path"] == "/api/v1/logout");
    assert_eq!(logouts.count(), 2);
}

#[test]
fn a_logout_revokes_its_own_token_only() {
    let p = Program::start();
    let (_, url) = p.server("demo");
    let (one, two) = (sign_in(&url).1, sign_in(&url).1);
    assert!(one[1].1 != two[1].1, "two logins, two tokens");
    let headers = [(one[0].0, one[0].1.as_str()), (one[1].0, one[1].1.as_str())];
    let (status, _) = http(&url, "POST", "/api/v1/logout", &headers, "").unwrap();
    assert_eq!(status, 200);
    assert_eq!(get(&url, "/api/v1/me", &one).0, 401);
    assert_eq!(get(&url, "/api/v1/me", &two).0, 200);
    let mut ws = open_ddp(&url);
    assert_eq!(resume(&mut ws, &one[1].1)["error"]["error"], 403);
    assert_eq!(resume(&mut ws, &two[1].1)["result"]["id"], json!(two[0].1));
}

#[test]
fn a_code_of_the_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-app").1);
    for right in ["123456", "ABCD-1234"] {
        let prompt = app.challenge();
        assert_eq!(
            prompt,
            TwoFactorPrompt {
                method: TwoFactorMethod::Totp,
                available: vec![TwoFactorMethod::Totp],
                email_or_username: Some("anybody".into()),
                code_sent: false,
                expires_at_ms: None,
            }
        );
        // No limit, unlike a mailed code.
        for _ in 0..6 {
            assert_eq!(app.code("654321"), INVALID);
        }
        assert_eq!(app.prompt(), Some(prompt));
        assert_eq!(app.code(right), SIGNED_IN);
        app.wait_online();
        app.logout();
    }
}

#[test]
fn a_mailed_code_is_refused_five_times_and_then_needs_a_new_mail() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-mail").1);
    let before = now_ms();
    // The server names no expiry with the mail, but with the next refusal.
    assert_eq!(app.challenge(), mail(true, None));
    assert_eq!(app.code("000000"), INVALID);
    let expires = app.prompt().unwrap().expires_at_ms.unwrap();
    let valid = 10 * 60 * 1000;
    assert!((before + valid..=now_ms() + valid).contains(&expires));
    for _ in 0..3 {
        assert_eq!(app.code("000000"), INVALID);
    }
    assert_eq!(app.code("000000"), TOO_MANY);
    assert_eq!(app.prompt(), Some(mail(true, Some(expires))));

    // On request: a new mail, counted anew.
    assert_eq!(app.new_mail(), Ok(()));
    assert_eq!(app.prompt(), Some(mail(true, None)));
    for _ in 0..4 {
        assert_eq!(app.code("000000"), INVALID);
    }
    assert_eq!(app.code("000000"), TOO_MANY);
    // Without one the next code brings the mail and is refused, right or not.
    assert_eq!(app.code("123456"), INVALID);
    assert_eq!(app.prompt(), Some(mail(true, None)));
    assert_eq!(app.code("123-456"), SIGNED_IN);
    app.wait_online();
}

#[test]
fn a_cancelled_round_leaves_its_mail() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-mail").1);
    assert_eq!(app.challenge(), mail(true, None));
    app.account.cancel_login();
    wait("the end of the round", || app.prompt().is_none());
    assert_eq!(app.code("123456"), Err(FfiError::NoLoginInProgress));
    let again = app.challenge();
    assert_eq!(again, mail(false, again.expires_at_ms));
    assert!(again.expires_at_ms.unwrap() > now_ms());
    assert_eq!(app.code("123456"), SIGNED_IN);
}

#[test]
fn a_mail_that_was_there_before() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-mail-old").1);
    let before = now_ms();
    let prompt = app.challenge();
    let expires = prompt.expires_at_ms.unwrap();
    let valid = 10 * 60 * 1000;
    assert_eq!(prompt, mail(false, Some(expires)));
    assert!((before + valid..=now_ms() + valid).contains(&expires));
    assert_eq!(app.code("123456"), SIGNED_IN);
    app.wait_online();
    // The scene starts over.
    app.logout();
    assert!(!app.challenge().code_sent);
}

#[test]
fn an_expired_code_brings_a_new_mail_with_the_next_one() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-mail-expired").1);
    let prompt = app.challenge();
    assert_eq!(prompt, mail(false, prompt.expires_at_ms));
    assert!(prompt.expires_at_ms.unwrap() < now_ms());
    // The challenge deleted the code: the next request mails a new one, and
    // what it sent is not that one.
    assert_eq!(app.code("123456"), INVALID);
    assert_eq!(app.prompt(), Some(mail(true, None)));
    assert_eq!(app.code("123456"), SIGNED_IN);
    app.wait_online();
    app.logout();

    // The scene starts over; a new mail on request does as well.
    assert!(app.challenge().expires_at_ms.unwrap() < now_ms());
    assert_eq!(app.new_mail(), Ok(()));
    assert_eq!(app.prompt(), Some(mail(true, None)));
    assert_eq!(app.code("123456"), SIGNED_IN);
}

#[test]
fn the_password_as_the_second_factor() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let app = App::new(&p.server("two-factor-password").1);
    let prompt = app.challenge();
    assert_eq!(prompt.method, TwoFactorMethod::Password);
    assert_eq!((prompt.code_sent, prompt.expires_at_ms), (false, None));
    assert_eq!(app.code("wrong"), INVALID);
    assert_eq!(app.prompt(), Some(prompt));
    assert_eq!(app.code("any other"), SIGNED_IN);
    app.wait_online();
}

#[test]
fn a_user_without_keys_gets_them_and_an_unsaved_password_until_the_logout() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("new-keys");
    let app = App::new(&url);
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_online();
    let encryption = |e| {
        wait_within(KEYS_WAIT, "the keys", || {
            app.account.state().encryption == e
        });
    };
    encryption(Encryption::PassphraseToSave);
    assert!(app.unsaved_password());
    app.logout();
    assert!(!app.unsaved_password());
    // The server has the keys now.
    assert_eq!(app.login("any"), SIGNED_IN);
    encryption(Encryption::PassphraseNeeded { last_wrong: false });
    assert!(!app.unsaved_password());

    // Every request about keys goes to a route of the scene.
    let requests = p.ok("GET", &format!("/__mock/requests?id={id}"));
    let requests = requests.as_array().unwrap().iter();
    let asked: std::collections::BTreeSet<_> = requests
        .filter_map(|r| r["path"].as_str()?.strip_prefix("/api/v1/e2e."))
        .collect();
    let routes = [
        "fetchMyKeys",
        "requestSubscriptionKeys",
        "setUserPublicAndPrivateKeys",
    ];
    assert!(asked.iter().all(|a| routes.contains(a)), "{asked:?}");
}

#[test]
fn the_routes_of_the_keys_answer_a_session() {
    let p = Program::start();
    let (_, url) = p.server("new-keys");
    let (_, who) = sign_in(&url);
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let pair = r#"{"public_key":"p","private_key":"k"}"#;
    for (method, route, body) in [
        ("POST", "requestSubscriptionKeys", ""),
        ("POST", "setUserPublicAndPrivateKeys", pair),
        ("GET", "fetchMyKeys", ""),
    ] {
        let path = format!("/api/v1/e2e.{route}");
        let (status, answer) = http(&url, method, &path, &headers, body).unwrap();
        assert_eq!(status, 200, "{route}");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer["success"], true, "{route}");
        if route == "fetchMyKeys" {
            assert_eq!(answer["private_key"], "k");
        }
    }
}

#[test]
fn an_app_leaves_no_folder_behind() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("sign-in");
    // Let go while the sign-in opens the offline cache.
    let folders: Vec<_> = (0..20)
        .map(|_| {
            let app = App::new(&url);
            assert_eq!(app.login("any"), SIGNED_IN);
            app.dir.0.clone()
        })
        .collect();
    // Time for one that comes back.
    std::thread::sleep(Duration::from_millis(500));
    let left: Vec<_> = folders.iter().filter(|f| f.exists()).collect();
    for f in &left {
        let _ = std::fs::remove_dir_all(f);
    }
    assert!(left.is_empty(), "{left:?}");
}

impl Program {
    fn answer(&self, id: u64, on: &str, how: &str) {
        self.ok("POST", &format!("/__mock/answer?id={id}&on={on}&how={how}"));
    }

    /// Requests to `path` so far.
    fn count(&self, id: u64, path: &str) -> usize {
        let all = self.ok("GET", &format!("/__mock/requests?id={id}"));
        let all = all.as_array().unwrap().iter();
        all.filter(|r| r["path"] == path).count()
    }

    /// Holds `on`, runs `call` until its request to `path` is there, checks
    /// that it waits, and lets it go.
    fn held<T: Send + 'static>(
        &self,
        id: u64,
        on: &str,
        path: &str,
        call: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        self.answer(id, on, "hold");
        let before = self.count(id, path);
        let thread = std::thread::spawn(call);
        wait("the held request", || self.count(id, path) > before);
        // What is held stays held under another answer.
        self.answer(id, on, "cut");
        assert!(!thread.is_finished(), "{on} was not held");
        self.answer(id, on, "ok");
        join(thread)
    }
}

/// Every kind of request held, cut and missing, each through the call that
/// makes it, and working again afterwards.
#[test]
fn answers_on_command() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("two-factor-mail");
    let app = Arc::new(App::new(&url));
    let network = |e: &FfiError| matches!(e, FfiError::Network { .. });
    let call = |f: fn(&App) -> bool| {
        let app = app.clone();
        move || f(&app)
    };

    let options = "/api/v1/settings.oauth";
    p.answer(id, "options", "cut");
    assert!(app.options().is_err_and(|e| network(&e)));
    let shown = app.account.state().login.unwrap();
    assert_eq!(shown.options_error.unwrap().kind, ErrorKind::Network);
    p.answer(id, "options", "not-found");
    assert_eq!(app.options(), Err(FfiError::NotRocketChat));
    let before = p.count(id, options);
    p.answer(id, "options", "ok");
    assert!(app.options().is_ok());
    assert_eq!(p.count(id, options), before + 1);
    assert!(p.held(id, "options", "/api/info", call(|a| a.options().is_ok())));

    let login = "/api/v1/login";
    p.answer(id, "login", "cut");
    assert!(app.login("any").is_err_and(|e| network(&e)));
    p.answer(id, "login", "not-found");
    assert!(app.login("any").is_err());
    let challenged = call(|a| a.login("any").is_ok());
    assert!(p.held(id, "login", login, challenged));
    // Neither the cut nor the missing one reached the mailbox.
    assert_eq!(app.prompt(), Some(mail(true, None)));

    let sent = "/api/v1/users.2fa.sendEmailCode";
    p.answer(id, "mail", "cut");
    assert!(app.new_mail().is_err_and(|e| network(&e)));
    p.answer(id, "mail", "not-found");
    assert!(app.new_mail().is_err());
    assert!(p.held(id, "mail", sent, call(|a| a.new_mail().is_ok())));

    p.answer(id, "code", "cut");
    for _ in 0..6 {
        assert!(app.code("000000").is_err_and(|e| network(&e)));
    }
    p.answer(id, "code", "not-found");
    assert!(app.code("123456").is_err());
    let signed_in = call(|a| a.code("123456") == SIGNED_IN);
    assert!(p.held(id, "code", login, signed_in));
    app.wait_online();
}

/// Every kind of request, raw: no byte of an answer before `ok`.
#[test]
fn a_held_request_gets_nothing_until_it_is_let_go() {
    let p = Program::start();
    let (id, url) = p.server("two-factor-mail");
    let host = url.strip_prefix("http://").unwrap();
    let login = r#"{"user":"any","password":"any"}"#;
    let code = r#"{"user":"any","password":"any","code":"000000"}"#;
    let requests = [
        ("options", "GET", "/api/info", ""),
        ("login", "POST", "/api/v1/login", login),
        ("code", "POST", "/api/v1/login", code),
        ("mail", "POST", "/api/v1/users.2fa.sendEmailCode", "{}"),
        ("me", "GET", "/api/v1/me", ""),
        ("rooms", "GET", "/api/v1/rooms.get", ""),
        ("avatars", "GET", "/avatar/maya", ""),
    ];
    let mut held: Vec<_> = requests
        .iter()
        .map(|(on, method, path, body)| {
            p.answer(id, on, "hold");
            let before = p.count(id, path);
            let mut s = TcpStream::connect(host).unwrap();
            let length = body.len();
            let head = format!("{method} {path} HTTP/1.1\r\nhost: {host}\r\n");
            s.write_all(format!("{head}content-length: {length}\r\n\r\n{body}").as_bytes())
                .unwrap();
            wait("the held request", || p.count(id, path) > before);
            // What is held stays held under another answer.
            p.answer(id, on, "cut");
            (on, s)
        })
        .collect();
    // Time for an answer that does not wait.
    std::thread::sleep(Duration::from_millis(300));
    for (on, s) in &mut held {
        s.set_nonblocking(true).unwrap();
        let early = s.read(&mut [0]).map_err(|e| e.kind());
        assert_eq!(early, Err(std::io::ErrorKind::WouldBlock), "{on}");
    }
    for (on, s) in &mut held {
        p.answer(id, on, "ok");
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let mut answer = String::new();
        s.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 "), "{on}");
    }
}

#[test]
fn the_options_are_held_back_only_while_nobody_is_signed_in() {
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let (_, who) = sign_in(&url);
    p.answer(id, "options", "cut");
    for path in [
        "/api/info",
        "/api/v1/settings.public",
        "/api/v1/settings.oauth",
    ] {
        assert_eq!(get(&url, path, &who).0, 200, "{path}");
        assert_eq!(http(&url, "GET", path, &[], ""), None, "{path}");
    }
}

/// The token of `start` ends with a session that was made from it.
#[test]
fn the_token_of_a_link_is_good_until_its_session_signs_out() {
    let p = Program::start();
    let started = p.ok("POST", "/__mock/start?scene=sign-in");
    let field = |name: &str| started[name].as_str().unwrap().to_owned();
    let url = field("url");
    let given = [
        ("x-user-id", field("user")),
        ("x-auth-token", field("token")),
    ];
    let logout = |who: &[(&'static str, String); 2]| {
        let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
        let (status, _) = http(&url, "POST", "/api/v1/logout", &headers, "").unwrap();
        assert_eq!(status, 200);
    };
    logout(&sign_in(&url).1);
    assert_eq!(get(&url, "/api/v1/me", &given).0, 200);
    logout(&given);
    assert_eq!(get(&url, "/api/v1/me", &given).0, 401);
}

/// The link that a test builds from the answer of `start`.
#[test]
fn a_token_link_names_its_account_and_the_look_up_can_fail() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let started = p.ok("POST", "/__mock/start?scene=sign-in");
    let field = |name: &str| started[name].as_str().unwrap().to_owned();
    let id = started["id"].as_u64().unwrap();
    let (url, user, token) = (field("url"), field("user"), field("token"));
    let link = format!("rocketchat://auth?host={url}&userId={user}&token={token}");
    let app = App::new(&url);
    let a = app.account.clone();
    on_app(async move { a.begin_browser_login(None).await.map(|_| ()) }).unwrap();

    p.answer(id, "me", "cut");
    let cut = app.link(link.clone());
    assert!(cut.is_err_and(|e| matches!(e, FfiError::Network { .. })));
    let (rk, again) = (app.rk.clone(), link);
    let outcome = p.held(id, "me", "/api/v1/me", move || {
        on_app(async move { rk.handle_url(again).await })
    });
    let Ok(LinkOutcome::ConfirmAccount { confirmation }) = outcome else {
        panic!("no question about the account");
    };
    assert_eq!(confirmation.username.as_deref(), Some("maya"));
    let a = app.account.clone();
    let accepted = on_app(async move { a.confirm_account(confirmation.id, true).await });
    assert_eq!(accepted, SIGNED_IN);
    app.wait_online();
}

#[test]
fn the_server_ends_the_session() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let app = App::new(&url);
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_online();
    p.ok("POST", &format!("/__mock/force-logout?id={id}"));
    app.wait_signed_out(SignedOutReason::ForceLogout);

    // A new sign-in works, and so does the other way out.
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_online();
    p.ok("POST", &format!("/__mock/revoke?id={id}"));
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    app.wait_signed_out(SignedOutReason::SessionExpired);
}

#[test]
fn a_forced_logout_revokes_the_tokens_and_says_so() {
    let p = Program::start();
    let started = p.ok("POST", "/__mock/start?scene=sign-in");
    let field = |name: &str| started[name].as_str().unwrap().to_owned();
    let (id, url) = (started["id"].as_u64().unwrap(), field("url"));
    let given = [
        ("x-user-id", field("user")),
        ("x-auth-token", field("token")),
    ];
    let own = sign_in(&url).1;
    for who in [&given, &own] {
        assert_eq!(get(&url, "/api/v1/me", who).0, 200);
    }
    let mut ws = open_ddp(&url);
    p.wait_sockets(id, &json!({"opened": 1, "live": 1}));
    p.ok("POST", &format!("/__mock/force-logout?id={id}"));
    let event: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(event["collection"], "stream-notify-user");
    assert_eq!(
        event["fields"],
        json!({"eventName": format!("{}/force_logout", given[0].1), "args": [null]})
    );
    for who in [&given, &own] {
        assert_eq!(get(&url, "/api/v1/me", who).0, 401);
    }
    assert_eq!(get(&url, "/api/v1/me", &sign_in(&url).1).0, 200);
}

impl App {
    /// The address that the app opens in the browser.
    fn begin(&self, service: Option<&str>) -> Result<(String, BrowserCompletion), FfiError> {
        let (a, service) = (self.account.clone(), service.map(str::to_owned));
        let request = on_app(async move { a.begin_browser_login(service).await })?;
        Ok((request.url, request.completion))
    }

    /// Hands a link over that has to ask about its account.
    fn question(&self, link: Option<String>) -> AccountConfirmation {
        match self.link(link.expect("the page opened no link")) {
            Ok(LinkOutcome::ConfirmAccount { confirmation }) => {
                assert_eq!(confirmation.username.as_deref(), Some("maya"));
                confirmation
            }
            other => panic!("no question about the account: {other:?}"),
        }
    }

    fn confirm(
        &self,
        question: &AccountConfirmation,
        accept: bool,
    ) -> Result<LoginOutcome, FfiError> {
        let (a, id) = (self.account.clone(), question.id);
        on_app(async move { a.confirm_account(id, accept).await })
    }

    fn pending(&self) -> Option<BrowserCompletion> {
        self.account.state().login?.browser
    }

    /// The link of an OAuth login signs in without a question.
    fn signs_in(&self, link: Option<String>) {
        let server_id = self.account.server_id();
        let outcome = LoginOutcome::SignedIn;
        let link = link.expect("the page opened no link");
        assert_eq!(
            self.link(link),
            Ok(LinkOutcome::Login { server_id, outcome })
        );
        self.wait_online();
    }
}

/// Plays a browser for the mock's pages: follows their links and redirects and
/// reads out of their scripts what a real one would do with them. It runs no
/// script and sees no fault in one: `chrome` does. Nothing it says at a failure
/// names an address.
#[derive(Default)]
struct Browser {
    origin: String,
    page: String,
    /// The token and the user in `localStorage`.
    stored: Option<(String, String)>,
}

/// The text of `s` between `from` and the next `to`.
fn between<'a>(s: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let (_, rest) = s.split_once(from)?;
    Some(rest.split_once(to)?.0)
}

impl Browser {
    /// Opens a page; gives the link that the page or a redirect opens without
    /// a tap.
    fn open(&mut self, address: &str) -> Option<String> {
        let mut address = address.to_owned();
        for _ in 0..5 {
            if address.starts_with("rocketchat://") {
                return Some(address);
            }
            if !address.starts_with('/') {
                let at = address.match_indices('/').nth(2).expect("no path").0;
                self.origin = address[..at].to_owned();
                address.drain(..at);
            }
            let (head, body) = exchange(&self.origin, "GET", &address, &[], "").unwrap();
            if head.starts_with("HTTP/1.1 302 ") {
                let to = head.lines().find_map(|l| l.strip_prefix("location: "));
                to.expect("a redirect to nowhere").clone_into(&mut address);
                continue;
            }
            assert!(head.starts_with("HTTP/1.1 200 "), "no page");
            assert!(head.contains("content-type: text/html"), "no web page");
            self.page = body;
            return self.load();
        }
        panic!("redirected without end");
    }

    /// What the script of the page does before any tap.
    fn load(&mut self) -> Option<String> {
        if let Some(link) = between(&self.page, "\nlocation.href = ", ";\n") {
            return Some(serde_json::from_str(link).expect("no string of a script"));
        }
        if !self.page.contains("id=\"sign-in\"") {
            if self.page.contains("localStorage.setItem") {
                self.stored = Some(self.fresh());
            }
            return None;
        }
        let (token, user) = self.stored.clone()?;
        let path = between(&self.page, "fetch(\"", "\"").unwrap();
        let who = [("x-user-id", user.as_str()), ("x-auth-token", &token)];
        if http(&self.origin, "GET", path, &who, "").unwrap().0 != 200 {
            self.stored = None;
            return None;
        }
        Some(self.token_link(&self.origin, &token, &user))
    }

    /// The session that the page brought along.
    fn fresh(&self) -> (String, String) {
        let fresh = between(&self.page, "const fresh = ", ";\n").unwrap();
        let fresh: Value = serde_json::from_str(fresh).expect("no session");
        let field = |name: &str| fresh[name].as_str().unwrap().to_owned();
        (field("token"), field("userId"))
    }

    fn token_link(&self, host: &str, token: &str, user: &str) -> String {
        between(&self.page, "location.href = `", "`")
            .expect("the page opens no token link")
            .replace("${host}", host)
            .replace("${token}", token)
            .replace("${userId}", user)
    }

    fn tap(&mut self, text: &str) -> Option<String> {
        let link = format!("\">{text}</a>");
        let (before, _) = self.page.split_once(&link).expect("no such link");
        let (_, to) = before.rsplit_once("<a href=\"").unwrap();
        if !to.starts_with('#') {
            return self.open(&to.replace("&amp;", "&"));
        }
        let (token, user) = self.fresh();
        match text {
            "Sign in" => {
                self.stored = Some((token.clone(), user.clone()));
                Some(self.token_link(&self.origin, &token, &user))
            }
            "Sign in at another address" => {
                let host = between(&self.page, "openApp(\"", "\"").unwrap();
                Some(self.token_link(host, &token, &user))
            }
            "Sign in with a pop-up" => {
                let path = between(&self.page, "window.open(\"", "\"").unwrap();
                let (_, child) = http(&self.origin, "GET", path, &[], "").unwrap();
                let sent = between(&child, "window.opener.postMessage(", ", window").unwrap();
                let sent: Value = serde_json::from_str(sent).expect("no message");
                assert_eq!(sent["oauthPopupCommand"], "redirect");
                assert!(child.contains("window.close()"));
                let path = sent["path"].as_str().unwrap();
                let param = |name: &str| between(path, name, "&").unwrap();
                let (token, user) = (param("resumeToken="), param("userId="));
                Some(self.token_link(&self.origin, token, user))
            }
            _ => panic!("the page does nothing there"),
        }
    }
}

const WITH_SERVICES: [&str; 3] = ["services", "services-modern", "services-only"];

#[test]
fn the_scenes_with_services_offer_them_in_order() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let long = "Sign-in of the Northern Research and Development Departments";
    assert_eq!(long.chars().count(), 60);
    for scene in WITH_SERVICES {
        let app = App::new(&p.server(scene).1);
        let options = app.options().unwrap();
        assert_eq!(options.form, scene != "services-only", "{scene}");
        assert!(options.ldap, "{scene}");
        let mut expected = vec![
            ("keycloak", "Company login"),
            ("saml", "Company SSO"),
            ("cas", "Library"),
            ("gitlab", "Gitlab"),
            ("departments", long),
            ("unfinished", "Unfinished login"),
        ];
        let modern = scene == "services-modern";
        if modern {
            expected.push(("popup", "Pop-up login"));
        }
        let services = options.services.iter();
        let shown: Vec<_> = services
            .map(|s| (s.name.as_str(), s.label.as_str()))
            .collect();
        assert_eq!(shown, expected, "{scene}");
        for s in &options.services {
            let flagged = s.name == "saml" && !modern;
            assert_eq!(s.offer_browser_continue, flagged, "{scene} {}", s.name);
        }
        // Hidden is not only out of sight.
        assert!(matches!(
            app.begin(Some("hidden")),
            Err(FfiError::InvalidArgument { .. })
        ));
        // The form is LDAP's.
        assert_eq!(app.login("wrong"), REFUSED, "{scene}");
        assert_eq!(app.login("any"), SIGNED_IN, "{scene}");
        app.wait_online();
    }
}

/// Every address in `v` that a program could open.
fn addresses(v: &Value, into: &mut Vec<String>) {
    match v {
        Value::String(s) if s.starts_with("http") => into.push(s.clone()),
        Value::Array(all) => all.iter().for_each(|v| addresses(v, into)),
        Value::Object(all) => all.values().for_each(|v| addresses(v, into)),
        _ => {}
    }
}

/// A tap in a public test run must not reach a real site.
#[test]
fn no_login_service_or_page_names_an_address_outside_the_loopback() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, scenes) = p.call("POST", "/__mock/start");
    let scenes = scenes["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 18);
    let mut started = 0;
    for scene in scenes {
        let scene = scene.as_str().unwrap();
        let (_, url) = p.server(scene);
        let own = |address: &str| {
            let rest = address.strip_prefix(&url);
            rest.is_some_and(|r| r.is_empty() || r.starts_with(['/', '?']))
        };
        for path in ["settings.public?count=100", "settings.oauth"] {
            let (_, body) = http(&url, "GET", &format!("/api/v1/{path}"), &[], "").unwrap();
            let mut found = Vec::new();
            addresses(&serde_json::from_str(&body).unwrap(), &mut found);
            assert!(found.iter().all(|a| own(a)), "{scene}: {path}");
        }
        let app = App::new(&url);
        let services = app.options().unwrap().services;
        let names = services.iter().map(|s| Some(s.name.as_str()));
        for name in names.chain([None]) {
            let Ok((address, _)) = app.begin(name) else {
                assert_eq!(name, Some("unfinished"), "{scene}");
                continue;
            };
            started += 1;
            assert!(own(&address), "{scene}: {name:?}");
            let (_, page) = http(&url, "GET", &address[url.len()..], &[], "").unwrap();
            for (at, _) in page.match_indices("://") {
                let known = ["http://127.0.0.1:", "rocketchat://auth?"];
                let known = known.iter().any(|k| {
                    let start = k.find("://").and_then(|i| at.checked_sub(i));
                    start.is_some_and(|i| page[i..].starts_with(k))
                });
                assert!(known, "{scene}: {name:?}");
            }
            assert!(!page.contains("src="), "{scene}: {name:?}");
        }
    }
    // Three with six services, 5 + 7 + 5 with pages, and each the web app.
    assert_eq!(started, 3 * 6 + 5 + 7 + 5 + 18);
}

#[test]
fn the_web_app_hands_its_session_over() {
    if proxied() {
        return;
    }
    let p = Program::start();
    for scene in WITH_SERVICES {
        let (_, url) = p.server(scene);
        let app = App::new(&url);
        let mut browser = Browser::default();
        let web_app = |browser: &mut Browser| {
            let (address, completion) = app.begin(None).unwrap();
            assert_eq!(completion, BrowserCompletion::DeepLink);
            assert!(address == format!("{url}/home?loginClient=desktop"));
            browser.open(&address)
        };
        // A browser that never signed in; what a tap elsewhere brings is not
        // for this server.
        assert!(web_app(&mut browser).is_none(), "{scene}");
        let link = browser.tap("Sign in at another address").unwrap();
        assert_eq!(app.link(link), Ok(LinkOutcome::Ignored), "{scene}");
        assert!(browser.stored.is_none());
        assert_eq!(app.pending(), Some(BrowserCompletion::DeepLink));

        // Refused, and once more without a tap: accepted.
        let question = app.question(browser.tap("Sign in"));
        assert_eq!(app.confirm(&question, false), Err(FfiError::Cancelled));
        assert_eq!(app.pending(), None);
        let question = app.question(web_app(&mut browser));
        assert_eq!(app.confirm(&question, true), SIGNED_IN);
        app.wait_online();

        // The app's sign-out ends the browser's session too.
        app.logout();
        assert!(web_app(&mut browser).is_none(), "{scene}");
        assert!(browser.stored.is_none());

        // By a pop-up, which keeps no session.
        let question = app.question(browser.tap("Sign in with a pop-up"));
        assert!(browser.stored.is_none());
        assert_eq!(app.confirm(&question, true), SIGNED_IN);
        app.wait_online();
    }
}

#[test]
fn legacy_oauth_comes_back_by_a_link_of_its_own() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("services");
    let app = App::new(&url);
    let mut browser = Browser::default();
    for service in ["keycloak", "gitlab", "departments"] {
        for way in ["Sign in", "Sign in by redirect"] {
            let (address, completion) = app.begin(Some(service)).unwrap();
            assert_eq!(completion, BrowserCompletion::DeepLink);
            assert!(browser.open(&address).is_none(), "{service}");
            // Told, and the sign-in goes on.
            let refused = browser.tap("Refuse").unwrap();
            let reason = "access_denied".to_owned();
            let server_id = app.account.server_id();
            let told = LinkOutcome::AuthError { server_id, reason };
            assert_eq!(app.link(refused), Ok(told));
            assert_eq!(app.pending(), Some(BrowserCompletion::DeepLink));

            assert!(browser.open(&address).is_none(), "{service}");
            let link = browser.tap(way);
            app.signs_in(link.clone());
            app.logout();
            // Nobody waits for it any more.
            assert_eq!(app.link(link.unwrap()), Ok(LinkOutcome::Ignored));
        }
    }
    assert!(matches!(
        app.begin(Some("unfinished")),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(app.pending(), None);
}

#[test]
fn modern_oauth_comes_back_by_a_token_link() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("services-modern");
    let app = App::new(&url);
    let mut browser = Browser::default();
    for service in ["keycloak", "gitlab", "departments"] {
        let (address, completion) = app.begin(Some(service)).unwrap();
        assert_eq!(completion, BrowserCompletion::DeepLink);
        assert!(browser.open(&address).is_none(), "{service}");
        let question = app.question(browser.tap("Sign in"));
        assert!(browser.stored.is_none(), "{service}");
        assert_eq!(app.confirm(&question, true), SIGNED_IN);
        app.wait_online();
        app.logout();
    }
    // Without a client id the server has no page for it.
    let (address, _) = app.begin(Some("unfinished")).unwrap();
    let path = address.strip_prefix(&url).unwrap();
    assert_eq!(http(&url, "GET", path, &[], "").unwrap().0, 404);
}

#[test]
fn a_pop_up_service_starts_in_the_web_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("services-modern");
    let app = App::new(&url);
    let mut browser = Browser::default();
    let (address, completion) = app.begin(Some("popup")).unwrap();
    assert_eq!(completion, BrowserCompletion::DeepLink);
    assert!(browser.open(&address).is_none());
    let question = app.question(browser.tap("Sign in with a pop-up"));
    assert_eq!(app.confirm(&question, true), SIGNED_IN);
    app.wait_online();
    // The pop-up's page opened by itself opens nothing.
    assert!(
        browser
            .open(&format!("{url}/oauth/popup?loginClient=desktop"))
            .is_none()
    );
    assert!(browser.page.contains("window.opener.postMessage("));
    assert!(!browser.page.contains("rocketchat://"));
}

impl Program {
    /// Waits for one more login request: the poll of a browser login.
    fn wait_poll(&self, id: u64) {
        let before = self.count(id, "/api/v1/login");
        wait("a poll", || self.count(id, "/api/v1/login") > before);
    }
}

#[test]
fn cas_comes_back_by_the_poll() {
    if proxied() {
        return;
    }
    let p = Program::start();
    for scene in ["services", "services-modern"] {
        let (id, url) = p.server(scene);
        let app = App::new(&url);
        let mut browser = Browser::default();
        let (address, completion) = app.begin(Some("cas")).unwrap();
        assert_eq!(completion, BrowserCompletion::Polling);
        assert!(browser.open(&address).is_none());
        p.wait_poll(id);
        assert_eq!(app.pending(), Some(BrowserCompletion::Polling));
        assert!(browser.tap("Sign in").is_none());
        let closes = "<html><head><script>window.close()</script></head></html>";
        assert!(browser.page == closes, "not the page that closes itself");
        app.wait_online();
    }
}

#[test]
fn flagged_saml_needs_continue_from_browser() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("services");
    let app = App::new(&url);
    let mut browser = Browser::default();
    let (address, completion) = app.begin(Some("saml")).unwrap();
    assert_eq!(completion, BrowserCompletion::DeepLinkOrPolling);
    assert!(browser.open(&address).is_none());
    assert!(browser.tap("Sign in").is_none());
    assert!(browser.page.contains("<p>Welcome</p>"));
    assert!(browser.stored.is_some());
    // The first may have been on its way before the page was done.
    p.wait_poll(id);
    p.wait_poll(id);
    assert_eq!(app.pending(), Some(BrowserCompletion::DeepLinkOrPolling));

    let (address, _) = app.begin(None).unwrap();
    let question = app.question(browser.open(&address));
    assert_eq!(app.confirm(&question, true), SIGNED_IN);
    app.wait_online();
}

#[test]
fn unflagged_saml_comes_back_by_its_link() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("services-modern");
    let app = App::new(&url);
    let mut browser = Browser::default();
    for accept in [false, true] {
        let (address, completion) = app.begin(Some("saml")).unwrap();
        assert_eq!(completion, BrowserCompletion::DeepLinkOrPolling);
        assert!(browser.open(&address).is_none());
        let question = app.question(browser.tap("Sign in"));
        assert!(browser.stored.is_none());
        let expected = if accept {
            SIGNED_IN
        } else {
            Err(FfiError::Cancelled)
        };
        assert_eq!(app.confirm(&question, accept), expected);
    }
    app.wait_online();
}

#[test]
fn a_browsers_credential_is_good_once() {
    let p = Program::start();
    let (_, url) = p.server("services");
    let login = |body: &Value| {
        let (status, answer) = http(&url, "POST", "/api/v1/login", &[], &body.to_string()).unwrap();
        (status, serde_json::from_str::<Value>(&answer).unwrap())
    };
    let cas = json!({"cas": {"credentialToken": "one"}});
    let (status, refused) = login(&cas);
    assert_eq!(status, 401);
    assert_eq!(refused["message"], "No matching login attempt found");
    // A wrong ticket makes none.
    http(&url, "GET", "/_cas/one?ticket=other", &[], "").unwrap();
    assert_eq!(login(&cas).0, 401);
    http(&url, "GET", "/_cas/one?ticket=ST-1", &[], "").unwrap();
    assert_eq!(login(&json!({"cas": {"credentialToken": "two"}})).0, 401);
    assert_eq!(login(&cas).0, 200);
    assert_eq!(login(&cas).0, 401);
    for body in [
        json!({"saml": true, "credentialToken": "one"}),
        json!({"oauth": {"credentialToken": "one", "credentialSecret": "one"}}),
        json!({"oauth": {"credentialToken": "one"}}),
    ] {
        assert_eq!(login(&body).0, 401);
    }
    // Pages lead only back to this server.
    for path in [
        "/cas/login?service=http://127.0.0.1:1/_cas/one",
        "/oauth/authorize?state=x&redirect_uri=http://127.0.0.1:1/_oauth/keycloak",
        "/_oauth/keycloak?code=ok&state=x",
    ] {
        assert_eq!(http(&url, "GET", path, &[], "").unwrap().0, 400);
    }
    // The other scenes have no pages.
    let (_, url) = p.server("sign-in");
    assert_eq!(http(&url, "GET", "/home", &[], "").unwrap().0, 404);
}
