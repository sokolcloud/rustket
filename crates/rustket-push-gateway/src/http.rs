//! Inbound HTTP/1.1: one request per connection, answered with `Connection: close`.
//!
//! A deliberately small server on `httparse`: the request head is bounded in size,
//! header count and time; a body needs `Content-Length` (no chunked bodies) and is
//! read only when the handler asks for it, up to a limit and within a time.
//!
//! When every connection slot is taken, a new connection gets the slot of the oldest one
//! that has not shown the path secret ([`Lobby`]).

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::clock::Clock;
use crate::config::peer_allowed;
use crate::decision::{Fixed, Reply, Unavailable};
use crate::gateway::Gateway;
use crate::limits::{
    ACCEPT_AHEAD, ACCEPT_PAUSE, ANSWER_WRITE_TIMEOUT, LAST_ANSWERS, LINGER, MAX_BODY_BYTES,
    MAX_HEAD_BYTES, MAX_HEADERS, REFUSAL_REPORT_SECS, connection_cap, open_files,
};
use crate::totals::Throttle;

/// A parsed request head. No `Debug`: the path holds the secret and the header the
/// server's credential.
pub struct Head {
    pub method: String,
    pub path: String,
    /// The `Authorization` value as received, trailing white space included.
    pub authorization: Option<Vec<u8>>,
    pub content_length: Option<u64>,
    pub chunked: bool,
    pub expect_continue: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    /// The client closed or sent nothing usable before the head ended.
    Closed,
    TooLarge,
    Malformed,
}

/// Reads one request head. Bytes after it stay in `buf` from the returned offset.
pub async fn read_head<R: AsyncRead + Unpin>(
    io: &mut R,
    buf: &mut Vec<u8>,
) -> Result<(Head, usize), HeadError> {
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(parsed) = try_parse(buf)? {
            return Ok(parsed);
        }
        if buf.len() >= MAX_HEAD_BYTES {
            return Err(HeadError::TooLarge);
        }
        let want = chunk.len().min(MAX_HEAD_BYTES + 1 - buf.len());
        let n = io
            .read(&mut chunk[..want])
            .await
            .map_err(|_| HeadError::Closed)?;
        if n == 0 {
            return Err(HeadError::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn try_parse(buf: &[u8]) -> Result<Option<(Head, usize)>, HeadError> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut req = httparse::Request::new(&mut headers);
    let len = match req.parse(buf) {
        Ok(httparse::Status::Complete(len)) => len,
        Ok(httparse::Status::Partial) => {
            return if buf.len() > MAX_HEAD_BYTES {
                Err(HeadError::TooLarge)
            } else {
                Ok(None)
            };
        }
        Err(httparse::Error::TooManyHeaders) => return Err(HeadError::TooLarge),
        Err(_) => return Err(HeadError::Malformed),
    };
    if len > MAX_HEAD_BYTES {
        return Err(HeadError::TooLarge);
    }
    let method = req.method.ok_or(HeadError::Malformed)?.to_string();
    let path = req.path.ok_or(HeadError::Malformed)?.to_string();
    let mut head = Head {
        method,
        path,
        authorization: None,
        content_length: None,
        chunked: false,
        expect_continue: false,
    };
    let base = buf.as_ptr() as usize;
    for h in req.headers.iter() {
        if h.name.eq_ignore_ascii_case("authorization") {
            if head.authorization.is_some() {
                return Err(HeadError::Malformed);
            }
            // httparse drops trailing white space from a value; the relay forwards the
            // value exactly as it came (`Bearer ` with an empty token stays so).
            let start = h.value.as_ptr() as usize - base;
            let mut end = start + h.value.len();
            while end < len && (buf[end] == b' ' || buf[end] == b'\t') {
                end += 1;
            }
            head.authorization = Some(buf[start..end].to_vec());
        } else if h.name.eq_ignore_ascii_case("content-length") {
            if head.content_length.is_some()
                || h.value.is_empty()
                || !h.value.iter().all(u8::is_ascii_digit)
            {
                return Err(HeadError::Malformed);
            }
            let n = h.value.iter().try_fold(0u64, |acc, d| {
                acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
            });
            head.content_length = Some(n.unwrap_or(u64::MAX));
        } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
            head.chunked = true;
        } else if h.name.eq_ignore_ascii_case("expect") {
            head.expect_continue = h.value.eq_ignore_ascii_case(b"100-continue");
        }
    }
    Ok(Some((head, len)))
}

#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    TooLarge,
    LengthRequired,
    Timeout,
    Closed,
}

