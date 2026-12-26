use std::collections::BTreeSet;

use rocketchat::RcDate;
use rocketchat::models::{Message, Paginated};

use super::super::{Timeline, ts_ms};
use super::page_count;

fn reply(id: &str, ts: i64) -> Message {
    Message {
        id: id.into(),
        rid: "r".into(),
        tmid: Some("p".into()),
        ts: RcDate::from_millis(ts),
        updated_at: RcDate::from_millis(ts),
        ..Message::default()
    }
}

/// A thread as the server has it: replies newest first, (`ts`, id, readable).
#[derive(Clone, Default)]
struct Server(Vec<(i64, String, bool)>);

impl Server {
    /// `m1` … `mn`, a second apart.
    fn with(n: i64) -> Self {
        let r = (1..=n).rev().map(|i| (i * 1000, format!("m{i}"), true));
        Self(r.collect())
    }

    fn delete(&mut self, id: &str) {
        self.0.retain(|r| r.1 != id);
    }

    fn page(&self, offset: u64, count: u64) -> Paginated<Message> {
        let raw = self.0.iter().skip(offset as usize).take(count as usize);
        let raw_len = raw.clone().count();
        let items: Vec<Message> = raw.filter(|r| r.2).map(|r| reply(&r.1, r.0)).collect();
        Paginated {
            refused: raw_len - items.len(),
            count: raw_len as u64,
            total: self.0.len() as u64,
            items,
            offset,
            raw_len,
            dropped: 0,
        }
    }
}

/// Asks for one page of `size` replies; its offset.
fn load(t: &mut Timeline, s: &Server, size: u64) -> Option<u64> {
    let offset = t.begin_load_thread()?;
    assert!(t.finish_load_thread(Ok(s.page(offset, page_count(offset, size)))));
    Some(offset)
}

fn load_all(t: &mut Timeline, s: &Server, size: u64) -> Vec<u64> {
    let mut asked = Vec::new();
    while let Some(o) = load(t, s, size) {
        asked.push(o);
        assert!(asked.len() < 200, "loading does not end: {asked:?}");
    }
    asked
}

fn missing(t: &Timeline, s: &Server) -> Vec<String> {
    let r = s.0.iter().filter(|r| r.2 && !t.contains(&r.1));
    r.map(|r| r.1.clone()).collect()
}

/// A thread of 40 replies with its newest 10 loaded.
fn opened() -> (Timeline, Server) {
    let s = Server::with(40);
    let mut t = Timeline::new_thread("r", "p");
    assert_eq!(load(&mut t, &s, 10), Some(0));
    assert_eq!(t.len(), 10);
    (t, s)
}

/// Rows only this client has.
fn ephemeral(t: &mut Timeline, n: i64) {
    for i in 0..n {
        assert!(t.upsert(reply(&format!("eph{i}"), 50_000 + i)));
    }
}

/// An own reply whose answer was lost, found on the server by a retry.
fn found(t: &mut Timeline, id: &str, ts: i64) {
    t.insert_pending(reply(id, ts));
    assert!(t.upsert_from(reply(id, ts), false));
}

#[test]
fn an_ephemeral_message_skips_no_reply() {
    for n in [1, 2, 3, 8, 60] {
        let (mut t, s) = opened();
        ephemeral(&mut t, n);
        let asked = load_all(&mut t, &s, 10);
        assert_eq!(missing(&t, &s), [""; 0], "{n} of them");
        // Up to two are within the overlap; more cost one request once.
        assert_eq!(asked.len(), if n < 3 { 3 } else { 4 }, "{n}: {asked:?}");
    }
}

#[test]
fn an_old_own_reply_found_skips_no_reply() {
    let (mut t, s) = opened();
    for i in [2, 4, 5, 17, 18] {
        found(&mut t, &format!("m{i}"), i * 1000);
    }
    assert_eq!(load_all(&mut t, &s, 10).len(), 3);
    assert_eq!(missing(&t, &s), [""; 0]);
}

