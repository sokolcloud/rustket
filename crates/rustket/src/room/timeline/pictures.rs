//! The row of pictures the viewer goes along: those of the messages (or
//! files) loaded where the picture was opened, oldest first, and the place of
//! the shown one in it. The rule of what is in the row stands in
//! [`of_messages`] and [`of_files`]; how the place follows changes in [`Walk`].
//! A room and a thread tell an open viewer of their changes; the files, search,
//! pinned and starred lists of the pages they load and of deletions.

use std::collections::{HashMap, HashSet};

use rocketchat::ServerUrl;
use rocketchat::models::{FileItem, Message as RcMessage};
use rustket_core::Workspace;
use rustket_core::timeline::Pagination;

use super::interact::Source;
use super::list::{self, CollapseCache, IGNORED_REVEAL};
use crate::images::MAX_DOWNLOAD_BYTES;
use crate::room::render::{ImageRef, Picture, RenderState, file_picture, pictures};

/// What lies before the oldest picture of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Older {
    /// Nothing: the row is whole.
    #[default]
    Nothing,
    /// Pages that are not loaded.
    More,
    /// The next page is on its way.
    Loading,
    /// The last page could not be loaded; asking again is possible.
    Failed,
}

impl Older {
    fn of(p: &Pagination) -> Self {
        if p.loading_before {
            Self::Loading
        } else if p.error.is_some() {
            Self::Failed
        } else if p.has_more_before || !p.loaded {
            Self::More
        } else {
            Self::Nothing
        }
    }
}

/// The pictures that can be gone to, oldest first.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Row {
    pub pictures: Vec<Picture>,
    pub older: Older,
    /// Where an older page comes in: after the pictures of a thread's parent.
    pub gap: usize,
    /// The time (ms) from which on the messages are loaded, unless all are.
    pub from: Option<i64>,
}

impl Row {
    fn place(&self, image: &ImageRef) -> Option<usize> {
        self.pictures.iter().position(|p| p.is(image))
    }

    /// The first place of every picture.
    fn places(&self) -> HashMap<(&str, &str), usize> {
        let mut places = HashMap::with_capacity(self.pictures.len());
        for (at, p) in self.pictures.iter().enumerate() {
            places.entry(p.key()).or_insert(at);
        }
        places
    }
}

/// The pictures of `messages` (oldest first) that open in the viewer: none of
/// a row that is collapsed (an ignored or blocked author, a hidden word).
pub(crate) fn of_messages<'a>(
    messages: impl IntoIterator<Item = &'a RcMessage>,
    server: &ServerUrl,
    state: &RenderState,
    collapsed: impl Fn(&RcMessage) -> bool,
) -> Vec<Picture> {
    let mut out: Vec<Picture> = Vec::new();
    for m in messages {
        let of_message = pictures(m, server, state);
        if of_message.is_empty() || collapsed(m) {
            continue;
        }
        // The same file twice in a message is one place.
        let mut seen = HashSet::with_capacity(of_message.len());
        let first: Vec<bool> = of_message.iter().map(|p| seen.insert(p.key())).collect();
        let kept = of_message.into_iter().zip(first);
        out.extend(kept.filter_map(|(p, first)| first.then_some(p)));
    }
    out
}

/// The row of a room's timeline or of a thread; `None` while nothing of it is
/// loaded.
pub(crate) fn of_source(
    ws: &Workspace,
    rid: &str,
    source: &Source,
    server: &ServerUrl,
    state: &RenderState,
    words: &rustket_core::word_filter::HiddenWords,
    cache: &CollapseCache,
) -> Option<Row> {
    let (tl, parent) = match source {
        Source::Room => (ws.timeline(rid), None),
        Source::Thread(tmid) => {
            let t = ws.thread(tmid);
            (t, t.and_then(|t| t.parent()))
        }
    };
    let tl = tl.filter(|t| t.pagination.loaded || !t.is_empty())?;
    let visible = list::visible_in(ws, rid);
    let collapsed = |m: &RcMessage| {
        !state.is_toggled(&m.id, IGNORED_REVEAL)
            && list::collapse_reason(ws, rid, m, words, cache).is_some()
    };
    let mut pictures = of_messages(parent, server, state, collapsed);
    let gap = pictures.len();
    let replies = tl.iter().map(|i| &i.message);
    let replies = replies.filter(|m| visible(m) && parent.is_none_or(|p| p.id != m.id));
    pictures.extend(of_messages(replies, server, state, collapsed));
    Some(Row {
        pictures,
        older: Older::of(&tl.pagination),
        gap,
        from: tl.loaded_from(),
    })
}

/// The pictures of a files list, which has the newest first.
pub(crate) fn of_files(files: &[FileItem], server: &ServerUrl) -> Vec<Picture> {
    let of_file = |f| file_picture(f, server);
    files.iter().rev().filter_map(of_file).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Older,
    Newer,
}

/// What a step asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Another picture is shown.
    Moved,
    /// The next older page is to be loaded.
    Load,
    /// There is nothing that way.
    Stays,
}

/// Whether the shown picture is in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stand {
    In,
    /// Deleted, or no longer to be seen.
    Gone,
    /// Its part of the history is not loaded any more: it stays on the screen.
    Unloaded,
}

/// The place of the shown picture in its row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Walk {
    row: Row,
    shown: Picture,
    /// Of the shown picture; when it is not in the row, of the one after it.
    at: usize,
    stand: Stand,
    /// A step to an older picture waits for the page it asked for.
    waits: bool,
    /// The way of the last step.
    way: Option<Way>,
    /// An older page was asked for since the shown picture was deleted
    /// ([`Self::leave`]).
    asked: bool,
}