/// The request body, read on demand.
pub struct Body<'a, S> {
    io: &'a mut S,
    buffered: Vec<u8>,
    content_length: Option<u64>,
    chunked: bool,
    expect_continue: bool,
    /// Whether all of the body was read (nothing left to drain).
    pub(crate) complete: bool,
}

impl<'a, S: AsyncRead + AsyncWrite + Unpin> Body<'a, S> {
    pub fn new(io: &'a mut S, head: &Head, buffered: Vec<u8>) -> Self {
        let complete = head.content_length.unwrap_or(0) == 0 && !head.chunked;
        Self {
            io,
            buffered,
            content_length: head.content_length,
            chunked: head.chunked,
            expect_continue: head.expect_continue,
            complete,
        }
    }

    /// Reads the whole body if it is at most `limit` bytes, within `time`. A body over
    /// the limit is refused before any of it is read.
    pub async fn read(&mut self, limit: usize, time: Duration) -> Result<Vec<u8>, BodyError> {
        if self.chunked {
            return Err(BodyError::LengthRequired);
        }
        let Some(len) = self.content_length else {
            return Err(BodyError::LengthRequired);
        };
        if len > limit as u64 {
            return Err(BodyError::TooLarge);
        }
        let len = len as usize;
        let read = async {
            if self.expect_continue && self.buffered.is_empty() {
                self.io
                    .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                    .await
                    .map_err(|_| BodyError::Closed)?;
            }
            let mut body = std::mem::take(&mut self.buffered);
            body.truncate(len);
            let mut chunk = [0u8; 8192];
            while body.len() < len {
                let want = chunk.len().min(len - body.len());
                let n = self
                    .io
                    .read(&mut chunk[..want])
                    .await
                    .map_err(|_| BodyError::Closed)?;
                if n == 0 {
                    return Err(BodyError::Closed);
                }
                body.extend_from_slice(&chunk[..n]);
            }
            Ok(body)
        };
        let body = tokio::time::timeout(time, read)
            .await
            .map_err(|_| BodyError::Timeout)??;
        self.complete = true;
        Ok(body)
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

/// The bytes of an answer.
pub fn encode(reply: &Reply) -> Vec<u8> {
    let status = reply.status();
    // A status outside 100..=999 cannot be written; reqwest never yields one.
    let status = if (100..=999).contains(&status) {
        status
    } else {
        502
    };
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        reply.body().len()
    );
    if let Some(ct) = reply.content_type()
        && ct.bytes().all(|b| (0x20..0x7f).contains(&b))
    {
        out.push_str("Content-Type: ");
        out.push_str(ct);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(reply.body());
    out
}

/// Writes the answer; whether it went out whole.
async fn write_answer(stream: &mut TcpStream, reply: &Reply) -> bool {
    let written = tokio::time::timeout(ANSWER_WRITE_TIMEOUT, async {
        stream.write_all(&encode(reply)).await?;
        stream.flush().await?;
        stream.shutdown().await
    })
    .await;
    matches!(written, Ok(Ok(())))
}

/// Reads what the client still sends after its answer, up to a size and a time.
async fn linger(stream: &mut TcpStream) {
    let mut sink = [0u8; 8192];
    let mut left = MAX_BODY_BYTES * 2;
    let _ = tokio::time::timeout(LINGER, async {
        while left > 0 {
            match stream.read(&mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n),
            }
        }
    })
    .await;
}

async fn answer(stream: &mut TcpStream, reply: &Reply, drain: bool) {
    if write_answer(stream, reply).await && drain {
        linger(stream).await;
    }
}

/// The connections that have not shown the path secret: their head is not whole yet, or
/// it was refused and only what they still send is read. When no slot is free, the
/// oldest of them (by its accept) is asked to go.
#[derive(Default)]
struct Lobby {
    state: Mutex<LobbyState>,
    /// A guest came, or one that was asked has gone or stays.
    changed: Notify,
}

#[derive(Default)]
struct LobbyState {
    guests: BTreeMap<u64, Guest>,
    /// Asked and not decided yet.
    leaving: usize,
}

struct Guest {
    peer: IpAddr,
    ask: oneshot::Sender<Asked>,
}

/// Held by a guest that was asked to go, until its slot is free or its head turned out to
/// be whole.
struct Asked(Arc<Lobby>);

impl Drop for Asked {
    fn drop(&mut self) {
        self.0.state().leaving -= 1;
        self.0.changed.notify_one();
    }
}

/// A connection's place in the lobby, left with its drop.
struct Seat {
    lobby: Arc<Lobby>,
    id: u64,
    asked: oneshot::Receiver<Asked>,
}

impl Lobby {
    fn state(&self) -> MutexGuard<'_, LobbyState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `id` is the connection's number in the order of the accepts.
    fn enter(self: &Arc<Self>, id: u64, peer: IpAddr) -> Seat {
        let (ask, asked) = oneshot::channel();
        self.state().guests.insert(id, Guest { peer, ask });
        self.changed.notify_one();
        Seat {
            lobby: self.clone(),
            id,
            asked,
        }
    }

