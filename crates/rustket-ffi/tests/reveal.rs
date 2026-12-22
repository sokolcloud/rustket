//! Showing a message (`Room.reveal`) against the mock server of
//! `support/mock_rc.rs`, with the rooms and the history store of
//! `support/rooms.rs`. Each history page a test waits on is held behind the
//! store's gate (`RoomsMock::history_gate`) until the test lets it go.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use rustket_ffi::{FfiError, MessageBody, Reveal, Room};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, WAIT};
use support::proxied;
use support::rooms::*;

const HISTORY: &str = "/api/v1/rooms.history";
const THREAD_PAGES: &str = "/api/v1/chat.getThreadMessages";

/// Requests a seek waits for at most (the first page is not the seek's).
const SEEK: usize = 100;

/// The history requests of room `rid` so far.
fn pages(s: &Setup, rid: &str) -> usize {
    s.mock
        .requests_to("GET", HISTORY)
        .iter()
        .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
        .count()
}

/// Holds the next history reply; returns its gate.
fn hold(s: &Setup) -> Gate {
    let g = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(g.clone());
    g
}

/// Starts `fut` on this thread (a facade call sends its command at the
/// first poll) and finishes it on a thread of its own; its result comes on
/// the channel.
fn begin<T: Send + 'static>(
    fut: impl Future<Output = Result<T, FfiError>> + Send + 'static,
) -> Receiver<Result<T, FfiError>> {
    let mut fut: Pin<Box<dyn Future<Output = Result<T, FfiError>> + Send>> = Box::pin(fut);
    let (tx, rx) = std::sync::mpsc::channel();
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(r) => {
            let _ = tx.send(r);
        }
        Poll::Pending => {
            std::thread::spawn(move || {
                let r = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .block_on(fut);
                let _ = tx.send(r);
            });
        }
    }
    rx
}

/// `Room.reveal`, started now (see [`begin`]).
fn start(room: &Arc<Room>, id: &str, ts: Option<i64>) -> Receiver<Result<Reveal, FfiError>> {
    let (r, id) = (room.clone(), id.to_owned());
    begin(async move { r.reveal(id, ts).await })
}

/// `Room.reveal`, waited for.
fn reveal(room: &Arc<Room>, id: &str, ts: Option<i64>) -> Result<Reveal, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("reveal", async move { r.reveal(id, ts).await })
}

/// [`reveal`] of a message behind many pages, waited for as long as `steps`
/// allows.
fn reveal_far(
    steps: Steps<impl Fn() -> usize>,
    room: &Arc<Room>,
    id: &str,
    ts: Option<i64>,
) -> Result<Reveal, FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    steps.call("reveal", async move { r.reveal(id, ts).await })
}

/// A command after the ones sent before it: once it answered, the actor has
/// taken those (commands are taken in order) and ended their batch.
fn sync(room: &Arc<Room>) {
    let r = room.clone();
    call("draft", async move { r.draft().await }).unwrap();
}

fn answer<T: std::fmt::Debug>(rx: &Receiver<Result<T, FfiError>>) -> Result<T, FfiError> {
    rx.recv_timeout(WAIT).expect("an answer")
}

/// A handle of `rid` whose first page is in.
fn opened(s: &Setup, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    (room, obs)
}

/// `n` messages of `rid` from bob, one a second from `T0`, ids `{rid}-m{i}`.
fn history(rid: &str, n: usize) -> Vec<(i64, serde_json::Value)> {
    (0..n)
        .map(|i| {
            let ts = T0 + i as i64 * 1000;
            (ts, message(rid, &mid(rid, i), ts, (BOB, "bob"), "h"))
        })
        .collect()
}

/// A loaded message is shown at once, without a request.
#[test]
fn a_loaded_message_is_shown_at_once() {
    if proxied() {
        return;
    }
    let s = setup("reveal-loaded");
    let (room, _obs) = opened(&s, MAIN);
    let id = mid(MAIN, 100);
    assert_eq!(reveal(&room, &id, Some(T0 + 100_000)), Ok(Reveal::Shown));
    assert_eq!(reveal(&room, &id, None), Ok(Reveal::Shown));
    assert!(row(&room.snapshot(), &id).is_some());
    assert_eq!(pages(&s, MAIN), 1);
}

