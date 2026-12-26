//! Pages of a thread's replies (`chat.getThreadMessages`, newest first by
//! offset and count).
//!
//! An offset is only a guess: the server's list moves with every reply that
//! comes or goes, heard of or not, and the timeline holds rows the list does
//! not have. So a page is asked for with an overlap and taken only when it is
//! seen to adjoin the loaded part, by a reply of it that the page brings
//! again. One that does not is dropped and asked for again: once where the
//! server's total puts the loaded part's end, then at offset 0. A page at
//! offset 0 always holds the newest replies; the pages after it follow on
//! from it through what is loaded already, and so fill a gap.

use rocketchat::models::{Message, Paginated};

use super::{PageTicket, Timeline, newest_update, ts_ms};

/// Replies of the loaded part an older page of a thread asks for again, at
/// most: a host adds them to its page size ([`page_count`]).
const OVERLAP: u64 = 3;

/// Replies to ask for at `offset` so that a page brings `size` new ones.
pub fn page_count(offset: u64, size: u64) -> u64 {
    if offset == 0 { size } else { size + OVERLAP }
}

/// How far the pages of a thread have come.
#[derive(Debug, Clone)]
pub(super) struct Walk {
    /// When the thread had `total` replies, those before this position were
    /// loaded.
    pos: u64,
    total: u64,
    /// [`Timeline::walked`] at that time.
    rows: usize,
    /// Every reply down to this `ts` (ms) was in a page or came later. Above
    /// the window's floor only while a gap is being filled.
    pub(super) reached: i64,
    /// The replies at `reached` itself that pages brought: others with the
    /// same `ts` may be missing.
    edge: Vec<String>,
    /// Replies the next page repeats: fewer than the last page held, so that
    /// short pages move on too.
    overlap: u64,
    /// Entries of the pages that are no rows (refused, not readable): an
    /// overlap can consist of them alone.
    blind: bool,
    /// Pages dropped in a row.
    misses: u32,
}

impl Timeline {
    /// Starts loading thread replies (newest first, see
    /// `RestClient::thread_messages_latest`); returns the offset to request,
    /// with [`page_count`] replies.
    pub fn begin_load_thread(&mut self) -> Option<u64> {
        self.begin_load_thread_ticket().map(|(o, _)| o)
    }

    /// [`Self::begin_load_thread`] with a ticket for [`Self::finish_load_thread_ticket`].
    pub fn begin_load_thread_ticket(&mut self) -> Option<(u64, PageTicket)> {
        if self.pagination.loading_before || !self.pagination.has_more_before {
            return None;
        }
        let offset = match &self.pagination.walk {
            Some(w) if w.misses < 2 => w
                .pos
                .saturating_add(self.walked(w.reached) as u64)
                .saturating_sub(w.rows as u64)
                .saturating_sub(w.overlap),
            _ => 0,
        };
        let ticket = self.start_request();
        self.pagination.thread_offset = offset;
        Some((offset, ticket))
    }

    /// Completes [`Self::begin_load_thread`] with a `chat.getThreadMessages`
    /// page (newest first); dropped when no request is outstanding.
    pub fn finish_load_thread(&mut self, result: Result<Paginated<Message>, String>) -> bool {
        self.finish_thread(None, result)
    }

    /// Completes [`Self::begin_load_thread_ticket`]; a stale ticket is dropped.
    pub fn finish_load_thread_ticket(
        &mut self,
        ticket: PageTicket,
        result: Result<Paginated<Message>, String>,
    ) -> bool {
        self.finish_thread(Some(ticket), result)
    }

    /// The rows from `reached` (ms) on that the server has (an ephemeral
    /// message counts too: the overlap allows for a few).
    fn walked(&self, reached: i64) -> usize {
        self.items
            .range((reached, String::new())..)
            .filter(|(_, i)| !i.is_pending())
            .count()
    }

    /// Whether `m` of a page is a row of the part the pages have walked.
    fn is_walked(&self, w: &Walk, m: &Message) -> bool {
        m.ts.is_some()
            && self
                .get(&m.id)
                .is_some_and(|i| !i.is_pending() && i.message.ts.is_some())
            && (ts_ms(m) > w.reached || w.edge.contains(&m.id))
    }