    /// Asks the oldest guest to go, unless `wanted` are leaving already; its address.
    fn ask_oldest(self: &Arc<Self>, wanted: usize) -> Option<IpAddr> {
        let guest = {
            let mut state = self.state();
            if state.leaving >= wanted {
                return None;
            }
            let (_, guest) = state.guests.pop_first()?;
            state.leaving += 1;
            guest
        };
        // With no lock held: a guest that has just left drops `Asked` here.
        let _ = guest.ask.send(Asked(self.clone()));
        Some(guest.peer)
    }
}

impl Seat {
    async fn asked(&mut self) -> Asked {
        match (&mut self.asked).await {
            Ok(asked) => asked,
            // The lobby drops a guest only by asking it or with its seat.
            Err(_) => std::future::pending().await,
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.lobby.state().guests.remove(&self.id);
    }
}

/// Before a connection is closed for a new one: whether the kernel holds the rest of its
/// head already. The runtime may not have reported those bytes yet, so the socket is
/// read directly. If not, the client is told 503: were it a Rocket.Chat server slow to
/// write its head, it tries that push again, but never one whose connection just closed.
fn last_look(stream: TcpStream, buf: &mut Vec<u8>) -> Option<(TcpStream, Head, usize)> {
    let mut stream = stream.into_std().ok()?;
    let mut chunk = [0u8; 4096];
    loop {
        // A partial head over the limit is an error, so this ends.
        if let Some((head, used)) = try_parse(buf).ok()? {
            return Some((TcpStream::from_std(stream).ok()?, head, used));
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    // Nothing was written before: it fits, or the client is gone.
                    let _ = stream.write(&encode(&Reply::unavailable(Unavailable::Busy)));
                }
                return None;
            }
        }
    }
}

/// The requests a stop waits for: those whose head had arrived when it came.
struct Work(watch::Sender<WorkState>);

#[derive(Default)]
struct WorkState {
    stopping: bool,
    open: usize,
}

struct InWork(Arc<Work>);

impl Work {
    /// `None` once a stop has begun.
    fn begin(self: &Arc<Self>) -> Option<InWork> {
        let mut begun = false;
        self.0.send_modify(|s| {
            if !s.stopping {
                s.open += 1;
                begun = true;
            }
        });
        begun.then(|| InWork(self.clone()))
    }

    /// Lets no further request begin; the number in work.
    fn stop(&self) -> usize {
        self.0.send_modify(|s| s.stopping = true);
        self.0.borrow().open
    }

    async fn ended(&self) {
        // The sender is `self`: the wait cannot fail.
        let _ = self.0.subscribe().wait_for(|s| s.open == 0).await;
    }
}

impl Drop for InWork {
    fn drop(&mut self) {
        self.0.0.send_modify(|s| s.open -= 1);
    }
}

/// What a connection needs of the service.
struct Shared {
    gateway: Arc<Gateway>,
    work: Arc<Work>,
    lobby: Arc<Lobby>,
}

enum Arrived {
    Head(Result<Result<(Head, usize), HeadError>, tokio::time::error::Elapsed>),
    Asked(Asked),
}

