//! Tests: a server that answers `POST login` and `POST logout` and tells
//! which came with whose token.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::Task;
use iced::futures::StreamExt;
use rocketchat::ServerUrl;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc};

/// One request: the endpoint, then the user id and the token of its headers.
pub type Seen = (String, String, String);

const PLENTY: usize = 1_000;

#[derive(Clone)]
struct Gates {
    logins: Arc<Semaphore>,
    logouts: Arc<Semaphore>,
    ended: Arc<AtomicUsize>,
    refusal: Refusal,
}

/// Status and body of the answer to every logout from now on.
type Refusal = Arc<Mutex<Option<(u16, &'static str)>>>;

pub struct LoginMock {
    pub url: ServerUrl,
    seen: mpsc::UnboundedReceiver<Seen>,
    /// A login is answered (as `U1` with token `T1`) with one of its permits.
    pub answers: Arc<Semaphore>,
    /// A logout is answered with one of its permits: there are plenty unless
    /// they are held ([`Self::hold_logouts`]).
    pub logouts: Arc<Semaphore>,
    /// How many logouts were answered.
    pub ended: Arc<AtomicUsize>,
    /// `None`: a logout succeeds.
    pub refusal: Refusal,
}

impl LoginMock {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, seen) = mpsc::unbounded_channel();
        let answers = Arc::new(Semaphore::new(0));
        let logouts = Arc::new(Semaphore::new(PLENTY));
        let ended = Arc::new(AtomicUsize::new(0));
        let gates = Gates {
            logins: answers.clone(),
            logouts: logouts.clone(),
            ended: ended.clone(),
            refusal: Arc::default(),
        };
        let refusal = gates.refusal.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, tx.clone(), gates.clone()));
            }
        });
        Self {
            url: ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            seen,
            answers,
            logouts,
            ended,
            refusal,
        }
    }

    /// Answers logouts only with permits added from now on.
    pub fn hold_logouts(&self) {
        self.logouts.forget_permits(PLENTY);
    }

    /// The next login or logout to arrive.
    pub async fn next(&mut self) -> Seen {
        tokio::time::timeout(Duration::from_secs(60), self.seen.recv())
            .await
            .expect("no request arrived")
            .unwrap()
    }

    /// Whatever came so far is not of interest.
    pub fn forget_seen(&mut self) {
        while self.seen.try_recv().is_ok() {}
    }

    /// No further one arrives (within a short while).
    pub async fn nothing_more(&mut self) {
        let more = tokio::time::timeout(Duration::from_millis(500), self.seen.recv()).await;
        assert!(more.is_err(), "unexpected request: {more:?}");
    }
}

async fn serve(mut stream: tokio::net::TcpStream, tx: mpsc::UnboundedSender<Seen>, gates: Gates) {
    let mut req = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&req[..head_end]).into_owned();
    let header = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default()
    };
    let len: usize = header("content-length").parse().unwrap_or(0);
    while req.len() < head_end + len {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let path = head.split(' ').nth(1).unwrap_or_default();
    let endpoint = path.trim_start_matches("/api/v1/").to_owned();
    // Pictures and the like are nobody's business here.
    if ["login", "logout"].contains(&endpoint.as_str()) {
        let _ = tx.send((
            endpoint.clone(),
            header("x-user-id"),
            header("x-auth-token"),
        ));
    }
    let (mut status, mut refused) = (200, "");
    let body = if endpoint == "login" {
        gates.logins.acquire().await.unwrap().forget();
        r#"{"status":"success","data":{"userId":"U1","authToken":"T1","me":{"_id":"U1","username":"u1"}}}"#
    } else {
        // As the server's logout.
        if endpoint == "logout" {
            gates.logouts.acquire().await.unwrap().forget();
            gates.ended.fetch_add(1, Ordering::SeqCst);
            if let Some((code, body)) = *gates.refusal.lock().unwrap() {
                status = code;
                refused = body;
            }
        }
        refused
    };
    let resp = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Runs `task` to its end in the background; gives the messages it produced.
pub fn run<M: Send + 'static>(task: Task<M>) -> tokio::task::JoinHandle<Vec<M>> {
    tokio::spawn(async move {
        let Some(stream) = iced_runtime::task::into_stream(task) else {
            return Vec::new();
        };
        stream
            .filter_map(|a| async move {
                match a {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect()
            .await
    })
}
