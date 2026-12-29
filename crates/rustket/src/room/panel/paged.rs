//! Offset pagination state shared by the panel lists. Every (re)load gets a
//! sequence number so results of an earlier query (filter changed, reload) are
//! dropped.

use std::collections::HashSet;

use rocketchat::models::Paginated;

use super::api::PAGE;
use crate::error::{Failure, Res};

/// Ids told as deleted that are kept while a page is on its way: as many as one
/// notice names.
const MAX_TOLD: usize = rocketchat::session::MAX_BULK_ENTRIES;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LoadState {
    #[default]
    Idle,
    /// First page in flight.
    Loading,
    /// A further page in flight.
    LoadingMore,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Paged<T> {
    pub items: Vec<T>,
    pub total: u64,
    next_offset: u64,
    pub state: LoadState,
    seq: u64,
    /// At least one page arrived for the current query.
    pub loaded: bool,
    /// The ids of what [`Self::remove`] took out.
    removed: HashSet<String>,
    /// All ids told as deleted since the page on its way was asked for.
    told: HashSet<String>,
    /// The page on its way is asked for a second time, from further up.
    again: bool,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            total: 0,
            next_offset: 0,
            state: LoadState::Idle,
            seq: 0,
            loaded: false,
            removed: HashSet::new(),
            told: HashSet::new(),
            again: false,
        }
    }
}

/// Identifies one page request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageReq {
    pub seq: u64,
    pub offset: u64,
}

impl<T> Paged<T> {
    /// Starts over (new query): clears the list and returns the first request.
    pub fn reset(&mut self) -> PageReq {
        self.seq += 1;
        self.items.clear();
        self.total = 0;
        self.next_offset = 0;
        self.loaded = false;
        self.removed.clear();
        self.told.clear();
        self.again = false;
        self.state = LoadState::Loading;
        PageReq {
            seq: self.seq,
            offset: 0,
        }
    }

    /// Drops everything without loading (e.g. an empty search query).
    pub fn clear(&mut self) {
        self.seq += 1;
        self.items.clear();
        self.total = 0;
        self.next_offset = 0;
        self.loaded = false;
        self.removed.clear();
        self.told.clear();
        self.again = false;
        self.state = LoadState::Idle;
    }

    pub fn has_more(&self) -> bool {
        self.loaded && self.next_offset < self.total
    }

    /// What the pictures viewer is told of the pages that are not loaded.
    pub(crate) fn older(&self) -> crate::room::timeline::pictures::Older {
        use crate::room::timeline::pictures::Older;
        match &self.state {
            _ if self.is_busy() => Older::Loading,
            LoadState::Failed(_) => Older::Failed,
            _ if self.has_more() => Older::More,
            _ => Older::Nothing,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.state, LoadState::Loading | LoadState::LoadingMore)
    }

    /// The next page, unless one is in flight or the list is complete.
    pub fn begin_more(&mut self) -> Option<PageReq> {
        if self.is_busy() || !self.has_more() {
            return None;
        }
        self.state = LoadState::LoadingMore;
        Some(PageReq {
            seq: self.seq,
            offset: self.next_offset,
        })
    }

    /// Where the page of `req` is read from, and how many rows: for
    /// [`Self::finish_new`] it begins with the last row that is here.
    pub fn span(&self, req: PageReq) -> (u64, u64) {
        let back = self.back(req.offset);
        (req.offset - back, PAGE + back)
    }

    /// The rows before `offset` that a page brings once more.
    fn back(&self, offset: u64) -> u64 {
        offset.min(if self.again { PAGE } else { 1 })
    }

    /// Whether the page goes on from what was here, or nobody can tell.
    fn joins(&self, page: &Paginated<T>, id: fn(&T) -> &str) -> bool {
        let here: HashSet<&str> = self.items.iter().map(id).collect();
        let known = |i: &str| here.contains(i) || self.removed.contains(i);
        page.raw_len != page.items.len() || page.items.iter().any(|item| known(id(item)))
    }