async fn serve_connection(
    mut stream: TcpStream,
    peer: IpAddr,
    shared: Arc<Shared>,
    mut seat: Seat,
    permit: OwnedSemaphorePermit,
    mut force: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    let gateway = &shared.gateway;
    let limits = gateway.limits().clone();
    let id = seat.id;
    let mut buf = Vec::with_capacity(1024);
    let arrived = tokio::select! {
        biased;
        head = tokio::time::timeout(limits.head_read_timeout, read_head(&mut stream, &mut buf)) => {
            Arrived::Head(head)
        }
        asked = seat.asked() => Arrived::Asked(asked),
    };
    let (head, used) = match arrived {
        Arrived::Head(Ok(Ok(h))) => h,
        Arrived::Head(Ok(Err(e @ (HeadError::TooLarge | HeadError::Malformed)))) => {
            let fixed = if e == HeadError::TooLarge {
                Fixed::HeadersTooLarge
            } else {
                Fixed::BadRequest
            };
            refuse(stream, &Reply::fixed_status(fixed), seat, permit).await;
            return;
        }
        // Closed, or the head did not arrive in time: close without an answer.
        Arrived::Head(Ok(Err(HeadError::Closed)) | Err(_)) => return,
        Arrived::Asked(asked) => match last_look(stream, &mut buf) {
            Some((whole, head, used)) => {
                stream = whole;
                drop(asked);
                (head, used)
            }
            None => {
                // The slot is free before `serve` hears of it.
                drop(permit);
                drop(asked);
                return;
            }
        },
    };
    // From here on the connection is not closed for another one.
    drop(seat);
    let Some(_in_work) = shared.work.begin() else {
        // Stopping: the server tries again (but for a call), unlike a refused connection.
        let reply = Reply::unavailable(Unavailable::Stopping);
        answer(&mut stream, &reply, true).await;
        return;
    };
    let deadline = Instant::now() + limits.request_deadline;
    let rest = buf.split_off(used);
    let mut body = Body::new(&mut stream, &head, rest);
    // At the end of a stop's grace the request is answered 503 rather than cut.
    let forced = async {
        let _ = force.wait_for(|f| *f).await;
    };
    let (reply, drain) = tokio::select! {
        reply = gateway.handle(peer, &head, &mut body, deadline) => {
            let drain = !body.complete;
            (reply, drain)
        }
        _ = forced => (Reply::unavailable(Unavailable::Stopping), true),
    };
    // With its body unread, a 404 is the gateway's own: a wrong secret or path.
    let guest = reply.status() == 404 || head.path == "/healthz";
    if drain && guest {
        let seat = shared.lobby.enter(id, peer);
        refuse(stream, &reply, seat, permit).await;
    } else {
        answer(&mut stream, &reply, drain).await;
    }
}

/// Answers a connection without the path secret. While the rest of its request is read,
/// its slot goes to a new connection that needs it.
async fn refuse(
    mut stream: TcpStream,
    reply: &Reply,
    mut seat: Seat,
    permit: OwnedSemaphorePermit,
) {
    if !write_answer(&mut stream, reply).await {
        return;
    }
    let asked = tokio::select! {
        biased;
        asked = seat.asked() => Some(asked),
        _ = linger(&mut stream) => None,
    };
    drop(stream);
    drop(permit);
    drop(asked);
}

/// Counts refusals (peers outside `allow_from`, failed accepts) and logs them at most
/// once per interval, each line naming only the one peer at hand.
struct Refusals {
    clock: Arc<dyn Clock>,
    throttle: Throttle,
}

impl Refusals {
    fn note(&mut self, what: &'static str, peer: Option<IpAddr>, kind: Option<std::io::ErrorKind>) {
        let Some(skipped) = self.throttle.note(self.clock.mono(), REFUSAL_REPORT_SECS) else {
            return;
        };
        let count = skipped + 1;
        match (peer, kind) {
            (Some(peer), _) => tracing::warn!(%peer, count, "{what}"),
            (None, Some(kind)) => tracing::warn!(?kind, count, "{what}"),
            (None, None) => tracing::warn!(count, "{what}"),
        }
    }
}

/// Serves until `shutdown` resolves. Then requests in work may end for at most the
/// grace period, and what is left of them is answered 503. The port stays open
/// meanwhile and every request that comes is answered 503 at once: Rocket.Chat tries
/// that again (all but a push for an incoming call), a refused connection never.
///
/// At the cap of connections up to `ACCEPT_AHEAD` more are accepted, and each gets the
/// slot of the oldest one that has not shown the path secret. If all have, they wait until
/// one closes, and those after them wait in the listen backlog. The cap is lower when the
/// process may open few files.
pub async fn serve<F>(listener: TcpListener, gateway: Arc<Gateway>, shutdown: F)
where
    F: Future<Output = ()>,
{
    serve_from(listener, gateway, shutdown).await;
}

/// Where connections come from: the listener, or a test's stand-in.
trait Accept {
    fn local_addr(&self) -> std::io::Result<SocketAddr>;
    fn poll_accept(&self, cx: &mut Context<'_>) -> Poll<std::io::Result<(TcpStream, SocketAddr)>>;
}

impl Accept for TcpListener {
    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        TcpListener::local_addr(self)
    }

    fn poll_accept(&self, cx: &mut Context<'_>) -> Poll<std::io::Result<(TcpStream, SocketAddr)>> {
        TcpListener::poll_accept(self, cx)
    }
}