#[test]
fn a_reply_deleted_unheard_skips_no_reply() {
    for gone in [vec![35], vec![31, 32, 33, 34], (31..=40).collect()] {
        let (mut t, mut s) = opened();
        for i in &gone {
            s.delete(&format!("m{i}"));
        }
        let asked = load_all(&mut t, &s, 10);
        assert_eq!(missing(&t, &s), [""; 0], "{gone:?}");
        assert!(asked.len() <= 4, "{gone:?}: {asked:?}");
    }
}

#[test]
fn two_of_them_together_skip_no_reply() {
    let (mut t, mut s) = opened();
    ephemeral(&mut t, 2);
    s.delete("m35");
    s.delete("m36");
    found(&mut t, "m3", 3000);
    let asked = load_all(&mut t, &s, 10);
    assert_eq!(missing(&t, &s), [""; 0]);
    assert_eq!(asked.len(), 4, "{asked:?}");
}

/// Many replies were missed: the pages start over at the newest one and fill
/// the gap; a live reply above it does not hide it.
#[test]
fn a_gap_of_missed_replies_is_filled() {
    for live in [false, true] {
        let (mut t, _) = opened();
        let s = Server::with(100);
        if live {
            assert!(t.upsert(reply("m100", 100_000)));
        }
        let floor = t.pagination.window_floor;
        assert!(load(&mut t, &s, 10).unwrap() > 0);
        assert!(t.pagination.last_page_dropped && t.pagination.asks_again());
        assert_eq!(t.pagination.last_page_added, 0);
        assert!(!t.pagination.loading_before && t.pagination.error.is_none());
        assert_eq!(t.pagination.window_floor, floor);
        assert_eq!(load(&mut t, &s, 10), Some(0));
        assert!(!t.pagination.last_page_dropped);
        assert_eq!(t.pagination.window_floor, floor);
        let asked = load_all(&mut t, &s, 10);
        assert_eq!(missing(&t, &s), [""; 0]);
        assert_eq!(asked.len(), 9, "{asked:?}");
    }
}

/// A host that goes by `asks_again` fills a gap with one wish for older
/// replies, and until then a reply in it counts as not loaded. Seen red
/// without the pages that fill, and with the floor alone.
#[test]
fn one_wish_fills_a_gap() {
    for missed in [20, 60, 200] {
        let (mut t, _) = opened();
        let s = Server::with(40 + missed);
        let mut asked = 0;
        while {
            load(&mut t, &s, 10).unwrap();
            asked += 1;
            t.pagination.asks_again()
        } {
            // The first one was dropped: nobody knows of the gap yet.
            assert_eq!(t.unloaded_after(31_000), asked > 1, "{missed} {asked}");
            assert!(asked < 60);
        }
        assert!(!t.unloaded_after(31_000), "{missed}");
        let older: Vec<String> = (1..=30).map(|i| format!("m{i}")).collect();
        assert!(missing(&t, &s).iter().all(|id| older.contains(id)));
    }
}

/// The time from which on a thread is loaded: above a gap until it is filled,
/// none at the thread's start. Seen red with the floor alone.
#[test]
fn loaded_from_stays_above_a_gap() {
    let (mut t, _) = opened();
    assert_eq!(t.loaded_from(), Some(31_000));
    found(&mut t, "m5", 5000);
    assert_eq!(t.loaded_from(), Some(31_000));
    let s = Server::with(70);
    load(&mut t, &s, 10).unwrap();
    assert!(t.pagination.last_page_dropped);
    let mut seen = Vec::new();
    while t.pagination.asks_again() {
        load(&mut t, &s, 10).unwrap();
        let from = t.loaded_from().unwrap();
        for (ts, id, _) in &s.0 {
            assert!(*ts < from || t.contains(id), "{id} is missing above {from}");
        }
        seen.push(from);
    }
    assert_eq!(seen, [61_000, 51_000, 41_000, 31_000]);
    load_all(&mut t, &s, 10);
    assert_eq!(t.loaded_from(), None);
}

