//! Undo history of a composer editor (iced's `text_editor` keeps none): the
//! whole text with its selection from before each step, in memory only
//! (never logged, never stored; drafts keep only the current text).
//!
//! Steps, as in a chat editor:
//! - Typed characters are one step per word: a space or line break belongs
//!   to the word before it, the next character starts a new step.
//!   Backspace or Delete pressed in a row is one step.
//! - A run of typing or deleting ends on a cursor move, click or selection,
//!   a pause of `PAUSE`, a change between typing and deleting, and any
//!   change the app makes.
//! - Typing over a selection starts a new step (undo brings the selection
//!   back).
//! - One step each: deleting a selection (also Cut), a paste, an input
//!   method commit of more than one character (one character counts as
//!   typing), an autocomplete insertion, an emoji, mention or text the app
//!   inserts, a format applied by shortcut or button.
//! - An edit that changes nothing is no step. A new step drops the redo
//!   steps.
//! - Only the text is in the history: a quoted message is a chip above the
//!   editor, and undo does not remove it.
//! - The history starts over when the text is replaced: a draft is
//!   restored, the edit of a message starts or ends, a message is sent.
//! - At most `MAX_STEPS` steps and `MAX_BYTES` of text; the oldest go first,
//!   the last step can always be undone.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use iced::widget::text_editor::Edit;

/// Undo steps kept.
pub(super) const MAX_STEPS: usize = 100;
/// Text kept in undo and redo steps together (beyond the nearest step of
/// each, which always stays).
pub(super) const MAX_BYTES: usize = 1 << 20;
/// A pause in typing this long starts a new step.
pub(super) const PAUSE: Duration = Duration::from_secs(1);

/// The text and selection of the editor at one point (`anchor == cursor`:
/// no selection), byte offsets into the `\n`-joined text.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct State {
    pub(super) text: String,
    pub(super) anchor: usize,
    pub(super) cursor: usize,
}

/// What an edit of the user's continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Type,
    Space,
    Erase,
}

impl Kind {
    /// The kind of `edit`; `None`: a step of its own. `selected`: the
    /// editor has a selection.
    pub(super) fn of(edit: &Edit, selected: bool) -> Option<Kind> {
        let typed = |c: char| {
            if c.is_whitespace() {
                Kind::Space
            } else {
                Kind::Type
            }
        };
        match edit {
            Edit::Insert(c) => Some(typed(*c)),
            Edit::Enter => Some(Kind::Space),
            Edit::Paste(s) => {
                let mut chars = s.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Some(typed(c)),
                    _ => None,
                }
            }
            Edit::Backspace | Edit::Delete if !selected => Some(Kind::Erase),
            _ => None,
        }
    }

    /// Whether an edit of kind `next` joins a run of `self`.
    fn joins(self, next: Kind) -> bool {
        matches!(
            (self, next),
            (Kind::Type, Kind::Type | Kind::Space)
                | (Kind::Space, Kind::Space)
                | (Kind::Erase, Kind::Erase)
        )
    }
}

#[derive(Default)]
pub(super) struct History {
    /// Oldest first.
    undo: VecDeque<State>,
    /// The next redo last.
    redo: Vec<State>,
    /// The open run of typing or deleting and the time of its last edit.
    run: Option<(Kind, Instant)>,
    /// Tests: the clock stands still at this time.
    #[cfg(test)]
    frozen: Option<Instant>,
}