    /// Takes out what was deleted, also of a page on its way. The pages after it
    /// go through [`Self::finish_new`].
    pub fn remove(&mut self, id: fn(&T) -> &str, gone: &HashSet<&str>) {
        if self.is_busy() {
            let left = MAX_TOLD.saturating_sub(self.told.len());
            self.told
                .extend(gone.iter().take(left).map(|id| (*id).to_owned()));
        }
        let before = self.items.len();
        for item in self.items.extract_if(.., |item| gone.contains(id(item))) {
            self.removed.insert(id(&item).to_owned());
        }
        let removed = (before - self.items.len()) as u64;
        // The rest has moved up on the server, unless it still lists what was
        // deleted: then the next page begins with what is here.
        self.next_offset = self.next_offset.saturating_sub(removed);
        self.total = self.total.saturating_sub(removed);
    }

    /// [`Self::finish`] without what is in the list or was deleted. Returns the
    /// request to send instead when the page may lack a row: the list has moved
    /// up since it was asked for, or, asked once, before anyone told of it (no
    /// row of the page was here).
    #[must_use]
    pub fn finish_new(
        &mut self,
        req: PageReq,
        mut result: Res<Paginated<T>>,
        id: fn(&T) -> &str,
    ) -> Option<PageReq> {
        if req.seq != self.seq || !self.is_busy() {
            return None;
        }
        let now = PageReq {
            offset: self.next_offset,
            ..req
        };
        if result.is_ok() && req != now {
            // The rows that are here end elsewhere now: from the start again.
            self.again = false;
            return Some(now);
        }
        // None when the server says that the page begins at the offset itself.
        let back = match &result {
            Ok(page) if page.offset != now.offset => self.back(now.offset),
            _ => 0,
        };
        if let Ok(page) = &result
            && back > 0
            && !self.again
            && !self.joins(page, id)
        {
            self.again = true;
            return Some(now);
        }
        self.again = false;
        let told = std::mem::take(&mut self.told);
        // What leaves the end of the list, or has left it.
        let mut deleted = 0;
        let mut cut = None;
        if let Ok(page) = &mut result {
            deleted = back.saturating_sub(page.raw_len as u64);
            page.raw_len = page.raw_len.saturating_sub(back as usize);
            for item in page.items.extract_if(.., |item| told.contains(id(item))) {
                deleted += 1;
                self.removed.insert(id(&item).to_owned());
            }
            let mut known: HashSet<String> = self.removed.clone();
            known.extend(self.items.iter().map(|item| id(item).to_owned()));
            page.items.retain(|item| known.insert(id(item).to_owned()));
            // Nothing past the offset came, but rows that were missing here: the
            // server gives fewer than were asked for, and this is not the end.
            cut = (page.raw_len == 0 && !page.items.is_empty()).then_some(page.total);
        }
        self.finish(now, result);
        if let Some(total) = cut {
            self.total = total.max(self.next_offset);
        }
        self.next_offset = self.next_offset.saturating_sub(deleted);
        self.total = self.total.saturating_sub(deleted);
        None
    }