impl Walk {
    /// `None` when `image` is not in `row` (a picture inside a quote): it is
    /// shown alone.
    pub fn new(row: Row, image: &ImageRef) -> Option<Self> {
        let at = row.place(image)?;
        Some(Self {
            shown: row.pictures[at].clone(),
            row,
            at,
            stand: Stand::In,
            waits: false,
            way: None,
            asked: false,
        })
    }

    pub fn shown(&self) -> &Picture {
        &self.shown
    }

    /// The shown picture is no longer among the messages.
    pub fn is_gone(&self) -> bool {
        self.stand == Stand::Gone
    }

    /// Whether the person has gone on from the picture that was opened.
    pub fn has_moved(&self) -> bool {
        self.way.is_some()
    }

    /// What lies beyond the oldest loaded picture, when that is the shown one.
    pub fn older(&self) -> Option<Older> {
        self.before_gap().then_some(self.row.older)
    }

    fn before_gap(&self) -> bool {
        self.at == self.row.gap && self.row.older != Older::Nothing
    }

    fn place_that_way(&self, way: Way) -> Option<usize> {
        match way {
            Way::Older => self.at.checked_sub(1),
            Way::Newer => Some(self.at + usize::from(self.stand == Stand::In))
                .filter(|n| *n < self.row.pictures.len()),
        }
    }

    pub fn can(&self, way: Way) -> bool {
        self.place_that_way(way).is_some() || way == Way::Older && self.before_gap()
    }

    /// The place among all, once all are known.
    pub fn place(&self) -> Option<(usize, usize)> {
        let all = self.row.pictures.len();
        let known = self.row.older == Older::Nothing && self.stand == Stand::In;
        (known && all > 1).then_some((self.at + 1, all))
    }

    pub fn step(&mut self, way: Way) -> Step {
        self.waits = false;
        if way == Way::Older && self.before_gap() {
            self.waits = true;
            return match self.row.older {
                Older::Loading => Step::Stays,
                _ => Step::Load,
            };
        }
        self.go(way)
    }

    /// A step waits for an older page.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// The person does something with the shown picture: a step that waits for
    /// an older page is not made any more.
    pub fn stay(&mut self) {
        self.waits = false;
    }

    fn go(&mut self, way: Way) -> Step {
        let Some(at) = self.place_that_way(way) else {
            return Step::Stays;
        };
        self.at = at;
        self.shown = self.row.pictures[at].clone();
        self.stand = Stand::In;
        self.way = Some(way);
        self.asked = false;
        Step::Moved
    }

    /// On from a deleted picture: the way the person was going, else the other
    /// one, to a newer picture first. A step that waits for an older page is
    /// made first. With no other picture loaded one older page is asked for;
    /// when it could not be loaded or has no picture, the rest is left to the
    /// person. `None`: there is nowhere to go.
    pub fn leave(&mut self) -> Option<Step> {
        if self.stand != Stand::Gone {
            return Some(Step::Stays);
        }
        if self.waits {
            self.asked = true;
            return Some(Step::Stays);
        }
        let (first, then) = match self.way {
            Some(Way::Older) => (Way::Older, Way::Newer),
            _ => (Way::Newer, Way::Older),
        };
        let step = match self.go(first) {
            Step::Stays => self.go(then),
            moved => moved,
        };
        match step {
            Step::Stays if self.before_gap() => {
                if self.row.older == Older::Failed || std::mem::replace(&mut self.asked, true) {
                    return Some(Step::Stays);
                }
                Some(self.step(Way::Older))
            }
            Step::Stays => None,
            moved => Some(moved),
        }
    }

    /// The row as it is now: the shown picture stays, wherever it stands.
    /// A step that waited for an older page is made when the page is there.
    pub fn follow(&mut self, row: Row) -> Step {
        let old = &self.row.pictures;
        let stays = |p: &&Picture| p.is(&self.shown.image);
        let place = match row.pictures.get(self.at).filter(stays) {
            Some(_) => Some(self.at),
            None => row.place(&self.shown.image),
        };
        let was_in = self.stand == Stand::In;
        let below = row
            .from
            .zip(self.shown.ts)
            .is_some_and(|(from, ts)| ts < from);
        self.stand = match place {
            Some(_) => Stand::In,
            None if below => Stand::Unloaded,
            None => Stand::Gone,
        };
        self.at = place.unwrap_or_else(|| {
            let places = row.places();
            let find = |p: &Picture| places.get(&p.key()).copied();
            let (before, after) = old.split_at(self.at.min(old.len()));
            let after = after.iter().skip(usize::from(was_in));
            let newer = after.clone().find_map(find);
            let older = before.iter().rev().find_map(find).map(|p| p + 1);
            // Nothing is left around it: its time tells.
            let by_time = || row.pictures.partition_point(|p| p.ts <= self.shown.ts);
            older.or(newer).unwrap_or_else(by_time)
        });
        self.row = row;
        if !self.waits || self.row.older == Older::Loading {
            return Step::Stays;
        }
        self.waits = false;
        if self.before_gap() {
            // Not one picture on the page, or no page.
            return Step::Stays;
        }
        self.go(Way::Older)
    }

    /// The pictures next to the shown one.
    pub fn neighbours(&self) -> impl Iterator<Item = &Picture> {
        [Way::Older, Way::Newer]
            .into_iter()
            .filter_map(|w| self.row.pictures.get(self.place_that_way(w)?))
    }

    /// The one that may be fetched beforehand: a step further on the way
    /// taken, unless it is known to be larger than what is loaded unasked.
    pub fn ahead(&self) -> Option<&Picture> {
        let next = self.row.pictures.get(self.place_that_way(self.way?)?)?;
        let fits = next.size.is_none_or(|s| s <= MAX_DOWNLOAD_BYTES);
        fits.then_some(next)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "pictures_tests.rs"]
mod tests;