impl History {
    pub(super) fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(t) = self.frozen {
            return t;
        }
        Instant::now()
    }

    /// Whether an edit of kind `k` at `now` continues the open run.
    pub(super) fn continues(&self, k: Kind, now: Instant) -> bool {
        self.run
            .is_some_and(|(prev, at)| prev.joins(k) && now.saturating_duration_since(at) < PAUSE)
    }

    /// An edit of kind `k` at `now` opened or continued a run.
    pub(super) fn ran(&mut self, k: Kind, now: Instant) {
        self.run = Some((k, now));
    }

    pub(super) fn end_run(&mut self) {
        self.run = None;
    }

    /// A new step starts from `before`.
    pub(super) fn record(&mut self, before: State) {
        self.undo.push_back(before);
        self.redo.clear();
        self.run = None;
        self.trim();
    }

    /// The state to go back to from `current`, if any.
    pub(super) fn undo(&mut self, current: State) -> Option<State> {
        let back = self.undo.pop_back()?;
        self.redo.push(current);
        self.run = None;
        self.trim();
        Some(back)
    }

    /// The state an undo left, from `current`, if any.
    pub(super) fn redo(&mut self, current: State) -> Option<State> {
        let next = self.redo.pop()?;
        self.undo.push_back(current);
        self.run = None;
        self.trim();
        Some(next)
    }

    pub(super) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.run = None;
    }

    fn trim(&mut self) {
        while self.undo.len() > MAX_STEPS {
            self.undo.pop_front();
        }
        let mut bytes: usize = self
            .undo
            .iter()
            .chain(&self.redo)
            .map(|s| s.text.len())
            .sum();
        while bytes > MAX_BYTES {
            let dropped = if self.undo.len() > 1 {
                self.undo.pop_front()
            } else if self.redo.len() > 1 {
                Some(self.redo.remove(0))
            } else {
                None
            };
            let Some(s) = dropped else { break };
            bytes -= s.text.len();
        }
    }

    #[cfg(test)]
    pub(super) fn freeze(&mut self) {
        self.frozen = Some(Instant::now());
    }

    #[cfg(test)]
    pub(super) fn advance(&mut self, d: Duration) {
        self.frozen = self.frozen.map(|t| t + d);
    }

    #[cfg(test)]
    pub(super) fn lens(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn st(text: &str) -> State {
        State {
            text: text.into(),
            anchor: text.len(),
            cursor: text.len(),
        }
    }

    #[test]
    fn kinds_of_edits() {
        assert_eq!(Kind::of(&Edit::Insert('a'), false), Some(Kind::Type));
        assert_eq!(Kind::of(&Edit::Insert(' '), false), Some(Kind::Space));
        assert_eq!(Kind::of(&Edit::Enter, false), Some(Kind::Space));
        assert_eq!(Kind::of(&Edit::Backspace, false), Some(Kind::Erase));
        assert_eq!(Kind::of(&Edit::Delete, false), Some(Kind::Erase));
        // Deleting a selection (also Cut) is a step of its own.
        assert_eq!(Kind::of(&Edit::Backspace, true), None);
        assert_eq!(Kind::of(&Edit::Delete, true), None);
        // An input method commits one character like a key, more as a paste.
        assert_eq!(
            Kind::of(&Edit::Paste(Arc::new("я".into())), false),
            Some(Kind::Type)
        );
        assert_eq!(Kind::of(&Edit::Paste(Arc::new("你好".into())), false), None);
        assert_eq!(Kind::of(&Edit::Indent, false), None);
    }

    #[test]
    fn runs_join_by_kind_and_pause() {
        let mut h = History::default();
        let t0 = Instant::now();
        assert!(!h.continues(Kind::Type, t0), "no run yet");
        h.ran(Kind::Type, t0);
        assert!(h.continues(Kind::Type, t0));
        assert!(h.continues(Kind::Space, t0));
        assert!(!h.continues(Kind::Erase, t0));
        assert!(h.continues(Kind::Type, t0 + PAUSE - Duration::from_millis(1)));
        assert!(!h.continues(Kind::Type, t0 + PAUSE));
        h.ran(Kind::Space, t0);
        assert!(h.continues(Kind::Space, t0));
        assert!(!h.continues(Kind::Type, t0), "a word after a space");
        h.ran(Kind::Erase, t0);
        assert!(h.continues(Kind::Erase, t0));
        assert!(!h.continues(Kind::Type, t0));
        h.end_run();
        assert!(!h.continues(Kind::Erase, t0));
    }

    #[test]
    fn undo_redo_and_a_new_step_drops_redo() {
        let mut h = History::default();
        assert_eq!(h.undo(st("x")), None);
        h.record(st(""));
        h.record(st("a"));
        assert_eq!(h.undo(st("ab")), Some(st("a")));
        assert_eq!(h.undo(st("a")), Some(st("")));
        assert_eq!(h.undo(st("")), None);
        assert_eq!(h.redo(st("")), Some(st("a")));
        assert_eq!(h.lens(), (1, 1));
        h.record(st("a"));
        assert_eq!(h.lens(), (2, 0));
        assert_eq!(h.redo(st("ax")), None);
    }

    #[test]
    fn bounded_by_steps_and_bytes() {
        let mut h = History::default();
        for i in 0..MAX_STEPS + 20 {
            h.record(st(&i.to_string()));
        }
        assert_eq!(h.lens(), (MAX_STEPS, 0));
        assert_eq!(h.undo.front(), Some(&st("20")), "the oldest go");

        let big = |c: &str| st(&c.repeat(MAX_BYTES / 2 + 1));
        let mut h = History::default();
        h.record(big("a"));
        h.record(big("b"));
        h.record(big("c"));
        assert_eq!(h.lens(), (1, 0));
        assert_eq!(h.undo.back(), Some(&big("c")), "the newest stays");
        // A huge redo step goes from the far end; the nearest one stays.
        let mut h = History::default();
        h.record(st(""));
        h.record(st("x"));
        h.record(st("xy"));
        assert_eq!(h.undo(big("r")), Some(st("xy")));
        assert_eq!(h.undo(big("s")), Some(st("x")));
        assert_eq!(h.undo(big("t")), Some(st("")));
        assert_eq!(h.lens(), (0, 1));
        assert_eq!(h.redo(st("")), Some(big("t")));
    }

    #[test]
    fn clear_forgets_steps_and_run() {
        let mut h = History::default();
        let t0 = Instant::now();
        h.record(st(""));
        h.record(st("a"));
        let _ = h.undo(st("ab"));
        h.ran(Kind::Type, t0);
        h.clear();
        assert_eq!(h.lens(), (0, 0));
        assert!(!h.continues(Kind::Type, t0));
    }
}