/// The pages start over with one that has no reply with a time: nothing is
/// known, and no made-up time goes out. Seen red without the filter.
#[test]
fn loaded_from_is_unknown_while_the_pages_start_over_blind() {
    let (mut t, _) = opened();
    let mut s = Server::with(100);
    for r in &mut s.0[..10] {
        r.2 = false;
    }
    load(&mut t, &s, 10).unwrap();
    assert_eq!(load(&mut t, &s, 10), Some(0));
    assert!(t.unloaded_after(99_000));
    assert_eq!(t.loaded_from(), None);
}

/// An entry without a `ts` says nothing of how far the pages came. Seen red
/// with its `_updatedAt` for it.
#[test]
fn a_reply_without_a_time_lowers_no_floor() {
    let s = Server::with(40);
    let mut t = Timeline::new_thread("r", "p");
    let offset = t.begin_load_thread().unwrap();
    let mut page = s.page(offset, 10);
    let last = page.items.last_mut().unwrap();
    last.ts = None;
    last.updated_at = RcDate::from_millis(3000);
    t.finish_load_thread(Ok(page));
    assert_eq!(t.pagination.window_floor, Some(32_000));
    load_all(&mut t, &s, 10);
    assert_eq!(missing(&t, &s), [""; 0]);
}

/// The first page that says how far it came takes away the older rows, also
/// after pages of refused entries: they would stand below replies nobody
/// loaded. Seen red without it.
#[test]
fn rows_below_the_first_page_come_with_their_own() {
    for refused in [0, 10] {
        let mut s = Server::with(40);
        for r in &mut s.0[..refused] {
            r.2 = false;
        }
        let mut t = Timeline::new_thread("r", "p");
        found(&mut t, "m2", 2000);
        while t.pagination.window_floor.is_none() {
            assert!(t.contains("m2"), "{refused}");
            load(&mut t, &s, 10).unwrap();
        }
        assert!(!t.contains("m2"), "{refused}");
        load_all(&mut t, &s, 10);
        assert_eq!(missing(&t, &s), [""; 0]);
    }
}

/// Nearly all that was loaded went, and many came unheard: the next page is
/// at offset 0 by itself and adjoins nothing.
#[test]
fn a_page_at_the_newest_reply_starts_over() {
    let (mut t, mut s) = opened();
    for i in 32..=40 {
        s.delete(&format!("m{i}"));
        t.remove(&format!("m{i}"));
    }
    for i in 41..=90 {
        s.0.insert(0, (i * 1000, format!("m{i}"), true));
    }
    let asked = load_all(&mut t, &s, 10);
    assert_eq!(missing(&t, &s), [""; 0]);
    assert_eq!(asked[..2], [0, 7]);
    assert_eq!(asked.len(), 9, "{asked:?}");
}

/// Several replies of one millisecond, a page ending among them: one that an
/// edit brought in proves nothing about the others.
#[test]
fn replies_of_one_millisecond_are_all_loaded() {
    let mut s = Server::with(40);
    for r in &mut s.0[8..14] {
        r.0 = 31_000;
    }
    let mut t = Timeline::new_thread("r", "p");
    load(&mut t, &s, 10);
    assert_eq!(s.0[13].1, "m27");
    assert!(t.upsert(reply("m27", 31_000)));
    ephemeral(&mut t, 4);
    load_all(&mut t, &s, 10);
    assert_eq!(missing(&t, &s), [""; 0]);
}

/// Entries that are no rows take their places in the list, also where a page
/// was to repeat rows.
#[test]
fn refused_replies_are_passed() {
    let mut s = Server::with(60);
    for r in &mut s.0[5..35] {
        r.2 = false;
    }
    let mut t = Timeline::new_thread("r", "p");
    let asked = load_all(&mut t, &s, 10);
    assert_eq!(asked, [0, 7, 17, 27, 37, 47]);
    assert_eq!(missing(&t, &s), [""; 0]);
}