/// Whether an accept failed for want of files or memory. Every other error belongs to
/// the one connection (Linux hands a new socket's pending network errors to `accept`),
/// so its peer must not be able to hold up the others.
fn out_of_resources(e: &std::io::Error) -> bool {
    /// ENOMEM, ENFILE, EMFILE, ENOBUFS.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const CODES: [i32; 4] = [12, 23, 24, 105];
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    const CODES: [i32; 4] = [12, 23, 24, 55];
    /// WSAEMFILE, WSAENOBUFS.
    #[cfg(windows)]
    const CODES: [i32; 2] = [10024, 10055];
    e.kind() == std::io::ErrorKind::OutOfMemory
        || e.raw_os_error().is_some_and(|c| CODES.contains(&c))
}

/// Errors of single connections passed over in the backlog at the end of a stop.
const BACKLOG_ERRORS: usize = 128;

/// The next connection that is in the backlog already.
async fn next_in_backlog<L: Accept>(listener: &L) -> Option<(TcpStream, SocketAddr)> {
    for _ in 0..BACKLOG_ERRORS {
        match std::future::poll_fn(|cx| Poll::Ready(listener.poll_accept(cx))).await {
            Poll::Ready(Ok(accepted)) => return Some(accepted),
            Poll::Ready(Err(e)) if !out_of_resources(&e) => {}
            _ => return None,
        }
    }
    None
}

async fn serve_from<L, F>(listener: L, gateway: Arc<Gateway>, shutdown: F)
where
    L: Accept,
    F: Future<Output = ()>,
{
    let limits = gateway.limits().clone();
    let allow = gateway.config().allow_from.clone();
    if let Ok(addr) = listener.local_addr()
        && !addr.ip().is_loopback()
    {
        tracing::warn!(
            "the listen address is not loopback: keep its port reachable by the Rocket.Chat server only"
        );
    }
    let files = open_files();
    let cap = files.map_or(limits.max_connections, |files| {
        connection_cap(limits.max_connections, files)
    });
    if let Some(files) = files
        && cap < limits.max_connections
    {
        tracing::info!(
            files,
            connections = cap,
            "the limit of open files is low: fewer connections at once"
        );
    }
    let connections = Arc::new(Semaphore::new(cap));
    let (force_tx, force_rx) = watch::channel(false);
    let mut refused = Refusals {
        clock: gateway.clock().clone(),
        throttle: Throttle::default(),
    };
    let mut failed = Refusals {
        clock: gateway.clock().clone(),
        throttle: Throttle::default(),
    };
    let mut evicted = Refusals {
        clock: gateway.clock().clone(),
        throttle: Throttle::default(),
    };
    let mut tasks = JoinSet::new();
    let work = Arc::new(Work(watch::Sender::new(WorkState::default())));
    let lobby = Arc::new(Lobby::default());
    let shared = Arc::new(Shared {
        gateway: gateway.clone(),
        work: work.clone(),
        lobby: lobby.clone(),
    });
    let mut next_id = 0u64;
    let mut connection = |stream: TcpStream, peer: IpAddr, permit: OwnedSemaphorePermit| {
        let seat = lobby.enter(next_id, peer);
        next_id += 1;
        serve_connection(stream, peer, shared.clone(), seat, permit, force_rx.clone())
    };
    // Accepted without a slot, in their order.
    let mut waiting: VecDeque<(TcpStream, IpAddr)> = VecDeque::new();
    let mut stop = Stop::No;
    tokio::pin!(shutdown);
    loop {
        while !waiting.is_empty()
            && let Ok(permit) = connections.clone().try_acquire_owned()
            && let Some((stream, peer)) = waiting.pop_front()
        {
            tasks.spawn(connection(stream, peer, permit));
        }
        while let Some(guest) = lobby.ask_oldest(waiting.len()) {
            evicted.note(
                "every connection is taken: closing the oldest without a valid request",
                Some(guest.to_canonical()),
                None,
            );
        }
        // Once the old requests have ended, the port stays open while late answers have
        // their linger: a connection that sends nothing must not close it early.
        if matches!(stop, Stop::Linger(_)) && tasks.is_empty() {
            break;
        }
        tokio::select! {
            _ = &mut shutdown, if stop == Stop::No => {
                stop = Stop::Grace(Instant::now() + limits.shutdown_grace);
                let open = work.stop();
                if open > 0 {
                    tracing::info!(in_work = open, "stopping: new requests are answered 503");
                }
            }
            _ = work.ended(), if stop.waits_for_work() => {
                // A forced stop has used its time.
                let linger = if matches!(stop, Stop::Forced(_)) { Duration::ZERO } else { LINGER };
                stop = Stop::Linger(Instant::now() + linger);
            }
            _ = tokio::time::sleep_until(stop.until()), if stop != Stop::No => match stop {
                Stop::Grace(_) => {
                    let open = work.0.borrow().open;
                    tracing::warn!(open, "stop: answering requests still in work 503");
                    let _ = force_tx.send(true);
                    stop = Stop::Forced(Instant::now() + ANSWER_WRITE_TIMEOUT + LINGER);
                }
                _ => break,
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            // The slot itself is taken at the top of the loop.
            _ = connections.acquire(), if !waiting.is_empty() => {}
            _ = lobby.changed.notified(), if !waiting.is_empty() => {}
            accepted = std::future::poll_fn(|cx| listener.poll_accept(cx)), if waiting.len() < ACCEPT_AHEAD => match accepted {
                Ok((stream, peer)) => {
                    if !peer_allowed(allow.as_deref(), peer.ip()) {
                        // The line first: who sees the connection end finds it in the log.
                        refused.note("refused a peer outside allow_from", Some(peer.ip().to_canonical()), None);
                        drop(stream);
                        continue;
                    }
                    waiting.push_back((stream, peer.ip()));
                }
                Err(e) => {
                    failed.note("accept failed", None, Some(e.kind()));
                    if out_of_resources(&e) {
                        // A guest that goes gives its file back.
                        lobby.ask_oldest(waiting.len() + 1);
                        let _ = tokio::time::timeout(ACCEPT_PAUSE, lobby.changed.notified()).await;
                    }
                }
            },
        }
    }
    // Closing the port resets the connections still in its backlog: take them first.
    while let Ok(permit) = connections.clone().try_acquire_owned() {
        if let Some((stream, peer)) = waiting.pop_front() {
            tasks.spawn(connection(stream, peer, permit));
            continue;
        }
        let Some((stream, peer)) = next_in_backlog(&listener).await else {
            break;
        };
        if peer_allowed(allow.as_deref(), peer.ip()) {
            tasks.spawn(connection(stream, peer.ip(), permit));
        }
    }
    drop(listener);
    // The last answers are written; a connection that sent no request is not waited for.
    let rest = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(LAST_ANSWERS, rest).await.is_err() {
        tasks.abort_all();
    }
}

/// How far a stop has come, each step with its end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    No,
    /// The requests that were in work may end.
    Grace(Instant),
    /// They are being answered 503.
    Forced(Instant),
    /// They have ended; late answers may be read.
    Linger(Instant),
}

