//! What the tests of the program share: a running program, one request to one of
//! its servers, and the app's side of a server.

// Neither of the two uses all of it.
#![allow(dead_code)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustket_ffi::{
    Account, AccountPhase, AuthRejection, Connection, FfiError, HostDirs, LinkOutcome,
    LoginOptions, LoginOutcome, Rustket, SignedOutReason, SyncStatus, TwoFactorPrompt,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, WebSocket, client};

pub const WAIT: Duration = Duration::from_secs(20);
/// Key generation and PBKDF2 run unoptimised in the test build: how long
/// they take differs with the machine, and from one key to the next.
pub const KEYS_WAIT: Duration = Duration::from_secs(120);

/// A running program and its control server's address.
pub struct Program {
    child: Child,
    dir: PathBuf,
    pub url: String,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(self.log());
    }
}

impl Program {
    /// Where a program of [`Self::logged`] writes its errors.
    pub fn log(&self) -> PathBuf {
        self.dir.with_extension("log")
    }

    pub fn start() -> Self {
        Self::run(false)
    }

    /// One that says all it can, into a file.
    pub fn logged() -> Self {
        Self::run(true)
    }

    fn run(logged: bool) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rustket-mock-rc-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("url");
        // A leftover of an earlier run is replaced.
        std::fs::write(&file, "old").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_rustket-mock-rc"));
        command.arg("--url-file").arg(&file).stdout(Stdio::piped());
        if logged {
            let log = std::fs::File::create(dir.with_extension("log")).unwrap();
            command.env("RUST_LOG", "trace").stderr(log);
        }
        let mut child = command.spawn().unwrap();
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

    pub fn call(&self, method: &str, path: &str) -> (u16, Value) {
        let (status, body) = http(&self.url, method, path, &[], "").unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    pub fn ok(&self, method: &str, path: &str) -> Value {
        let (status, body) = self.call(method, path);
        assert_eq!(status, 200, "{method} {path}: {body}");
        body
    }

    /// A new server's id and address.
    pub fn server(&self, scene: &str) -> (u64, String) {
        let s = self.ok("POST", &format!("/__mock/start?scene={scene}"));
        (s["id"].as_u64().unwrap(), s["url"].as_str().unwrap().into())
    }

    pub fn wait_sockets(&self, id: u64, expected: &Value) {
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
pub fn http(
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
pub fn exchange(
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
pub fn sign_in(url: &str) -> (u16, [(&'static str, String); 2]) {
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

pub fn get(url: &str, path: &str, who: &[(&'static str, String); 2]) -> (u16, Value) {
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let (status, body) = http(url, "GET", path, &headers, "").unwrap();
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

/// Signs in and gives `rooms.get` and `subscriptions.get`.
pub fn lists(url: &str) -> (Vec<Value>, Vec<Value>) {
    let (status, who) = sign_in(url);
    assert_eq!(status, 200);
    let list = |path| {
        let (status, body) = get(url, path, &who);
        assert_eq!((status, &body["success"]), (200, &json!(true)), "{path}");
        body["update"].as_array().unwrap().clone()
    };
    (list("/api/v1/rooms.get"), list("/api/v1/subscriptions.get"))
}

pub type Ddp = WebSocket<TcpStream>;

pub fn open_ddp(url: &str) -> Ddp {
    let host = url.strip_prefix("http://").unwrap();
    let s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    let (mut ws, _) = client(format!("ws://{host}/websocket"), s).unwrap();
    // The greeting.
    ws.read().unwrap();
    ws
}

pub fn ask(ws: &mut Ddp, frame: &Value) -> Value {
    ws.send(Message::text(frame.to_string())).unwrap();
    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
}

pub fn resume(ws: &mut Ddp, token: &str) -> Value {
    let frame = json!({"msg": "method", "id": "1", "method": "login",
                       "params": [{"resume": token}]});
    ask(ws, &frame)
}
/// The app's side of one server: the facade with a workspace added.
pub struct App {
    pub rk: Arc<Rustket>,
    pub account: Arc<Account>,
    /// Goes last: the facade writes into it.
    pub dir: Folder,
}

pub struct Folder(pub PathBuf);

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
pub fn on_app<F>(fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    join(std::thread::spawn(move || futures::executor::block_on(fut)))
}

pub fn join<T>(thread: std::thread::JoinHandle<T>) -> T {
    wait("the answer of a call", || thread.is_finished());
    thread.join().unwrap()
}

pub fn wait(what: &str, cond: impl Fn() -> bool) {
    wait_within(WAIT, what, cond);
}

pub fn wait_within(limit: Duration, what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + limit;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

impl App {
    pub fn new(url: &str) -> Self {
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

    pub fn login(&self, password: &str) -> Result<LoginOutcome, FfiError> {
        let (a, password) = (self.account.clone(), password.to_owned());
        on_app(async move { a.login_password("anybody".into(), password).await })
    }

    /// Signs in up to the second factor.
    pub fn challenge(&self) -> TwoFactorPrompt {
        match self.login("any") {
            Ok(LoginOutcome::TwoFactorRequired { prompt }) => prompt,
            other => panic!("no second factor: {other:?}"),
        }
    }

    pub fn code(&self, code: &str) -> Result<LoginOutcome, FfiError> {
        let (a, code) = (self.account.clone(), code.to_owned());
        on_app(async move { a.submit_two_factor_code(code).await })
    }

    pub fn new_mail(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        on_app(async move { a.resend_email_code().await })
    }

    pub fn options(&self) -> Result<LoginOptions, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.reload_login_options().await })
    }

    pub fn logout(&self) {
        let a = self.account.clone();
        on_app(async move { a.logout(false).await }).unwrap();
    }

    pub fn unsaved_password(&self) -> bool {
        let a = self.account.clone();
        on_app(async move { a.encryption_pending_passphrase().await }).unwrap()
    }

    pub fn link(&self, link: String) -> Result<LinkOutcome, FfiError> {
        let rk = self.rk.clone();
        on_app(async move { rk.handle_url(link).await })
    }

    pub fn prompt(&self) -> Option<TwoFactorPrompt> {
        self.account.state().login?.two_factor
    }

    pub fn wait_online(&self) {
        wait("the session", || {
            let s = self.account.state();
            s.phase == AccountPhase::SignedIn
                && s.connection == Connection::Online
                && s.sync == SyncStatus::Idle
        });
        let me = self.account.state().me.unwrap();
        assert_eq!(me.username.as_deref(), Some("maya"));
    }

    pub fn wait_signed_out(&self, reason: SignedOutReason) {
        let reason = Some(reason);
        wait("the end of the session", || {
            self.account.state().phase == AccountPhase::SignedOut { reason }
        });
    }
}

pub const REFUSED: Result<LoginOutcome, FfiError> = Err(FfiError::Unauthorized {
    rejection: AuthRejection::InvalidCredentials,
});
pub const TOO_MANY: Result<LoginOutcome, FfiError> = Err(FfiError::Unauthorized {
    rejection: AuthRejection::TwoFactorAttemptsExceeded,
});
pub const INVALID: Result<LoginOutcome, FfiError> = Err(FfiError::TwoFactorInvalid);
pub const SIGNED_IN: Result<LoginOutcome, FfiError> = Ok(LoginOutcome::SignedIn);
