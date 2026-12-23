//! The program from outside, as the Swift tests use it: started with
//! `--url-file`, spoken to over HTTP and a WebSocket, killed at the end.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, WebSocket, client};

const WAIT: Duration = Duration::from_secs(20);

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
            panic!("{method} {path}: no answer")
        }
        Err(_) => return None,
    }
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, body.to_owned()))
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
            json!(["fixtures", "demo", "empty", "wrong-password"])
        );
    }
    let (id, url) = p.server("fixtures");
    for (method, name) in [
        ("GET", "requests"),
        ("GET", "sockets"),
        ("POST", "kill"),
        ("POST", "refuse"),
        ("POST", "revoke"),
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
    let (_, next) = http(&url, "POST", path, &headers, &sent.to_string()).unwrap();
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
