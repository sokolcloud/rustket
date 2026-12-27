//! Words typed to search a room, to filter its threads or the names of its
//! files go to the server only where a new message would go out readable
//! (`RoomEncryption.search`), against the mock server of
//! `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use rustket_ffi::{
    ErrorKind, FfiError, FileKind, Refusal, Room, SearchBlock, SendAvailability, ThreadFilter,
    UnencryptedReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::{CHANNEL_FILES_PATH, DetailsRoutes, asked, files};
use support::mock_rc::{Gate, Reply, UID};
use support::rooms::*;
use support::search::{SEARCH_PATH, found, page_of, search};

const LIST_PATH: &str = "/api/v1/chat.getThreadsList";
const WORDS: &str = "thornbury-6230";

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// The server says that room `r` is encrypted, or not, now.
fn room_says(s: &Setup, mut r: Value, encrypted: bool) {
    static LATER: AtomicI64 = AtomicI64::new(1);
    r["encrypted"] = json!(encrypted);
    let at = T0 + 1_000_000 + LATER.fetch_add(1, Ordering::SeqCst);
    r["_updatedAt"] = json!({ "$date": at });
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", r]),
    );
}

/// A signed-in account with the routes of the three searches, and `THREADS`
/// open; `prepare` before the sign-in.
struct Searched {
    s: Setup,
    threads: Arc<ThreadRoutes>,
    details: DetailsRoutes,
    found: Arc<support::find::Scripted>,
    room: Arc<Room>,
    obs: Arc<RoomRec>,
}

impl Searched {
    fn new(name: &str, prepare: impl FnOnce(&support::mock_rc::MockRc)) -> Self {
        let s = setup_with(name, |m| {
            m.set_setting("E2E_Enable", json!(true));
            prepare(m);
        });
        let threads = ThreadRoutes::install(&s.mock, &s.rooms);
        let details = DetailsRoutes::install(&s.mock);
        let found = support::search::install(&s.mock);
        let obs = RoomRec::new();
        let room = open(&s.account, THREADS, &obs).unwrap();
        obs.wait_timeline("the first page", first_page);
        Self {
            s,
            threads,
            details,
            found,
            room,
            obs,
        }
    }

    fn says(&self, encrypted: bool) {
        room_says(&self.s, room_event(THREADS, json!({})), encrypted);
    }

    fn wait_block(&self, block: Option<SearchBlock>) {
        self.obs.wait_timeline("the header's word", |t| {
            t.header.encryption.search == block
                && t.header.encryption.encrypted == (block == Some(SearchBlock::Encrypted))
        });
    }

    /// The requests that carried words: search, thread lists, files.
    fn words_sent(&self) -> [usize; 3] {
        [SEARCH_PATH, LIST_PATH, CHANNEL_FILES_PATH].map(|p| {
            let sent = self.s.mock.requests_to("GET", p);
            sent.iter().filter(|r| r.query.contains(WORDS)).count()
        })
    }

    /// The three calls with words, one after the other.
    fn ask(&self) -> [Option<FfiError>; 3] {
        [
            search(&self.room, WORDS, 0).err(),
            thread_list(&self.room, ThreadFilter::All, WORDS, &ListRec::new()).err(),
            files(&self.room, FileKind::Images, WORDS, 0).err(),
        ]
    }

    /// The lists without words are asked as anywhere.
    fn plain_lists_work(&self) {
        let before = (
            self.s.mock.requests_to("GET", LIST_PATH).len(),
            asked(&self.s.mock, CHANNEL_FILES_PATH),
        );
        let obs = ListRec::new();
        let list = thread_list(&self.room, ThreadFilter::All, "  ", &obs).unwrap();
        obs.wait_list("the page", |l| !l.loading && l.error.is_none());
        files(&self.room, FileKind::Images, " ", 0).unwrap();
        let after = (
            self.s.mock.requests_to("GET", LIST_PATH).len(),
            asked(&self.s.mock, CHANNEL_FILES_PATH),
        );
        assert_eq!(after, (before.0 + 1, before.1 + 1));
        list.detach();
    }
}

/// Each reason is refused by its own word with nothing asked, and the header
/// says it; the words are in no log line and no error.
#[test]
fn words_are_not_sent_where_a_message_would_not_go_out_readable() {
    let logs = logs();
    let x = Searched::new("enc-search", |_| {});
    x.wait_block(None);
    assert_eq!(x.ask(), [None, None, None]);
    wait_until("the list's page", || x.words_sent() == [1, 1, 1]);

    for (encrypted, block, refusal) in [
        (true, SearchBlock::Encrypted, Refusal::Encrypted),
        (false, SearchBlock::Asks, Refusal::MaybeEncrypted),
    ] {
        x.says(encrypted);
        x.wait_block(Some(block));
        let why = Some(refused(refusal));
        let got = x.ask();
        assert_eq!(got, [why.clone(), why.clone(), why]);
        assert!(!format!("{got:?}").contains(WORDS));
        x.plain_lists_work();
        assert_eq!(x.words_sent(), [1, 1, 1], "{block:?}");
    }

    // The person agrees to readable text: it is searched again.
    let r = x.room.clone();
    call("write_unencrypted", async move {
        r.write_unencrypted(UnencryptedReason::RoomOff).await
    })
    .unwrap();
    x.wait_block(None);
    assert_eq!(x.ask(), [None, None, None]);
    wait_until("the list's page", || x.words_sent() == [2, 2, 2]);
    for line in logs.flushed() {
        assert!(!line.contains(WORDS), "{line}");
    }
}

