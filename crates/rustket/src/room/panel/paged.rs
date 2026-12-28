//! Offset pagination state shared by the panel lists. Every (re)load gets a
//! sequence number so results of an earlier query (filter changed, reload) are
//! dropped.

use std::collections::HashSet;

use rocketchat::models::Paginated;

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
    /// up since it was asked for.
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
            return Some(now);
        }
        let told = std::mem::take(&mut self.told);
        let mut deleted = 0;
        if let Ok(page) = &mut result {
            for item in page.items.extract_if(.., |item| told.contains(id(item))) {
                deleted += 1;
                self.removed.insert(id(&item).to_owned());
            }
            let mut known: HashSet<String> = self.removed.clone();
            known.extend(self.items.iter().map(|item| id(item).to_owned()));
            page.items.retain(|item| known.insert(id(item).to_owned()));
        }
        self.finish(now, result);
        // What the page still had has left the server's list since.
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
            let page = if kept { of(4..10, 10) } else { of(5..10, 9) };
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