/// The first message of 120 is on the third page: two pages are asked,
/// one at a time, and the answer comes after the timeline that holds its
/// row was published.
#[test]
fn found_on_the_third_page() {
    if proxied() {
        return;
    }
    let s = setup("reveal-third");
    let (room, _obs) = opened(&s, MAIN);
    let second = hold(&s);
    let id = mid(MAIN, 0);
    let rx = start(&room, &id, Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    let third = hold(&s);
    second.open();
    wait_until("the third page", || pages(&s, MAIN) == 3);
    // The third page is held: no answer can have come.
    assert_eq!(rx.try_recv().err(), Some(TryRecvError::Empty));
    third.open();
    assert_eq!(answer(&rx), Ok(Reveal::Shown));
    let t = room.snapshot();
    assert!(
        row(&t, &id).is_some(),
        "the row is published before the answer"
    );
    assert!(!t.has_more_before);
    assert_eq!(pages(&s, MAIN), 3);
}

/// A message that is not where its time says: `NotLoaded` once the oldest
/// loaded message is older than its time, at once when it is already.
#[test]
fn the_time_reached_without_the_message() {
    if proxied() {
        return;
    }
    let s = setup("reveal-time");
    let (room, _obs) = opened(&s, MAIN);
    assert_eq!(
        reveal(&room, "f7-none", Some(T0 + 100_500)),
        Ok(Reveal::NotLoaded)
    );
    assert_eq!(pages(&s, MAIN), 1);
    // One page brings the oldest loaded message to T0 + 21 s.
    assert_eq!(
        reveal(&room, "f7-none", Some(T0 + 30_000)),
        Ok(Reveal::NotLoaded)
    );
    assert_eq!(pages(&s, MAIN), 2);
}

/// Without a time, a message nowhere is looked for to the room's start.
#[test]
fn no_more_history() {
    if proxied() {
        return;
    }
    let s = setup("reveal-start");
    let (room, _obs) = opened(&s, MAIN);
    assert_eq!(reveal(&room, "f7-none", None), Ok(Reveal::NotLoaded));
    assert_eq!(pages(&s, MAIN), 3);
    assert!(!room.snapshot().has_more_before);
    // At the start: nothing more is asked.
    assert_eq!(reveal(&room, "f7-none", None), Ok(Reveal::NotLoaded));
    assert_eq!(pages(&s, MAIN), 3);
}

/// At most 20 pages: a message older than that is `NotLoaded`, and no
/// further page is asked.
#[test]
fn the_cap_of_twenty_pages() {
    if proxied() {
        return;
    }
    let s = setup("reveal-cap");
    // 49 new messages a page: 2,000 are more than 21 pages.
    s.rooms
        .history
        .lock()
        .unwrap()
        .insert(QUIET.to_owned(), history(QUIET, 2000));
    let (room, _obs) = opened(&s, QUIET);
    assert_eq!(reveal(&room, "f7-none", None), Ok(Reveal::NotLoaded));
    assert_eq!(pages(&s, QUIET), 21);
    let t = room.snapshot();
    assert!(t.has_more_before && !t.loading_before);
    // A bounded window in which no further page may start.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pages(&s, QUIET), 21);
}

/// `n` thread replies of THREADS to its message 0, one a second from `t0`,
/// ids `f7-r{i}`.
fn replies(n: usize, t0: i64) -> Vec<(i64, serde_json::Value)> {
    let parent = mid(THREADS, 0);
    (0..n)
        .map(|i| {
            let ts = t0 + i as i64 * 1000;
            let mut m = message(THREADS, &format!("f7-r{i:05}"), ts, (BOB, "bob"), "r");
            m["tmid"] = json!(parent);
            (ts, m)
        })
        .collect()
}

/// 10 top-level messages, under them `n` thread replies, under those (when
/// given) the message `f7-old`, as THREADS' history.
fn hidden_history(s: &Setup, n: usize, old: bool) {
    let mut h = Vec::new();
    if old {
        h.push((
            T0 - 1000,
            message(THREADS, "f7-old", T0 - 1000, (BOB, "bob"), "o"),
        ));
    }
    h.extend(replies(n, T0));
    for i in 0..10 {
        let ts = T0 + 10_000_000 + i as i64 * 1000;
        h.push((
            ts,
            message(THREADS, &format!("f7-t{i}"), ts, (BOB, "bob"), "t"),
        ));
    }
    s.rooms
        .history
        .lock()
        .unwrap()
        .insert(THREADS.to_owned(), h);
}

/// Lets requests go one at a time, each held until the next is asked,
/// until `until` requests were made (counted by `made`); `rx` is not
/// answered meanwhile. Returns the gate holding request `until`.
fn walk<T: std::fmt::Debug>(
    mut gate: Gate,
    hold_next: impl Fn() -> Gate,
    made: impl Fn() -> usize,
    from: usize,
    until: usize,
    rx: &Receiver<Result<T, FfiError>>,
) -> Gate {
    for k in from..until {
        wait_until("the next page", || made() >= k);
        assert!(
            matches!(rx.try_recv(), Err(TryRecvError::Empty)),
            "answered at request {k}"
        );
        let next = hold_next();
        gate.open();
        gate = next;
    }
    wait_until("the last page", || made() >= until);
    gate
}

/// Pages that show nothing (thread replies) follow one another by
/// themselves; as on the desktop they do not count toward the seek's 20
/// pages: it waits for them, here to the start of the room. Seen to catch:
/// counting every request toward the 20 (the slice's first rule; the seek
/// answered after 21 requests).
#[test]
fn pages_that_show_nothing_do_not_count() {
    if proxied() {
        return;
    }
    let s = setup("reveal-empty");
    hidden_history(&s, 3000, false);
    let (room, _obs) = opened(&s, THREADS);
    assert_eq!(pages(&s, THREADS), 1);
    let gate = hold(&s);
    let rx = start(&room, "f7-none", None);
    let gate = walk(gate, || hold(&s), || pages(&s, THREADS), 2, 40, &rx);
    // The rest goes at once.
    gate.open();
    let steps = Steps::new(1 + SEEK, || pages(&s, THREADS));
    assert_eq!(steps.answer("reveal", &rx), Ok(Ok(Reveal::NotLoaded)));
    assert!(!room.snapshot().has_more_before);
}

/// The reviewer's case: ten top-level messages, 40 pages of thread replies
/// only, then the wanted message: shown, as the desktop shows it. Seen to
/// catch: counting the pages that showed nothing (`NotLoaded` after 21).
#[test]
fn a_message_behind_forty_pages_of_thread_replies() {
    if proxied() {
        return;
    }
    let s = setup("reveal-forty");
    hidden_history(&s, 2000, true);
    let (room, _obs) = opened(&s, THREADS);
    let steps = Steps::new(1 + SEEK, || pages(&s, THREADS));
    assert_eq!(
        reveal_far(steps, &room, "f7-old", Some(T0 - 1000)),
        Ok(Reveal::Shown)
    );
    assert!(row(&room.snapshot(), "f7-old").is_some());
    assert!(pages(&s, THREADS) > 21);
}

/// The second bound: the seek waits for at most 100 requests of its room,
/// whoever asked for them; when a further one is in flight it answers
/// `NotLoaded`. Seen to catch: no bound on the wait (`look` waiting while
/// `loading_before` whatever the count).
#[test]
fn the_wait_is_bounded() {
    if proxied() {
        return;
    }
    let s = setup("reveal-bounded");
    hidden_history(&s, 6000, false);
    let (room, _obs) = opened(&s, THREADS);
    let gate = hold(&s);
    let rx = start(&room, "f7-none", None);
    // Requests 2 to 101 are the seek's 100; the 102nd is held.
    let gate = walk(gate, || hold(&s), || pages(&s, THREADS), 2, 102, &rx);
    assert_eq!(answer(&rx), Ok(Reveal::NotLoaded));
    assert_eq!(pages(&s, THREADS), 102);
    gate.open();
}

/// A failed page ends the seek with its error (also shown as the
/// timeline's `history_error`); another reveal retries it.
#[test]
fn a_failed_page_ends_it() {
    if proxied() {
        return;
    }
    let s = setup("reveal-fail");
    let (room, obs) = opened(&s, MAIN);
    s.rooms
        .history_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let id = mid(MAIN, 0);
    let r = reveal(&room, &id, Some(T0));
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    assert!(room.snapshot().history_error.is_some());
    assert_eq!(reveal(&room, &id, Some(T0)), Ok(Reveal::Shown));
    obs.wait_timeline("no error", |t| t.history_error.is_none());
}

/// A newer reveal on the same handle replaces the running one, which
/// answers `Cancelled`; the page in flight ends normally and nothing more
/// is asked.
#[test]
fn a_newer_reveal_replaces_the_running_one() {
    if proxied() {
        return;
    }
    let s = setup("reveal-newer");
    let (room, obs) = opened(&s, MAIN);
    let gate = hold(&s);
    let first = start(&room, &mid(MAIN, 0), Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    assert_eq!(
        reveal(&room, &mid(MAIN, 100), Some(T0 + 100_000)),
        Ok(Reveal::Shown)
    );
    assert_eq!(answer(&first), Err(FfiError::Cancelled));
    gate.open();
    obs.wait_timeline("the second page", |t| {
        !t.loading_before && row(t, &mid(MAIN, 21)).is_some()
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(pages(&s, MAIN), 2);
}

/// A `load_older` made while the seek's page is in flight shares it (it
/// answers `false` at once, as during any page) and the seek goes on.
#[test]
fn a_load_older_during_a_reveal() {
    if proxied() {
        return;
    }
    let s = setup("reveal-older");
    let (room, _obs) = opened(&s, MAIN);
    let second = hold(&s);
    let rx = start(&room, &mid(MAIN, 0), Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    assert_eq!(older(&room), Ok(false));
    let third = hold(&s);
    second.open();
    wait_until("the third page", || pages(&s, MAIN) == 3);
    // Held: one request for the third page, the seek's.
    let r = room.clone();
    let more = begin(async move { r.load_older().await });
    sync(&room);
    third.open();
    assert_eq!(answer(&rx), Ok(Reveal::Shown));
    assert_eq!(answer(&more), Ok(false));
    assert_eq!(pages(&s, MAIN), 3);
}

/// `detach` ends the handle's seek (`UnknownRoom`), also while another
/// handle keeps the room open; the page in flight still lands.
#[test]
fn detach_during_a_reveal() {
    if proxied() {
        return;
    }
    let s = setup("reveal-detach");
    let (room, _obs) = opened(&s, MAIN);
    let (other, other_obs) = opened(&s, MAIN);
    let gate = hold(&s);
    let rx = start(&room, &mid(MAIN, 0), Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    room.detach();
    assert_eq!(answer(&rx), Err(FfiError::UnknownRoom));
    gate.open();
    other_obs.wait_timeline("the second page", |t| row(t, &mid(MAIN, 21)).is_some());
    assert_eq!(
        reveal(&other, &mid(MAIN, 21), Some(T0 + 21_000)),
        Ok(Reveal::Shown)
    );
}

/// A sign-out answers a running seek `NotSignedIn`.
#[test]
fn sign_out_during_a_reveal() {
    if proxied() {
        return;
    }
    let s = setup("reveal-signout");
    let (room, _obs) = opened(&s, MAIN);
    let gate = hold(&s);
    let rx = start(&room, &mid(MAIN, 0), Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(answer(&rx), Err(FfiError::NotSignedIn));
    gate.open();
}

/// During a suspension the page in flight lands and is judged; a further
/// page is not asked (`NotConnected`).
#[test]
fn suspension_during_a_reveal() {
    if proxied() {
        return;
    }
    let s = setup("reveal-suspend");
    let (room, _obs) = opened(&s, MAIN);
    let gate = hold(&s);
    let rx = start(&room, &mid(MAIN, 0), Some(T0));
    wait_until("the second page", || pages(&s, MAIN) == 2);
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    gate.open();
    assert_eq!(answer(&rx), Err(FfiError::NotConnected));
    assert_eq!(pages(&s, MAIN), 2);
    // Found in the page that landed: shown, also while suspended.
    assert_eq!(
        reveal(&room, &mid(MAIN, 21), Some(T0 + 21_000)),
        Ok(Reveal::Shown)
    );
    s.rk.resume();
}

/// A Kotlin caller that stops waiting: the page in flight ends normally,
/// and no further page is asked for it.
#[test]
fn a_cancelled_caller_asks_no_further_page() {
    if proxied() {
        return;
    }
    let s = setup("reveal-cancel");
    let (room, obs) = opened(&s, MAIN);
    let gate = hold(&s);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let r = room.clone();
    let id = mid(MAIN, 0);
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = r.reveal(id, Some(T0)) => panic!("the reveal ended: {r:?}"),
                    _ = stop_rx => {}
                }
            });
    });
    wait_until("the second page", || pages(&s, MAIN) == 2);
    stop_tx.send(()).unwrap();
    join_within(thread);
    gate.open();
    obs.wait_timeline("the second page", |t| {
        !t.loading_before && row(t, &mid(MAIN, 21)).is_some()
    });
    // A bounded window in which no further page may start.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pages(&s, MAIN), 2);
}

/// A reveal made before the first page waits for it: a live message that
/// came before the page goes with it (it lies below the page's window),
/// so it is looked for in the history, where it is not.
#[test]
fn before_the_first_page() {
    if proxied() {
        return;
    }
    let s = setup("reveal-first");
    let gate = hold(&s);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    wait_until("the first page", || pages(&s, MAIN) == 1);
    push_message(&s.mock, live_message(MAIN, "f7-live", T0 + 500, "early"));
    obs.wait_timeline("the live row", |t| row(t, "f7-live").is_some());
    let live = start(&room, "f7-live", Some(T0 + 500));
    let old = start(&room, &mid(MAIN, 100), Some(T0 + 100_000));
    sync(&room);
    gate.open();
    // The second reveal replaced the first on the handle.
    assert_eq!(answer(&live), Err(FfiError::Cancelled));
    assert_eq!(answer(&old), Ok(Reveal::Shown));
    assert_eq!(pages(&s, MAIN), 1);
    assert!(row(&room.snapshot(), "f7-live").is_none());
    assert_eq!(
        reveal(&room, "f7-live", Some(T0 + 500)),
        Ok(Reveal::NotLoaded)
    );
    assert_eq!(pages(&s, MAIN), 3);
}

/// The same before the first page, with the live message's seek alone:
/// waited for, then not found where its time says.
#[test]
fn a_live_message_before_the_first_page() {
    if proxied() {
        return;
    }
    let s = setup("reveal-first-live");
    let gate = hold(&s);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    wait_until("the first page", || pages(&s, MAIN) == 1);
    push_message(&s.mock, live_message(MAIN, "f7-live", T0 + 500, "early"));
    obs.wait_timeline("the live row", |t| row(t, "f7-live").is_some());
    let rx = start(&room, "f7-live", Some(T0 + 500));
    sync(&room);
    gate.open();
    assert_eq!(answer(&rx), Ok(Reveal::NotLoaded));
    assert_eq!(pages(&s, MAIN), 3);
}

/// A message the timeline holds as removed answers `Gone`.
#[test]
fn a_removed_message_is_gone() {
    if proxied() {
        return;
    }
    let s = setup("reveal-gone");
    let (room, obs) = opened(&s, MAIN);
    let id = mid(MAIN, 100);
    let mut m = live_message(MAIN, &id, T0 + 100_000, "");
    m["t"] = json!("rm");
    m["_updatedAt"] = json!({"$date": T0 + 200_000});
    push_message(&s.mock, m);
    obs.wait_timeline("the removed row", |t| {
        row(t, &id).is_some_and(|r| r.body == MessageBody::Removed)
    });
    assert_eq!(reveal(&room, &id, Some(T0 + 100_000)), Ok(Reveal::Gone));
}

/// On a thread handle: a reply on an older page of the thread is paged
/// to, the parent is shown by the thread's id.
#[test]
fn a_thread_handle() {
    if proxied() {
        return;
    }
    let (s, _routes) = thread_setup("reveal-thread");
    let parent = mid(THREADS, 0);
    // 100 older replies under the store's 50 (T0 + 10 s .. T0 + 59 s).
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        for j in 0..100 {
            let ts = T0 + 100 + j as i64 * 10;
            let mut m = message(THREADS, &format!("f7-r{j:03}"), ts, (BOB, "bob"), "r");
            m["tmid"] = json!(parent);
            rows.push((ts, m));
        }
    }
    let obs = RoomRec::new();
    let thread = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    obs.wait_timeline("the thread's first page", |t| {
        t.first_page_loaded
            && !t.loading_before
            && t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    let threads = || {
        s.mock
            .requests_to("GET", "/api/v1/chat.getThreadMessages")
            .len()
    };
    assert_eq!(threads(), 1);
    assert_eq!(reveal(&thread, &parent, None), Ok(Reveal::Shown));
    assert_eq!(
        reveal(&thread, &mid(THREADS, 30), Some(T0 + 30_000)),
        Ok(Reveal::Shown)
    );
    assert_eq!(threads(), 1);
    assert_eq!(
        reveal(&thread, "f7-r000", Some(T0 + 100)),
        Ok(Reveal::Shown)
    );
    assert!(row(&thread.snapshot(), "f7-r000").is_some());
    assert_eq!(threads(), 3);
    // A reply is no row of the room's own timeline.
    let (room, _robs) = opened(&s, THREADS);
    assert_eq!(
        reveal(&room, &mid(THREADS, 30), Some(T0 + 30_000)),
        Ok(Reveal::NotLoaded)
    );
}

/// Ids are checked before anything is asked, and never echoed.
#[test]
fn ids_are_checked() {
    if proxied() {
        return;
    }
    let s = setup("reveal-ids");
    let (room, _obs) = opened(&s, MAIN);
    let long = "x".repeat(256);
    for id in ["", long.as_str()] {
        match reveal(&room, id, None) {
            Err(FfiError::InvalidArgument { reason }) => {
                assert!(id.is_empty() || !reason.contains(id));
            }
            other => panic!("{other:?}"),
        }
    }
    let ok = "y".repeat(255);
    assert_eq!(
        reveal(&room, &ok, Some(T0 + 119_000)),
        Ok(Reveal::NotLoaded)
    );
    room.detach();
    assert_eq!(reveal(&room, "f7-x", None), Err(FfiError::UnknownRoom));
}

/// The thread page requests so far.
fn thread_pages(s: &Setup) -> usize {
    s.mock.requests_to("GET", THREAD_PAGES).len()
}

/// `n` more replies to THREADS' message 0, older than the store's (one a
/// millisecond from `T0 + 100`); returns the parent's id.
fn thread_with(s: &Setup, n: usize) -> String {
    let parent = mid(THREADS, 0);
    let mut h = s.rooms.history.lock().unwrap();
    let rows = h.get_mut(THREADS).unwrap();
    for j in 0..n {
        let ts = T0 + 100 + j as i64;
        let mut m = message(THREADS, &format!("f7-r{j:05}"), ts, (BOB, "bob"), "r");
        m["tmid"] = json!(parent);
        rows.push((ts, m));
    }
    parent
}

/// A handle of thread `parent` of THREADS whose first page and parent are in.
fn opened_thread(s: &Setup, parent: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, parent, &obs).unwrap();
    obs.wait_timeline("the thread's first page", |t| {
        t.first_page_loaded
            && !t.loading_before
            && t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    (th, obs)
}

/// A thread seek stops after 20 pages of its own too. Seen to catch: a
/// thread's pages not counted (the reviewer's mutant R16).
#[test]
fn the_cap_of_twenty_pages_in_a_thread() {
    if proxied() {
        return;
    }
    let (s, _t) = thread_setup("reveal-thread-cap");
    let parent = thread_with(&s, 1500);
    let (th, _obs) = opened_thread(&s, &parent);
    let before = thread_pages(&s);
    assert_eq!(reveal(&th, "f7-none", None), Ok(Reveal::NotLoaded));
    assert_eq!(thread_pages(&s) - before, 20);
    // A bounded window in which no further page may start.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(thread_pages(&s) - before, 20);
}

/// A failed older page of a thread ends its seek with that error. Seen to
/// catch: no `reveal::fail` for a thread page (mutant R9: the seek retried
/// the failing page).
#[test]
fn a_failed_thread_page_ends_it() {
    if proxied() {
        return;
    }
    let (s, t) = thread_setup("reveal-thread-fail");
    let parent = thread_with(&s, 120);
    let (th, obs) = opened_thread(&s, &parent);
    t.page_fail.store(1, std::sync::atomic::Ordering::SeqCst);
    let before = thread_pages(&s);
    let r = reveal(&th, "f7-r00000", Some(T0 + 100));
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    assert_eq!(thread_pages(&s) - before, 1);
    obs.wait_timeline("the error", |t| t.history_error.is_some());
}

/// A loaded message the timeline does not show (a `command` message) is
/// `NotLoaded`: there is no row to scroll to. Seen to catch: the shown
/// filter not applied (mutant R13).
#[test]
fn a_loaded_hidden_message_is_not_shown() {
    if proxied() {
        return;
    }
    let s = setup("reveal-hidden");
    let (room, _obs) = opened(&s, SYS);
    assert_eq!(reveal(&room, &mid(SYS, 4), None), Ok(Reveal::NotLoaded));
    assert!(row(&room.snapshot(), &mid(SYS, 4)).is_none());
    assert_eq!(pages(&s, SYS), 1);
}

/// A time equal to the oldest loaded message's is reached, as the desktop's
/// `<=`: no page. Seen to catch: `<` (mutant R18).
#[test]
fn a_time_equal_to_the_oldest_is_reached() {
    if proxied() {
        return;
    }
    let s = setup("reveal-equal");
    let (room, _obs) = opened(&s, MAIN);
    // The first page holds MAIN's messages 70 to 119.
    assert_eq!(
        reveal(&room, "f7-none", Some(T0 + 70_000)),
        Ok(Reveal::NotLoaded)
    );
    assert_eq!(pages(&s, MAIN), 1);
}

/// A thread opened by a reply's id while its parent's fetch is held: a
/// reveal of the parent (the thread's id) waits for the fetch and is
/// shown once it lands. Seen to catch: answering `NotLoaded` while the
/// fetch is in flight (the reviewer's probe P9).
#[test]
fn a_parent_in_flight_is_waited_for() {
    if proxied() {
        return;
    }
    let (s, t) = thread_setup("reveal-parent");
    let parent = mid(THREADS, 0);
    let g = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert(parent.clone(), g.clone());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 30), &obs).unwrap();
    let rx = start(&th, &parent, Some(T0));
    obs.wait_timeline("the thread's first page", |t| {
        t.first_page_loaded && !t.loading_before
    });
    // The batch of the first page is over: its answers went out.
    sync(&th);
    assert_eq!(rx.try_recv().err(), Some(TryRecvError::Empty));
    g.open();
    assert_eq!(answer(&rx), Ok(Reveal::Shown));
    assert!(th.snapshot().thread.is_some_and(|i| i.parent.is_some()));
}

/// The same with a parent fetch that fails: `NotLoaded` once it failed.
#[test]
fn a_parent_whose_fetch_fails_is_not_loaded() {
    if proxied() {
        return;
    }
    let (s, t) = thread_setup("reveal-parent-fails");
    let parent = mid(THREADS, 0);
    let g = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert(parent.clone(), g.clone());
    t.message_reply.lock().unwrap().insert(
        parent.clone(),
        support::mock_rc::Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 30), &obs).unwrap();
    let rx = start(&th, &parent, Some(T0));
    obs.wait_timeline("the thread's first page", |t| {
        t.first_page_loaded && !t.loading_before
    });
    sync(&th);
    assert_eq!(rx.try_recv().err(), Some(TryRecvError::Empty));
    g.open();
    assert_eq!(answer(&rx), Ok(Reveal::NotLoaded));
}

/// The second bound on a thread: replies the timeline does not show
/// (`command` messages) follow one another by themselves; the seek waits
/// for 100 requests of the thread at most. Seen to catch: a thread's requests not counted
/// toward the bound (`reveal::count` gone from `threads::start_page`).
#[test]
fn the_wait_is_bounded_in_a_thread() {
    if proxied() {
        return;
    }
    let (s, t) = thread_setup("reveal-thread-bounded");
    let parent = mid(THREADS, 0);
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        for j in 0..6000 {
            let ts = T0 + 100 + j as i64;
            let mut m = message(THREADS, &format!("f7-j{j:05}"), ts, (BOB, "bob"), "j");
            m["tmid"] = json!(parent);
            m["t"] = json!("command");
            rows.push((ts, m));
        }
    }
    let (th, _obs) = opened_thread(&s, &parent);
    let hold_thread = || {
        let g = Gate::new();
        *t.page_gate.lock().unwrap() = Some(g.clone());
        g
    };
    let before = thread_pages(&s);
    let gate = hold_thread();
    let rx = start(&th, "f7-none", None);
    let gate = walk(gate, hold_thread, || thread_pages(&s) - before, 1, 101, &rx);
    assert_eq!(answer(&rx), Ok(Reveal::NotLoaded));
    assert_eq!(thread_pages(&s) - before, 101);
    gate.open();
}