/// With nothing odd the overlap costs no request, whatever comes live.
#[test]
fn the_usual_thread_costs_no_request_more() {
    let mut s = Server::with(500);
    let mut t = Timeline::new_thread("r", "p");
    let mut asked = 0;
    while load(&mut t, &s, 50).is_some() {
        asked += 1;
        let (ts, id) = (1_000_000 + asked, format!("live{asked}"));
        s.0.insert(0, (ts, id.clone(), true));
        t.upsert(reply(&id, ts));
        let gone = format!("m{}", 500 - asked);
        s.delete(&gone);
        t.remove(&gone);
    }
    assert_eq!(asked, 10);
    assert_eq!(missing(&t, &s), [""; 0]);
}

/// Pages cut down to one reply (each too large to share an answer).
#[test]
fn pages_of_one_reply_move_on() {
    let s = Server::with(30);
    let mut t = Timeline::new_thread("r", "p");
    let mut asked = 0;
    while let Some(o) = t.begin_load_thread() {
        let count = if asked == 0 { 10 } else { 1 };
        t.finish_load_thread(Ok(s.page(o, count)));
        asked += 1;
        assert!(asked < 40);
    }
    assert_eq!(missing(&t, &s), [""; 0]);
    assert_eq!(asked, 1 + 1 + 20);
}

// --- against a model of the server --------------------------------------------

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

#[derive(Clone)]
enum Event {
    Came(i64, String),
    Gone(String),
}

struct Model {
    rng: Rng,
    server: Server,
    t: Timeline,
    /// Changes the client has not heard of yet, oldest first.
    unheard: Vec<Event>,
    /// Connection lost: what happens now is told by the resync alone.
    lost: bool,
    now: i64,
    next: u64,
    /// The page in flight: offset, count, its answer once the server read it.
    page: Option<(u64, u64, Option<Paginated<Message>>)>,
    log: Vec<String>,
}

impl Model {
    fn new(seed: u64) -> Self {
        let mut m = Self {
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            server: Server::default(),
            t: Timeline::new_thread("r", "p"),
            unheard: Vec::new(),
            lost: false,
            now: 1000,
            next: 0,
            page: None,
            log: Vec::new(),
        };
        for _ in 0..m.rng.below(120) {
            m.post();
        }
        m
    }

    fn post(&mut self) -> Event {
        // Some share their millisecond.
        self.now += self.rng.below(5) as i64;
        self.next += 1;
        let id = format!("m{:04}", self.next);
        let readable = self.rng.below(12) != 0;
        self.server.0.insert(0, (self.now, id.clone(), readable));
        Event::Came(self.now, id)
    }

    fn pick(&mut self) -> Option<(i64, String, bool)> {
        let n = self.server.0.len() as u64;
        (n > 0).then(|| self.server.0[self.rng.below(n) as usize].clone())
    }

    fn hear(&mut self, e: Event) {
        match e {
            Event::Came(ts, id) => {
                if self.server.0.iter().any(|r| r.1 == id && r.2) {
                    self.t.upsert(reply(&id, ts));
                }
            }
            Event::Gone(id) => {
                self.t.remove(&id);
            }
        }
    }

    fn happens(&mut self, e: Event) {
        if self.lost || self.rng.below(3) == 0 {
            self.unheard.push(e);
        } else {
            // In the server's order.
            for e in std::mem::take(&mut self.unheard) {
                self.hear(e);
            }
            self.hear(e);
        }
    }

    fn ask(&mut self, size: u64) {
        if let Some(o) = self.t.begin_load_thread() {
            // The answer is cut down when it is too large.
            let count = page_count(o, size) >> [0, 0, 0, 1, 2, 9][self.rng.below(6) as usize];
            self.page = Some((o, count.max(1), None));
        }
    }

    fn read(&mut self) {
        if let Some((o, c, answer @ None)) = &mut self.page {
            *answer = Some(self.server.page(*o, *c));
        }
    }