impl Stop {
    fn waits_for_work(self) -> bool {
        matches!(self, Stop::Grace(_) | Stop::Forced(_))
    }

    fn until(self) -> Instant {
        match self {
            Stop::No => Instant::now(),
            Stop::Grace(t) | Stop::Forced(t) | Stop::Linger(t) => t,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &[u8]) -> Result<Option<(Head, usize)>, HeadError> {
        try_parse(raw)
    }

    #[test]
    fn authorization_keeps_trailing_space() {
        let raw = b"POST /x HTTP/1.1\r\nAuthorization: Bearer \r\nContent-Length: 2\r\n\r\n{}";
        let (h, used) = parse(raw).expect("ok").expect("complete");
        assert_eq!(h.authorization.as_deref(), Some(&b"Bearer "[..]));
        assert_eq!(h.content_length, Some(2));
        assert_eq!(&raw[used..], b"{}");
        let raw = b"POST /x HTTP/1.1\r\nAuthorization: Bearer abc\r\n\r\n";
        let (h, _) = parse(raw).expect("ok").expect("complete");
        assert_eq!(h.authorization.as_deref(), Some(&b"Bearer abc"[..]));
    }

    #[test]
    fn content_length_rules() {
        for bad in [
            &b"POST /x HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n"[..],
            b"POST /x HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"POST /x HTTP/1.1\r\nContent-Length: 1 2\r\n\r\n",
            b"POST /x HTTP/1.1\r\nAuthorization: a\r\nAuthorization: b\r\n\r\n",
        ] {
            assert_eq!(parse(bad).err(), Some(HeadError::Malformed));
        }
        let (h, _) = parse(b"POST /x HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n")
            .expect("ok")
            .expect("complete");
        assert_eq!(h.content_length, Some(u64::MAX));
        let (h, _) = parse(b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
            .expect("ok")
            .expect("complete");
        assert!(h.chunked);
    }

    #[test]
    fn head_bounds() {
        assert!(
            parse(b"POST /x HTTP/1.1\r\nA: b\r\n")
                .expect("partial")
                .is_none()
        );
        let mut many = b"GET / HTTP/1.1\r\n".to_vec();
        for i in 0..=MAX_HEADERS {
            many.extend_from_slice(format!("X-{i}: v\r\n").as_bytes());
        }
        many.extend_from_slice(b"\r\n");
        assert_eq!(parse(&many).err(), Some(HeadError::TooLarge));
        let mut big = b"GET / HTTP/1.1\r\nX: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD_BYTES));
        assert_eq!(parse(&big).err(), Some(HeadError::TooLarge));
    }

    /// The runtime here has no turn between the client's write and the look.
    #[tokio::test]
    async fn the_last_look_finds_a_head_the_runtime_has_not_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        for (rest, whole) in [("st: x\r\n\r\n", true), ("st: x\r\n", false)] {
            let mut client = std::net::TcpStream::connect(addr).expect("connect");
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut buf = Vec::new();
            client.write_all(b"GET /a HTTP/1.1\r\nHo").expect("part");
            while buf.is_empty() {
                stream.read_buf(&mut buf).await.expect("read");
            }
            // the socket is empty, and the runtime knows it
            assert!(stream.try_read(&mut [0u8]).is_err());
            client.write_all(rest.as_bytes()).expect("rest");
            assert!(stream.try_read(&mut [0u8]).is_err(), "not reported yet");
            let stream = stream.into_std().expect("std");
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !matches!(stream.peek(&mut [0u8; 64]), Ok(n) if n == rest.len()) {
                assert!(std::time::Instant::now() < deadline, "the rest arrives");
                std::thread::sleep(Duration::from_millis(1));
            }
            let stream = TcpStream::from_std(stream).expect("tokio");
            let found = last_look(stream, &mut buf);
            assert_eq!(found.is_some(), whole);
            if !whole {
                let mut told = String::new();
                client.read_to_string(&mut told).expect("told, then closed");
                assert!(told.starts_with("HTTP/1.1 503 "), "{told}");
            }
            if let Some((mut stream, head, used)) = found {
                assert_eq!((&head.path[..], used), ("/a", buf.len()));
                // and the stream still works
                client.write_all(b"b").expect("body");
                let mut body = [0u8];
                stream.read_exact(&mut body).await.expect("body");
                assert_eq!(&body, b"b");
            }
        }
    }

    /// A listener whose first accepts fail as when a peer broke its connection.
    struct Failing {
        listener: TcpListener,
        left: std::sync::atomic::AtomicUsize,
    }

    impl Accept for Failing {
        fn local_addr(&self) -> std::io::Result<SocketAddr> {
            self.listener.local_addr()
        }

        fn poll_accept(
            &self,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<(TcpStream, SocketAddr)>> {
            use std::sync::atomic::Ordering::Relaxed;
            let left = self.left.load(Relaxed);
            if left > 0 {
                self.left.store(left - 1, Relaxed);
                return Poll::Ready(Err(std::io::ErrorKind::ConnectionAborted.into()));
            }
            self.listener.poll_accept(cx)
        }
    }

    fn gateway(limits: crate::Limits) -> Arc<Gateway> {
        let config = crate::Config::from_toml(
            "listen = \"127.0.0.1:0\"\npath_secret = \"0123456789012345678901234567890123456789\"",
        )
        .expect("config");
        let clock = Arc::new(crate::clock::SystemClock);
        Arc::new(Gateway::new(config, limits, clock).expect("gateway"))
    }

    /// A process whose files are used up by two connections, until one of them is closed.
    struct Full {
        listener: TcpListener,
        accepted: std::sync::atomic::AtomicUsize,
        freed: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Accept for Full {
        fn local_addr(&self) -> std::io::Result<SocketAddr> {
            self.listener.local_addr()
        }

        fn poll_accept(
            &self,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<(TcpStream, SocketAddr)>> {
            use std::sync::atomic::Ordering::SeqCst;
            if self.accepted.load(SeqCst) == 2 && !self.freed.load(SeqCst) {
                let emfile = if cfg!(windows) { 10024 } else { 24 };
                return Poll::Ready(Err(std::io::Error::from_raw_os_error(emfile)));
            }
            let accepted = self.listener.poll_accept(cx);
            if matches!(accepted, Poll::Ready(Ok(_))) {
                self.accepted.fetch_add(1, SeqCst);
            }
            accepted
        }
    }

    /// Below the cap: the files run out first.
    #[tokio::test]
    async fn want_of_files_closes_the_oldest_silent_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let freed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let full = Full {
            listener,
            accepted: 0.into(),
            freed: freed.clone(),
        };
        let limits = crate::Limits {
            head_read_timeout: Duration::from_secs(600),
            ..crate::Limits::default()
        };
        let served = tokio::spawn(serve_from(full, gateway(limits), std::future::pending()));
        let all = async {
            let mut oldest = TcpStream::connect(addr).await.expect("connect");
            let _second = TcpStream::connect(addr).await.expect("connect");
            let mut next = TcpStream::connect(addr).await.expect("connect");
            let mut told = Vec::new();
            oldest.read_to_end(&mut told).await.expect("told");
            assert!(told.starts_with(b"HTTP/1.1 503 "));
            freed.store(true, std::sync::atomic::Ordering::SeqCst);
            next.write_all(b"GET /healthz HTTP/1.1\r\n\r\n")
                .await
                .expect("request");
            let mut out = Vec::new();
            next.read_to_end(&mut out).await.expect("answer");
            assert!(out.starts_with(b"HTTP/1.1 200"));
        };
        tokio::time::timeout(Duration::from_secs(20), all)
            .await
            .expect("in time");
        served.abort();
    }

    #[tokio::test]
    async fn a_peer_error_does_not_end_the_last_sweep() {
        use std::sync::atomic::Ordering::Relaxed;
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let failing = Failing {
            listener,
            left: usize::MAX.into(),
        };
        // an error that does not end is given up
        assert!(next_in_backlog(&failing).await.is_none());
        let client = TcpStream::connect(addr).await.expect("connect");
        let swept = async {
            loop {
                failing.left.store(3, Relaxed);
                if let Some((_, peer)) = next_in_backlog(&failing).await {
                    break peer;
                }
                // the runtime has not heard of the connection yet
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let peer = tokio::time::timeout(Duration::from_secs(10), swept)
            .await
            .expect("found behind the errors");
        assert_eq!(peer, client.local_addr().expect("addr"));
    }

    #[tokio::test]
    async fn a_peer_error_does_not_pause_accept() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        // with the pause after each of them: 100 s
        let failing = Failing {
            listener,
            left: 2000.into(),
        };
        let served = tokio::spawn(serve_from(
            failing,
            gateway(crate::Limits::default()),
            std::future::pending(),
        ));
        let mut out = Vec::new();
        let asked = async {
            let mut s = TcpStream::connect(addr).await.expect("connect");
            s.write_all(b"GET /healthz HTTP/1.1\r\n\r\n")
                .await
                .expect("request");
            s.read_to_end(&mut out).await.expect("answer");
        };
        tokio::time::timeout(Duration::from_secs(20), asked)
            .await
            .expect("in time");
        assert!(out.starts_with(b"HTTP/1.1 200"));
        served.abort();
    }

    #[test]
    fn only_want_of_files_or_memory_pauses_accept() {
        use std::io::{Error, ErrorKind};
        #[cfg(target_os = "linux")]
        let (pause, go_on) = (
            [12, 23, 24, 105],
            // EPERM, EPROTO, EOPNOTSUPP, ENETDOWN, ENETUNREACH, ECONNABORTED, ECONNRESET,
            // ETIMEDOUT, EHOSTDOWN, EHOSTUNREACH
            [1, 71, 95, 100, 101, 103, 104, 110, 112, 113],
        );
        #[cfg(target_os = "macos")]
        let (pause, go_on) = ([12, 23, 24, 55], [22, 53, 54]);
        #[cfg(windows)]
        let (pause, go_on) = ([10024, 10055], [10053, 10054]);
        for code in pause {
            assert!(out_of_resources(&Error::from_raw_os_error(code)), "{code}");
        }
        for code in go_on {
            assert!(!out_of_resources(&Error::from_raw_os_error(code)), "{code}");
        }
        assert!(out_of_resources(&ErrorKind::OutOfMemory.into()));
        assert!(!out_of_resources(&ErrorKind::ConnectionAborted.into()));
    }

    #[test]
    fn encode_writes_close_and_length() {
        let r = Reply::ok_text("ok");
        let s = String::from_utf8(encode(&r)).expect("utf8");
        assert!(s.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(s.contains("Content-Length: 2\r\nConnection: close\r\n"));
        assert!(s.ends_with("\r\n\r\nok"));
    }
}