/// A seek in a room whose history never ends and shows nothing (the
/// reviewer's probe P7): the seek's own page starts a chain of pages asked
/// by themselves; after 100 requests in all the seek answers `NotLoaded`,
/// the chain in flight ends after its 200, and nothing more is asked. Seen to catch: no bound on the chain (before the fix the pages
/// went on at full speed until the handle closed).
#[test]
fn a_seek_through_an_endless_hidden_history() {
    if proxied() {
        return;
    }
    let s = setup("reveal-endless");
    let (room, _obs) = opened(&s, THREADS);
    let parent = mid(THREADS, 0);
    s.mock.route_fn("GET", HISTORY, move |r| {
        let count: i64 = r
            .query_param("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(50);
        let before: i64 = r
            .query_param("previous")
            .and_then(|c| c.parse().ok())
            .unwrap_or(T0);
        let ms: Vec<serde_json::Value> = (1..=count)
            .map(|i| {
                let ts = before - i;
                let mut m = message(THREADS, &format!("x{ts}"), ts, (BOB, "bob"), "r");
                m["tmid"] = json!(parent);
                m
            })
            .collect();
        support::mock_rc::Reply::json(200, json!({"messages": ms, "success": true}))
    });
    // The seek's own page and 200 more: the 101st request ends the seek,
    // its chain goes on to its 200th.
    let steps = || Steps::new(1 + 1 + CHAIN, || pages(&s, THREADS));
    assert_eq!(
        reveal_far(steps(), &room, "f7-none", None),
        Ok(Reveal::NotLoaded)
    );
    steps().wait_until("the chain's end", || pages(&s, THREADS) == 1 + 1 + CHAIN);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pages(&s, THREADS), 1 + 1 + CHAIN);
    assert!(!room.snapshot().loading_before);
}

