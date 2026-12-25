//! `Room.reveal`: shows a message of a room or a thread, paging back by the
//! desktop's rule (`room/timeline.rs`, `jump_to` and `continue_seek`) until
//! it is a row of the handle's published timeline.
//!
//! One seek per handle; a newer one answers the older `Cancelled`. The seek
//! is judged after every batch ([`step`], before the publish), so its answer
//! goes out with the batch's other answers, after the timeline that shows
//! the row. Its pages are the ones `load_older` starts (`super::start_page`,
//! `threads::start_page`), one in flight per room or thread, shared with
//! the host's own `load_older`. As the desktop's `continue_seek`, a seek
//! counts only the pages it asks for itself: after [`SEEK_PAGES`] of them it
//! answers `NotLoaded`. A page that follows by itself (the one before showed
//! nothing), a `load_older` of the host and a reload's first page are waited
//! for without counting there; every request started for the seek's room or
//! thread while it runs counts toward [`SEEK_REQUESTS`], after which it
//! answers `NotLoaded` too, so that no wait is endless.

use std::collections::HashMap;

use super::super::actor::{Actor, Reply};
use super::super::lifecycle;
use super::{HandleOf, PageStart, answer, threads};
use crate::FfiError;
use crate::dto::search::Reveal;
use crate::dto::timeline as dto;

/// Pages a seek asks for at most (the desktop's `SEEK_PAGES`).
pub(super) const SEEK_PAGES: u32 = 20;

/// Requests of the seek's room or thread, whoever started them, a seek
/// waits for at most.
pub(super) const SEEK_REQUESTS: u32 = 5 * SEEK_PAGES;

/// A running `Room.reveal`. No `Debug`: the id is the caller's.
pub(super) struct Seek {
    /// At most `MAX_ID_LEN` bytes (checked by `Room.reveal`).
    id: String,
    ts: Option<i64>,
    /// Pages the seek asked for itself.
    pages: u32,
    /// Requests started for the handle's room or thread since the seek
    /// began, its own included.
    requests: u32,
    reply: Reply<Reveal>,
}

/// The running seeks, by handle.
#[derive(Default)]
pub(super) struct Reveals {
    seeks: HashMap<u64, Seek>,
}

/// `Room.reveal` on `handle`: replaces a running seek of the handle, which
/// answers `Cancelled`. Judged first at the end of this batch ([`step`]).
pub(super) fn start(
    actor: &mut Actor,
    handle: u64,
    id: String,
    ts: Option<i64>,
    reply: Reply<Reveal>,
) {
    if !actor.rooms.handles.contains_key(&handle) {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    }
    let seek = Seek {
        id,
        ts,
        pages: 0,
        requests: 0,
        reply,
    };
    if let Some(old) = actor.rooms.reveals.seeks.insert(handle, seek) {
        answer(actor, old.reply, Err(FfiError::Cancelled));
    }
}

/// A page of room `rid` (thread `tmid`) was started: it counts toward
/// [`SEEK_REQUESTS`] for the seeks of its handles.
pub(super) fn count(actor: &mut Actor, rid: &str, tmid: Option<&str>) {
    let rooms = &mut actor.rooms;
    if rooms.reveals.seeks.is_empty() {
        return;
    }
    for (h, seek) in &mut rooms.reveals.seeks {
        if rooms.handles.get(h).is_some_and(|of| is_of(of, rid, tmid)) {
            seek.requests = seek.requests.saturating_add(1);
        }
    }
}

/// A page of room `rid` (thread `tmid`) failed: its seeks end with `error`.
pub(super) fn fail(actor: &mut Actor, rid: &str, tmid: Option<&str>, error: &FfiError) {
    let ended: Vec<u64> = actor
        .rooms
        .reveals
        .seeks
        .keys()
        .filter(|h| {
            actor
                .rooms
                .handles
                .get(h)
                .is_some_and(|of| is_of(of, rid, tmid))
        })
        .copied()
        .collect();
    for h in ended {
        if let Some(seek) = actor.rooms.reveals.seeks.remove(&h) {
            answer(actor, seek.reply, Err(error.clone()));
        }
    }
}

/// The workspace goes (a sign-out, a new sign-in): every seek answers
/// `error`.
pub(super) fn end_all(actor: &mut Actor, error: &FfiError) {
    for (_, seek) in std::mem::take(&mut actor.rooms.reveals.seeks) {
        answer(actor, seek.reply, Err(error.clone()));
    }
}

fn is_of(of: &HandleOf, rid: &str, tmid: Option<&str>) -> bool {
    match (of, tmid) {
        (HandleOf::Room(r), None) => r == rid,
        (HandleOf::Thread { rid: r, tmid: t }, Some(tmid)) => r == rid && t == tmid,
        _ => false,
    }
}

/// After each batch, before the publish: every seek is judged against the
/// workspace; one that ends is answered (after the publish, with the
/// batch's answers), one that needs a page starts it. Its answer goes
/// through `answer`, queued until `rooms::flush`: never `reply.send` here,
/// which would answer before the timeline that shows the row is published. A seek whose handle
/// went (detached, its room or thread closed or gone) answers `UnknownRoom`,
/// as a `load_older` of a closed room.
pub(super) fn step(actor: &mut Actor) {
    if actor.rooms.reveals.seeks.is_empty() {
        return;
    }
    let handles: Vec<u64> = actor.rooms.reveals.seeks.keys().copied().collect();
    for h in handles {
        let outcome = match actor.rooms.handles.get(&h).cloned() {
            None => Some(Err(FfiError::UnknownRoom)),
            Some(HandleOf::Room(rid)) => judge(actor, h, &rid, None),
            Some(HandleOf::Thread { rid, tmid }) => judge(actor, h, &rid, Some(&tmid)),
        };
        if let Some(result) = outcome
            && let Some(seek) = actor.rooms.reveals.seeks.remove(&h)
        {
            answer(actor, seek.reply, result);
        }
    }
}