    fn finish_thread(
        &mut self,
        ticket: Option<PageTicket>,
        result: Result<Paginated<Message>, String>,
    ) -> bool {
        if !self.end_request(ticket) {
            return false;
        }
        match result {
            Ok(page) => {
                self.pagination.error = None;
                self.apply_thread_page(page);
            }
            Err(e) => self.page_failed(e),
        }
        self.bump();
        true
    }

    fn apply_thread_page(&mut self, mut page: Paginated<Message>) {
        let deleted = std::mem::take(&mut self.pagination.deleted_in_flight);
        let shift = std::mem::take(&mut self.pagination.shift_in_flight);
        let offset = self.pagination.thread_offset;
        // `None`: the page starts the walk (the first one, or anew).
        let mut walk = self.pagination.walk.take().filter(|w| w.misses < 2);
        // Where the loaded part ends now, at least: replies come at the
        // newest end, so its replies move down by what the total grew, or
        // by more.
        let end = walk.as_ref().map_or(0, |w| {
            w.pos.saturating_add(page.total).saturating_sub(w.total)
        });
        if let Some(w) = &mut walk
            && !page.items.iter().any(|m| self.is_walked(w, m))
        {
            let unseen = w.overlap == 0 || w.blind;
            if offset == 0 {
                walk = None;
            } else if !unseen || offset > end {
                let nearer = end.saturating_sub(w.overlap + shift) < offset;
                w.misses = if w.misses == 0 && nearer { 1 } else { 2 };
                w.pos = end;
                w.total = page.total;
                w.rows = self.walked(w.reached) + shift as usize;
                self.pagination.walk = walk;
                self.pagination.last_page_added = 0;
                self.pagination.last_page_dropped = true;
                return;
            }
        }

        let first = !self.pagination.loaded;
        if first {
            self.drop_seeded();
            self.advance(newest_update(&page.items));
        }
        let has_more = page.has_more() && page.raw_len > 0;
        let oldest = page
            .items
            .iter()
            .filter(|m| m.ts.is_some())
            .map(ts_ms)
            .min();
        let (mut reached, mut edge) = walk.as_mut().map_or((i64::MAX, Vec::new()), |w| {
            (w.reached, std::mem::take(&mut w.edge))
        });
        if let Some(o) = oldest.filter(|o| *o <= reached) {
            if o < reached {
                edge.clear();
            }
            reached = o;
            for m in &page.items {
                if m.ts.is_some() && ts_ms(m) == o && !edge.contains(&m.id) {
                    edge.push(m.id.clone());
                }
            }
        }
        // Stays unknown while no page had an entry with a `ts`.
        let unknown = self.pagination.window_floor.is_none();
        self.pagination.window_floor = match (oldest, self.pagination.window_floor) {
            _ if !has_more => Some(i64::MIN),
            (Some(o), Some(f)) => Some(o.min(f)),
            (o, f) => o.or(f),
        };
        let ids: Vec<String> = page
            .items
            .iter()
            .filter(|m| m.ts.is_some())
            .map(|m| m.id.clone())
            .collect();
        page.items.retain(|m| !deleted.contains(&m.id));
        self.pagination.last_page_added = self.extend_counting(page.items);
        if unknown {
            self.prune_below_window();
        }
        self.pagination.loaded = true;
        self.pagination.has_more_before = has_more;
        let rows = ids.iter().filter(|id| self.contains(id)).count();
        // Started over, or rows were pruned: they come with the next pages.
        let end = if unknown || walk.is_none() { 0 } else { end };
        self.pagination.walk = has_more.then(|| Walk {
            pos: offset.saturating_add(page.raw_len as u64).max(end),
            total: page.total,
            // A page may still count what was deleted while it was out.
            rows: self.walked(reached) + shift as usize,
            reached,
            edge,
            overlap: OVERLAP.min(page.raw_len as u64 / 2),
            blind: walk.is_some_and(|w| w.blind) || rows < page.raw_len,
            misses: 0,
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