/// Pages asked by themselves in a row at most (the facade's
/// `PAGES_BY_THEMSELVES`).
const CHAIN: usize = 200;

/// A seek started in the middle of a chain goes over the chain's end: the
/// room opens under a history of thread replies (its first page and 200
/// by themselves), a parked `load_older` starts a new chain, the seek
/// starts at its 151st request; at the chain's end `load_older` answers
/// `true` and the seek asks its own page, whose chain reaches the wanted
/// message (69 requests of the seek, one page of its own). Seen to catch:
/// a seek that waits for a chain that ended.
#[test]
fn a_seek_goes_over_the_end_of_a_chain() {
    if proxied() {
        return;
    }
    let s = setup("reveal-chain-end");
    let parent = mid(THREADS, 0);
    // The first page holds `T0 - 1` down to `T0 - 50`; each further one
    // brings 49 new messages (the cursor asks from the oldest it holds):
    // the wanted message is on page 421.
    let wanted = T0 - 50 - 49 * 419 - 25;
    s.mock.route_fn("GET", HISTORY, move |r| {
        let count: i64 = r
            .query_param("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(50);
        let before: i64 = r
            .query_param("previous")
            .and_then(|c| c.parse().ok())
            .unwrap_or(T0);
        let ms: Vec<serde_json::Value> = (1..=count)
            .map(|i| {
                let ts = before - i;
                if ts == wanted {
                    return message(THREADS, "f7-deep", ts, (BOB, "bob"), "d");
                }
                let mut m = message(THREADS, &format!("x{ts}"), ts, (BOB, "bob"), "r");
                m["tmid"] = json!(parent);
                m
            })
            .collect();
        support::mock_rc::Reply::json(200, json!({"messages": ms, "success": true}))
    });
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    let steps = |most| Steps::new(most, || pages(&s, THREADS));
    steps(1 + CHAIN).wait_timeline(&obs, "the first chain's end", |t| {
        t.first_page_loaded && !t.loading_before
    });
    assert_eq!(pages(&s, THREADS), 1 + CHAIN);
    let gate = hold(&s);
    let parked = {
        let r = room.clone();
        begin(async move { r.load_older().await })
    };
    let at = 1 + CHAIN + 151;
    let gate = walk(
        gate,
        || hold(&s),
        || pages(&s, THREADS),
        2 + CHAIN,
        at,
        &parked,
    );
    let rx = start(&room, "f7-deep", Some(wanted));
    sync(&room);
    gate.open();
    assert_eq!(steps(421).answer("load_older", &parked), Ok(Ok(true)));
    assert_eq!(steps(421).answer("reveal", &rx), Ok(Ok(Reveal::Shown)));
    assert!(row(&room.snapshot(), "f7-deep").is_some());
    assert_eq!(pages(&s, THREADS), 421);
}

/// A seek on a thread whose server repeats one page (probe P7d): no page
/// follows by itself, so each of the seek's 20 pages is its own; then
/// `NotLoaded` and nothing more.
#[test]
fn a_seek_on_a_thread_that_repeats_a_page() {
    if proxied() {
        return;
    }
    let (s, _t) = thread_setup("reveal-repeating");
    let parent = mid(THREADS, 0);
    let p = parent.clone();
    s.mock.route_fn("GET", THREAD_PAGES, move |r| {
        let offset: u64 = r
            .query_param("offset")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let ms: Vec<serde_json::Value> = (10..60)
            .rev()
            .map(|i| {
                let ts = T0 + i as i64 * 1000;
                let mut m = message(THREADS, &mid(THREADS, i), ts, (BOB, "bob"), "t");
                m["tmid"] = json!(p);
                m
            })
            .collect();
        support::mock_rc::Reply::json(
            200,
            json!({"messages": ms, "count": 50, "offset": offset, "total": 1000,
                   "success": true}),
        )
    });
    let (th, _obs) = opened_thread(&s, &parent);
    let first = thread_pages(&s);
    assert_eq!(reveal(&th, "f7-none", None), Ok(Reveal::NotLoaded));
    assert_eq!(thread_pages(&s) - first, 20);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(thread_pages(&s) - first, 20);
}