/// What the timeline says about a seek.
enum Next {
    /// A page is in flight (the first one, or one the seek waits for).
    Wait,
    Done(Result<Reveal, FfiError>),
    /// Not loaded yet, and older history may hold it.
    Page,
}

/// One step of the seek of handle `h` on room `rid` (thread `tmid`): its
/// answer, or `None` while it waits for a page.
fn judge(
    actor: &mut Actor,
    h: u64,
    rid: &str,
    tmid: Option<&str>,
) -> Option<Result<Reveal, FfiError>> {
    let (id, ts, pages, requests, closed) = {
        let seek = actor.rooms.reveals.seeks.get(&h)?;
        (
            seek.id.clone(),
            seek.ts,
            seek.pages,
            seek.requests,
            seek.reply.is_closed(),
        )
    };
    match look(actor, rid, tmid, &id, ts, (pages, requests)) {
        Next::Wait => None,
        Next::Done(r) => Some(r),
        Next::Page => {
            // Nobody waits: no further page for it.
            if closed {
                return Some(Err(FfiError::Cancelled));
            }
            // No new traffic while the app is suspended (the page in
            // flight was judged).
            if lifecycle::is_suspended(actor) {
                return Some(Err(FfiError::NotConnected));
            }
            let started = match tmid {
                None => super::start_page(actor, rid),
                Some(tmid) => {
                    if !actor.ws.settings().threads_enabled() {
                        return Some(Err(threads::threads_off()));
                    }
                    threads::start_page(actor, rid, tmid)
                }
            };
            match started {
                PageStart::Started => {
                    if let Some(seek) = actor.rooms.reveals.seeks.get_mut(&h) {
                        seek.pages = seek.pages.saturating_add(1);
                    }
                    None
                }
                PageStart::Nothing => Some(Ok(Reveal::NotLoaded)),
                PageStart::NoRest => Some(Err(FfiError::NotConnected)),
            }
        }
    }
}

/// The desktop's `continue_seek` on the timeline of `rid` (thread `tmid`),
/// after `pages` pages of the seek's own and `requests` of the room's or
/// thread's.
fn look(
    actor: &Actor,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    ts: Option<i64>,
    (pages, requests): (u32, u32),
) -> Next {
    let tl = match tmid {
        None => actor.ws.timeline(rid),
        Some(tmid) => actor.ws.thread(tmid),
    };
    // Dropped with a full load: the reconnect opens it again.
    let Some(tl) = tl else {
        return Next::Wait;
    };
    let p = &tl.pagination;
    // What the timeline holds before its first page may go with the page.
    if !p.loaded && p.loading_before {
        return Next::Wait;
    }
    let held = if tmid == Some(id) {
        tl.parent()
    } else {
        tl.get(id).map(|i| &i.message)
    };
    if let Some(m) = held {
        let r = if m.t.as_deref() == Some("rm") {
            Reveal::Gone
        } else if dto::shown_filter(&actor.ws, rid)(m) {
            Reveal::Shown
        } else {
            Reveal::NotLoaded
        };
        return Next::Done(Ok(r));
    }
    // A thread's parent comes with no page: its fetch in flight is waited
    // for.
    if let Some(tmid) = tmid
        && tmid == id
    {
        return if threads::parent_fetching(actor, rid, tmid) {
            Next::Wait
        } else {
            Next::Done(Ok(Reveal::NotLoaded))
        };
    }
    if p.loading_before {
        // Whoever asked for it (a page that showed nothing asks the next by
        // itself): waited for, up to the bound on all requests.
        return if requests > SEEK_REQUESTS {
            Next::Done(Ok(Reveal::NotLoaded))
        } else {
            Next::Wait
        };
    }
    // Not by a row: one that waits here, or that a retry found on the server,
    // may be older than the loaded pages.
    let reached = ts.is_some_and(|ts| !tl.unloaded_after(ts));
    if reached || !p.has_more_before || pages >= SEEK_PAGES || requests >= SEEK_REQUESTS {
        return Next::Done(Ok(Reveal::NotLoaded));
    }
    Next::Page
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::dto::account::AccountPhase;
    use crate::runtime;

    /// A seek that ends in a batch is answered by `rooms::flush`, after the
    /// publish, never by `step` itself. Seen to catch: `step` sending the
    /// reply directly (the reviewer's mutant R17; no facade test can see
    /// that race).
    #[test]
    fn the_answer_waits_for_the_flush() {
        let (_rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, rustket_core::ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        let _rt = runtime::runtime().unwrap().enter();
        actor.ws.open_room("r1");
        actor.rooms.handles.insert(7, HandleOf::Room("r1".into()));
        let m = actor.ws.new_local_message("r1", "hello", None, false);
        let id = m.id.clone();
        actor.ws.add_pending(m);
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        start(&mut actor, 7, id, None, tx);
        step(&mut actor);
        super::super::publish(&mut actor);
        assert!(rx.try_recv().is_err(), "answered before the flush");
        assert!(actor.rooms.reveals.seeks.is_empty());
        super::super::flush(&mut actor);
        assert_eq!(rx.try_recv().unwrap(), Ok(Reveal::Shown));
        drop(listener);
    }
}