/// Where the person may not write, nothing else asks: the header says so, and
/// the yes given there is taken. Seen red: with `Asks` for every such room.
#[test]
fn a_read_only_room_asks_where_it_is_searched() {
    let x = Searched::new("enc-search-ro", |_| {});
    x.wait_block(None);
    let ro = || room_event(THREADS, json!({"ro": true}));
    room_says(&x.s, ro(), true);
    x.wait_block(Some(SearchBlock::Encrypted));
    room_says(&x.s, ro(), false);
    x.wait_block(Some(SearchBlock::AsksHere));
    let why = Some(refused(Refusal::MaybeEncrypted));
    assert_eq!(x.ask(), [why.clone(), why.clone(), why]);
    assert_eq!(x.words_sent(), [0, 0, 0]);

    // The room is written to again: the composer asks.
    x.says(false);
    x.wait_block(Some(SearchBlock::Asks));
    room_says(&x.s, ro(), false);
    x.wait_block(Some(SearchBlock::AsksHere));

    let r = x.room.clone();
    call("write_unencrypted", async move {
        r.write_unencrypted(UnencryptedReason::RoomOff).await
    })
    .unwrap();
    let t = x.room.snapshot();
    assert_eq!(t.header.encryption.search, None);
    assert_eq!(t.header.send, SendAvailability::ReadOnly);
    assert_eq!(x.ask(), [None, None, None]);
    wait_until("the list's page", || x.words_sent() == [1, 1, 1]);
}

/// A room of which only the subscription came: whether it is encrypted is not
/// known.
#[test]
fn words_wait_until_the_room_is_known() {
    let x = Searched::new("enc-search-unknown", |m| {
        let all = rooms().into_iter().filter(|r| r["_id"] != THREADS);
        support::find::serve_rooms(m, subscriptions(), all.collect());
    });
    x.wait_block(Some(SearchBlock::Unknown));
    let why = Some(refused(Refusal::EncryptionUnknown));
    assert_eq!(x.ask(), [why.clone(), why.clone(), why]);
    assert_eq!(x.words_sent(), [0, 0, 0]);
    x.plain_lists_work();
    x.says(false);
    x.wait_block(None);
    assert_eq!(x.ask(), [None, None, None]);
    wait_until("the list's page", || x.words_sent() == [1, 1, 1]);
}

/// The next page is a request of its own, and an answer under way when the
/// room becomes encrypted is not given.
#[test]
fn a_later_page_asks_again_whether_it_may() {
    let x = Searched::new("enc-search-pages", |_| {});
    for i in 0..30i64 {
        let id = format!("p{i:02}");
        let ts = T0 + 200_000 + i * 1000;
        let mut p = message(THREADS, &id, ts, (BOB, "bob"), WORDS);
        p["tcount"] = json!(1);
        p["tlm"] = json!(iso(ts));
        p["replies"] = json!([BOB]);
        let mut history = x.s.rooms.history.lock().unwrap();
        history.entry(THREADS.to_owned()).or_default().push((ts, p));
    }
    let seen = ListRec::new();
    let list = thread_list(&x.room, ThreadFilter::All, WORDS, &seen).unwrap();
    let first = seen.wait_list("the first page", |l| !l.loading && l.rows.len() == 25);
    assert!(first.has_more);
    x.found.push(page_of(found(THREADS, "h", 25, T0)));
    let page = search(&x.room, WORDS, 0).unwrap();
    assert_eq!(page.next_offset, Some(25));

    // Under way: a search, the files, the next page of a second list.
    let gate = Gate::new();
    x.found
        .push(page_of(found(THREADS, "i", 3, T0)).held(&gate));
    let empty = json!({"files": [], "count": 0, "offset": 0, "total": 0, "success": true});
    x.details
        .channel_files
        .push(Reply::json(200, empty).held(&gate));
    *x.threads.list_gate.lock().unwrap() = Some(gate.clone());
    let seen2 = ListRec::new();
    let list2 = thread_list(&x.room, ThreadFilter::All, WORDS, &seen2).unwrap();
    let (r1, r2) = (x.room.clone(), x.room.clone());
    let running = [
        std::thread::spawn(move || search(&r1, WORDS, 25).err()),
        std::thread::spawn(move || files(&r2, FileKind::All, WORDS, 0).err()),
    ];
    wait_until("three under way", || x.words_sent() == [2, 2, 1]);

    x.says(true);
    x.wait_block(Some(SearchBlock::Encrypted));
    let why = refused(Refusal::Encrypted);
    assert_eq!(search(&x.room, WORDS, 25).err(), Some(why.clone()));
    assert_eq!(
        files(&x.room, FileKind::All, WORDS, 25).err(),
        Some(why.clone())
    );
    assert_eq!(more(&list), Err(why.clone()));
    let kind = ErrorKind::Refused {
        refusal: Refusal::Encrypted,
    };
    let l = seen.wait_list("the refusal", |l| l.error.is_some());
    assert_eq!(l.error.unwrap().kind, kind);
    assert_eq!(x.words_sent(), [2, 2, 1]);

    gate.open();
    for t in running {
        assert_eq!(t.join().unwrap(), Some(why.clone()));
    }
    let l = seen2.wait_list("the page not taken", |l| l.error.is_some());
    assert_eq!((l.rows.len(), l.error.unwrap().kind), (0, kind));
    // A retry asks nothing either.
    assert_eq!(more(&list2), Err(why));
    assert_eq!(x.words_sent(), [2, 2, 1]);
}