    /// Applies a page; stale pages are ignored. Returns the failure, if any.
    pub fn finish(&mut self, req: PageReq, result: Res<Paginated<T>>) -> Option<Failure> {
        if req.seq != self.seq || req.offset != self.next_offset {
            return None;
        }
        match result {
            Ok(page) => {
                self.next_offset = req.offset + page.raw_len as u64;
                // Some endpoints omit `total`; an empty page ends the list.
                self.total = if page.raw_len == 0 {
                    self.next_offset
                } else {
                    page.total.max(self.next_offset)
                };
                self.items.extend(page.items);
                self.loaded = true;
                self.state = LoadState::Idle;
                None
            }
            Err(e) => {
                self.state = LoadState::Failed(super::common::failure_text(&e));
                Some(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn page(n: usize, offset: u64, total: u64) -> Res<Paginated<u32>> {
        Ok(Paginated {
            items: (0..n as u32).collect(),
            count: n as u64,
            offset,
            total,
            raw_len: n,
            refused: 0,
            dropped: 0,
        })
    }

    #[test]
    fn pages_and_stale_results() {
        let mut p = Paged::<u32>::default();
        let r1 = p.reset();
        assert_eq!(p.state, LoadState::Loading);
        assert!(p.begin_more().is_none(), "busy");
        p.finish(r1, page(25, 0, 30));
        assert_eq!(p.items.len(), 25);
        assert!(p.has_more());
        let r2 = p.begin_more().unwrap();
        assert_eq!(r2.offset, 25);
        // A new query while page 2 is in flight: page 2 is dropped.
        let r3 = p.reset();
        p.finish(r2, page(5, 25, 30));
        assert!(p.items.is_empty());
        p.finish(r3, page(3, 0, 3));
        assert_eq!(p.items.len(), 3);
        assert!(!p.has_more());
        assert!(p.begin_more().is_none());
    }

    /// After a deletion the server may still list what was deleted, or not.
    #[test]
    fn a_page_after_a_deletion_brings_nothing_twice() {
        let of = |ids: std::ops::Range<usize>, total| {
            Ok(Paginated {
                raw_len: ids.len(),
                count: ids.len() as u64,
                offset: ids.start as u64,
                items: ids.map(|i| format!("s{i}")).collect(),
                total,
                refused: 0,
                dropped: 0,
            })
        };
        let all = |but: &str| -> Vec<String> {
            let ids = (0..10).map(|i| format!("s{i}"));
            ids.filter(|id| id != but).collect()
        };
        for (gone, kept) in [("s2", true), ("s4", true), ("s2", false)] {
            let mut p = Paged::<String>::default();
            let first = p.reset();
            assert_eq!(p.finish_new(first, of(0..5, 10), |s| s), None);
            p.remove(|s| s, &HashSet::from([gone]));
            let next = p.begin_more().unwrap();
            assert_eq!(next.offset, 4);
            let mut page = if kept { of(4..10, 10) } else { of(5..10, 9) };
            page.as_mut().unwrap().offset = next.offset;
            assert_eq!(p.finish_new(next, page, |s| s), None);
            assert_eq!(p.items, all(gone), "{gone}, {kept}");
            assert!(!p.has_more());
        }
    }

    /// The server's list of `ids` from `offset` on, five at a time.
    fn served(ids: &[String], offset: u64) -> Res<Paginated<String>> {
        let rest = ids.get(offset as usize..).unwrap_or_default();
        let items = rest[..rest.len().min(5)].to_vec();
        Ok(Paginated {
            raw_len: items.len(),
            count: items.len() as u64,
            offset,
            total: ids.len() as u64,
            items,
            refused: 0,
            dropped: 0,
        })
    }

    /// Each row deleted while each page is on its way, read by the server before
    /// or after it: the list ends with all the others, in their order.
    #[test]
    fn a_deletion_while_a_page_is_on_its_way() {
        let all: Vec<String> = (0..13).map(|i| format!("s{i}")).collect();
        for (at, gone, before) in (0..3)
            .flat_map(|at| (0..13).map(move |gone| (at, gone)))
            .flat_map(|(at, gone)| [(at, gone, true), (at, gone, false)])
        {
            let mut left = all.clone();
            left.remove(gone);
            let mut p = Paged::<String>::default();
            let mut next = Some(p.reset());
            let mut asked = 0;
            while let Some(req) = next {
                let read = |ids| served(ids, req.offset);
                let page = if asked < at || (asked == at && before) {
                    read(&all)
                } else {
                    read(&left)
                };
                if asked == at {
                    p.remove(|s| s, &HashSet::from([all[gone].as_str()]));
                }
                next = p.finish_new(req, page, |s| s);
                assert_eq!(next.is_some(), p.is_busy());
                assert!(p.is_busy() || p.told.is_empty());
                next = next.or_else(|| p.begin_more());
                asked += 1;
                assert!(asked < 6, "it ends");
            }
            assert_eq!(p.items, left, "page {at}, row {gone}, {before}");
        }
    }

    /// A page that fails ends the wait too; the next one is asked for from where
    /// the list is now.
    #[test]
    fn a_page_fails_after_a_deletion() {
        let mut all: Vec<String> = (0..13).map(|i| format!("s{i}")).collect();
        let mut p = Paged::<String>::default();
        let first = p.reset();
        assert_eq!(p.finish_new(first, served(&all, 0), |s| s), None);
        let req = p.begin_more().unwrap();
        let gone = all.remove(2);
        p.remove(|s| s, &HashSet::from([gone.as_str()]));
        let e = Failure::from(rocketchat::Error::Protocol("boom".into()));
        assert_eq!(p.finish_new(req, Err(e), |s| s), None);
        assert!(matches!(p.state, LoadState::Failed(_)) && p.told.is_empty());
        let req = p.begin_more().unwrap();
        assert_eq!(p.finish_new(req, served(&all, req.offset), |s| s), None);
        assert_eq!(p.items, all[..9]);
    }

    /// The answer to `req`, `size` rows a page, at most `limit` rows.
    /// `joined`: from where the list asks, else from the offset on as if no row
    /// came twice.
    fn answer_of(
        p: &Paged<String>,
        req: PageReq,
        ids: &[String],
        (size, limit): (usize, usize),
        joined: bool,
    ) -> Paginated<String> {
        let (offset, count) = match joined {
            true => p.span(req),
            false => (req.offset, PAGE),
        };
        let count = limit.min(size + (count - PAGE) as usize);
        let rest = ids.get(offset as usize..).unwrap_or_default();
        let items = rest[..rest.len().min(count)].to_vec();
        Paginated {
            raw_len: items.len(),
            count: items.len() as u64,
            offset,
            total: ids.len() as u64,
            items,
            refused: 0,
            dropped: 0,
        }
    }

    fn answer(
        p: &Paged<String>,
        req: PageReq,
        ids: &[String],
        size: usize,
        joined: bool,
    ) -> Paginated<String> {
        answer_of(p, req, ids, (size, usize::MAX), joined)
    }

    fn walk(seed: u64, joined: bool, deletes: bool, total: fn(u64, u64) -> u64) -> (usize, usize) {
        walk_of(seed, (5, usize::MAX), 30, joined, deletes, total)
    }

    /// One list of at most `rows` rows read to its end while rows are deleted
    /// and told of in any order: the rows it lacks or has too many, and the
    /// requests. `page`: see [`answer_of`].
    fn walk_of(
        seed: u64,
        page: (usize, usize),
        rows: usize,
        joined: bool,
        deletes: bool,
        total: fn(u64, u64) -> u64,
    ) -> (usize, usize) {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut random = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % n
        };
        let mut server: Vec<String> = (0..random(rows) + 1).map(|i| format!("s{i}")).collect();
        let mut untold: Vec<String> = Vec::new();
        let mut p = Paged::<String>::default();
        let mut asked = Some(p.reset());
        let mut read: Option<(PageReq, Paginated<String>)> = None;
        let mut requests = 1;
        for step in 0..10_000 {
            let ending = step > 40;
            match random(4) {
                0 if deletes && !ending && !server.is_empty() => {
                    untold.push(server.remove(random(server.len())));
                }
                1 if !untold.is_empty() => {
                    let id = untold.remove(0);
                    p.remove(|s| s, &HashSet::from([id.as_str()]));
                }
                2 if let Some(req) = asked.take() => {
                    let mut page = answer_of(&p, req, &server, page, joined);
                    page.total = total(page.total, random(4) as u64);
                    read = Some((req, page));
                }
                3 if let Some((req, page)) = read.take() => {
                    asked = p.finish_new(req, Ok(page), |s| s);
                    requests += usize::from(asked.is_some());
                }
                _ => {}
            }
            if asked.is_none() && read.is_none() {
                asked = p.begin_more();
                requests += usize::from(asked.is_some());
                if asked.is_none() && ending && untold.is_empty() {
                    let wrong = server.iter().filter(|s| !p.items.contains(s)).count();
                    let more = p.items.iter().filter(|s| !server.contains(s)).count();
                    return (wrong + more, requests);
                }
            }
        }
        panic!("it does not end");
    }

    /// Whenever a deletion is told, before a page, with it or after it: the list
    /// ends with every row that is left. Without one there is no request more.
    #[test]
    fn no_row_is_lost_when_a_deletion_is_told_late() {
        let exact = |t, _| t;
        let run = |joined, deletes| {
            let all = (1..=15_000).map(|seed| walk(seed, joined, deletes, exact));
            all.fold((0, 0), |(lists, sum), (wrong, n)| {
                (lists + usize::from(wrong > 0), sum + n)
            })
        };
        let (before, after) = (run(false, true), run(true, true));
        println!("lists with a wrong row, requests: {before:?}, {after:?}");
        assert!(before.0 > 0, "the walk has the case");
        assert_eq!(after.0, 0);
        let (before, after) = (run(false, false), run(true, false));
        println!("nothing deleted: {before:?}, {after:?}");
        assert_eq!(before, after);
    }

    /// A total that is missing, too small or too large ends too.
    #[test]
    fn a_wrong_total_does_not_ask_for_ever() {
        for total in [|_, _| 0, |t: u64, r| t.saturating_sub(r), |t, r| t + r] {
            for seed in 1..=2_000 {
                let (_, requests) = walk(seed, true, true, total);
                assert!(requests < 60, "{requests}");
            }
        }
    }

    /// Nothing of a page was here before: it is asked for once more, from
    /// further up, and then taken as it is.
    #[test]
    fn a_page_is_asked_for_again_once() {
        let ids = |at: std::ops::Range<usize>| at.map(|i| format!("s{i}")).collect::<Vec<_>>();
        let mut p = Paged::<String>::default();
        let first = p.reset();
        assert_eq!(p.span(first), (0, PAGE));
        let page = answer(&p, first, &ids(0..60), 25, true);
        assert_eq!(p.finish_new(first, Ok(page), |s| s), None);
        let req = p.begin_more().unwrap();
        assert_eq!(p.span(req), (24, 26));
        let page = answer(&p, req, &ids(100..160), 25, true);
        assert_eq!(p.finish_new(req, Ok(page.clone()), |s| s), Some(req));
        assert_eq!(p.span(req), (0, 50));
        assert_eq!(p.finish_new(req, Ok(page), |s| s), None);
        assert!(!p.is_busy());
        // One that cannot be read whole says nothing.
        let req = p.begin_more().unwrap();
        let mut page = answer(&p, req, &ids(200..260), 25, true);
        page.items.pop();
        assert_eq!(p.finish_new(req, Ok(page), |s| s), None);
    }

    /// A server that gives no more than a page at once, or little more: a
    /// deletion told late, or while a page is asked for again, does not end the
    /// list. With less than a page rows can be missing, but it ends.
    #[test]
    fn a_servers_limit_does_not_end_the_list() {
        let size = PAGE as usize;
        for limit in [1, 5, 20, 25, 26, 40, 100] {
            let all = (1..=4_000).map(|seed| {
                let (wrong, requests) = walk_of(seed, (size, limit), 120, true, true, |t, _| t);
                assert!(requests < 500, "{requests}");
                usize::from(wrong > 0)
            });
            let lists: usize = all.sum();
            println!("limit {limit}: {lists} lists with a wrong row");
            assert!(limit < size || lists == 0, "{limit}: {lists}");
        }
    }

    #[test]
    fn what_is_told_is_bounded() {
        let ids: Vec<String> = (0..MAX_TOLD + 10).map(|i| i.to_string()).collect();
        let mut p = Paged::<String>::default();
        p.reset();
        p.remove(|s| s, &ids.iter().map(String::as_str).collect());
        assert_eq!(p.told.len(), MAX_TOLD);
    }

    #[test]
    fn empty_page_ends_list() {
        let mut p = Paged::<u32>::default();
        let r = p.reset();
        p.finish(r, page(0, 0, 10));
        assert!(!p.has_more());
        assert!(p.loaded);
    }

    #[test]
    fn failure_sets_state() {
        let mut p = Paged::<u32>::default();
        let r = p.reset();
        let e = Failure::from(rocketchat::Error::Protocol("boom".into()));
        assert!(p.finish(r, Err(e)).is_some());
        assert!(matches!(p.state, LoadState::Failed(_)));
    }
}