    fn answer(&mut self) {
        self.read();
        if let Some((_, _, Some(p))) = self.page.take() {
            self.t.finish_load_thread(Ok(p));
        }
    }

    fn resync(&mut self) {
        self.lost = false;
        let missed = std::mem::take(&mut self.unheard);
        if self.rng.below(4) == 0 {
            self.t.reset();
        }
        for e in missed {
            self.hear(e);
        }
    }

    fn step(&mut self) {
        let what = self.rng.below(16);
        self.log.push(format!("{what}"));
        match what {
            0..=2 => {
                let e = self.post();
                self.happens(e);
            }
            3 | 4 => {
                if let Some((_, id, _)) = self.pick() {
                    self.server.delete(&id);
                    self.happens(Event::Gone(id));
                }
            }
            5 => {
                self.next += 1;
                self.t.upsert(reply(&format!("eph{}", self.next), self.now));
            }
            6 => {
                if let Some((ts, id, true)) = self.pick()
                    && !self.t.contains(&id)
                {
                    found(&mut self.t, &id, ts);
                }
            }
            // An edit of any reply, loaded or not.
            7 => {
                if let Some((ts, id, true)) = self.pick()
                    && !self.lost
                {
                    self.t.upsert(reply(&id, ts));
                }
            }
            8 | 9 if self.page.is_none() => {
                let size = 1 + self.rng.below(12);
                self.ask(size);
            }
            10 => self.read(),
            11 | 12 => self.answer(),
            13 if self.page.take().is_some() => {
                self.t.finish_load_thread(Err("lost".into()));
            }
            14 => self.lost = true,
            15 => self.resync(),
            _ => {}
        }
    }

    /// Every reply above the floor is a row, but for what the client could
    /// not know.
    fn check(&self, at: &str) {
        let Some(floor) = self.t.pagination.window_floor else {
            return;
        };
        let unheard: BTreeSet<&str> = self
            .unheard
            .iter()
            .filter_map(|e| match e {
                Event::Came(_, id) => Some(id.as_str()),
                Event::Gone(_) => None,
            })
            .collect();
        let walk = self.t.pagination.walk.as_ref();
        for (ts, id, readable) in &self.server.0 {
            // Of several at the floor itself the pages may have brought a part.
            let unseen = !walk.is_some_and(|w| w.edge.contains(id));
            assert!(
                *ts < floor
                    || (*ts == floor && unseen)
                    || !readable
                    || unheard.contains(id.as_str())
                    || self.t.contains(id),
                "{at}: {id} is missing above {floor}\n{walk:?}\n{}",
                self.log.join(" "),
            );
        }
    }
}

#[test]
fn no_step_skips_a_reply() {
    for seed in 1..=600 {
        let mut m = Model::new(seed);
        for step in 0..120 {
            m.step();
            m.check(&format!("seed {seed}, step {step}"));
        }
        m.answer();
        m.resync();
        let size = 1 + m.rng.below(12);
        let mut asked = 0;
        // Short of a start over: a page of one or two repeats nothing or half.
        let most = 2 * m.server.0.len() / (size as usize).max(1) + 12;
        while m.t.pagination.has_more_before {
            if let Some(o) = m.t.begin_load_thread() {
                let p = m.server.page(o, page_count(o, size));
                m.t.finish_load_thread(Ok(p));
            }
            asked += 1;
            m.check(&format!("seed {seed}, request {asked}"));
            assert!(asked <= most, "seed {seed}: more than {most} requests");
        }
        assert_eq!(missing(&m.t, &m.server), [""; 0], "seed {seed}");
        for i in m.t.messages().filter(|i| !i.id.starts_with("eph")) {
            let kept = m.server.0.iter().any(|r| r.1 == i.id && r.0 == ts_ms(i));
            assert!(kept, "seed {seed}: {} is gone on the server", i.id);
        }
    }
}
