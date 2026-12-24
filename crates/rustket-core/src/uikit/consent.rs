//! Which clicks on message blocks go out at once and which ask first
//! (docs/uikit.md §3.2). A message names an app; it does not prove that the
//! app wrote it. A click passes when the author's user record says it is the
//! user of the app that gets the click, else the person is asked, once for
//! each button. The buttons of the server's own `mention-core` pass when they
//! name the reader's own message and people mentioned in it.
//!
//! Kept in memory for the session only.

use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::time::{Duration, Instant};

use rocketchat::RcDate;
use rocketchat::models::{AppInfo, Message, User};
use serde_json::Value;

use super::scratch::{ActionRequest, SurfaceKey};
use super::trust::{MENTION_APP, VIDEOCONF_APP, actions_allowed, resolved};

/// Authors remembered; when full all are looked up anew.
const AUTHORS_MAX: usize = 1024;
/// Answers remembered; the oldest go first.
const ANSWERS_MAX: usize = 1024;
/// Clicks that wait for an author's record at one time.
const WAITING_MAX: usize = 8;
/// App users with an older name that were answered with a yes; when full all
/// are asked about anew.
const UNLISTED_MAX: usize = 1024;
/// A lookup older than this has lost its answer.
pub const LOOK_LOST: Duration = Duration::from_secs(6);
/// The same for the list of apps, which a server may take long to make.
const APPS_LOST: Duration = Duration::from_secs(120);
/// Begins the mark of an element that waits for an author's record, in place
/// of the trigger of its request.
const AUTHOR_MARK: &str = "#author:";

/// The mark of an element that waits for the record of `uid`.
pub fn author_mark(uid: &str) -> String {
    format!("{AUTHOR_MARK}{uid}")
}

/// Whether `mark` is one of [`author_mark`]'s.
pub(super) fn is_author_mark(mark: &str) -> bool {
    mark.starts_with(AUTHOR_MARK)
}
/// `User::kind` of an app's own user.
const APP_USER: &str = "app";

/// An installed app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRef {
    pub id: String,
    pub name: String,
    pub slug: String,
}

impl AppRef {
    /// The username the server gives an app's own user when the app is
    /// installed, made from the slug of that time. An update may change the
    /// slug and leaves the user as it is; then no listed app has the user's
    /// name ([`Why::Unlisted`]).
    pub fn username(&self) -> String {
        format!("{}.bot", self.slug)
    }
}

impl From<AppInfo> for AppRef {
    fn from(a: AppInfo) -> Self {
        Self {
            id: a.id,
            name: a.name,
            slug: a.name_slug,
        }
    }
}

/// What the user record of a message's author says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    /// The user of an app.
    pub app: bool,
    pub username: String,
}

impl Author {
    /// The record of user `uid`. `users.info` looks a username up as well, so
    /// a record of another id says nothing.
    pub fn of(uid: &str, user: &User) -> Option<Self> {
        (user.id == uid).then(|| Self {
            app: user.kind.as_deref() == Some(APP_USER),
            username: user.username.clone().unwrap_or_default(),
        })
    }
}

/// Someone a `mention-core` button names. `add-users` acts on the username,
/// `share-message` on the id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub username: String,
}

/// What a button of a core app would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreAsk {
    AddUsers(Vec<Named>),
    ShareMessage(Vec<Named>),
    Other,
}

/// Why a click asks first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// This user wrote the message, not the app.
    Author(String),
    /// Nobody could say who wrote it.
    Unknown,
    /// The app user with this id wrote it, whose name no listed app has: the
    /// app itself under an older name, or one that is gone. A yes holds for
    /// all this user's messages and the same app, for as long as no listed
    /// app has the name.
    Unlisted(String),
    /// A button of a core app that is not about the reader's own message.
    Core(CoreAsk),
}

/// What happens to a click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// The person said no to this field.
    Refused,
    /// The record of this user (and the list of apps) is needed first.
    Look(String),
    Ask(Why),
}

/// A click as it was made: what is sent after a yes, whatever the message
/// says by then.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub req: ActionRequest,
    /// The element's value once sent.
    pub value: Option<Value>,
    /// Text the reader types: one answer counts for the whole field.
    pub typed: bool,
    /// The app user a yes counts for as well ([`Why::Unlisted`]).
    pub unlisted: Option<String>,
    /// When the message the person saw was last edited.
    pub edited: Option<RcDate>,
}

impl Held {
    pub fn new(req: ActionRequest, value: Option<Value>, typed: bool) -> Self {
        Self {
            req,
            value,
            typed,
            unlisted: None,
            edited: None,
        }
    }
}

/// See the module documentation.
#[derive(Debug, Clone, Default)]
pub struct Consent {
    apps: Option<Vec<AppRef>>,
    /// The apps changed since the list was read.
    stale: bool,
    /// The list is being read since then.
    reading: Option<Instant>,
    /// The apps changed while the list was being read.
    changed: bool,
    authors: HashMap<String, Author>,
    /// Users whose clicks wait, for the user's record or the list of apps,
    /// and since when.
    looking: HashMap<String, Instant>,
    /// Clicks waiting for a record, with the user.
    waiting: Vec<(String, Held)>,
    /// Answers by [`Consent::answer_key`]. The keys of this hash are random,
    /// so no message can be made to share another's answer.
    answers: HashMap<u64, bool, RandomState>,
    order: VecDeque<u64>,
    /// Author and app id of every yes to [`Why::Unlisted`].
    unlisted: HashSet<(String, String)>,
}

impl Consent {
    pub fn app(&self, id: &str) -> Option<&AppRef> {
        self.apps.iter().flatten().find(|a| a.id == id)
    }

    /// Whether the list of apps should be read (again) with a click.
    pub fn apps_due(&self) -> bool {
        self.apps.is_none() || self.stale
    }

    /// Whether to read the list now: one read at a time.
    pub fn start_apps(&mut self, now: Instant) -> bool {
        if self.apps_coming(now) {
            return false;
        }
        self.reading = Some(now);
        self.changed = false;
        true
    }

    /// Whether the list is being read.
    pub fn apps_coming(&self, now: Instant) -> bool {
        self.reading
            .is_some_and(|t| now.saturating_duration_since(t) < APPS_LOST)
    }

    /// The list could not be read.
    pub fn apps_failed(&mut self) {
        self.reading = None;
    }

    pub(super) fn set_apps(&mut self, apps: Vec<AppRef>) {
        self.apps = Some(apps);
        self.stale = self.reading.take().is_some() && self.changed;
    }

    pub(super) fn apps_changed(&mut self) {
        self.stale = true;
        self.changed = true;
    }

    pub(super) fn remove_app(&mut self, id: &str) {
        self.apps.iter_mut().for_each(|l| l.retain(|a| a.id != id));
        self.apps_changed();
    }

    pub fn knows_author(&self, uid: &str) -> bool {
        self.authors.contains_key(uid)
    }

    pub fn author(&self, uid: &str) -> Option<&Author> {
        self.authors.get(uid)
    }

    pub fn set_author(&mut self, uid: &str, author: Author) {
        if self.authors.len() >= AUTHORS_MAX && !self.authors.contains_key(uid) {
            self.authors.clear();
        }
        self.authors.insert(uid.to_owned(), author);
    }

    /// Holds a click until more is known about `uid`; a newer text of a field
    /// replaces the older one. `None`: too many wait. `Some(true)`: nobody
    /// asks yet, or the answer was lost ([`LOOK_LOST`]).
    pub fn wait(&mut self, uid: &str, held: Held, now: Instant) -> Option<bool> {
        let key = held.req.key();
        match self.waiting.iter().position(|(_, h)| h.req.key() == key) {
            Some(i) => self.waiting[i] = (uid.to_owned(), held),
            None if self.waiting.len() >= WAITING_MAX => return None,
            None => self.waiting.push((uid.to_owned(), held)),
        }
        if self.looks(uid, now) {
            return Some(false);
        }
        self.looking.insert(uid.to_owned(), now);
        Some(true)
    }

    fn looks(&self, uid: &str, now: Instant) -> bool {
        self.looking
            .get(uid)
            .is_some_and(|t| now.saturating_duration_since(*t) < LOOK_LOST)
    }

    /// Since when clicks wait for `uid`.
    pub fn looking_since(&self, uid: &str) -> Option<Instant> {
        self.looking.get(uid).copied()
    }

    /// The users whose clicks wait.
    pub fn awaited(&self) -> Vec<String> {
        self.looking.keys().cloned().collect()
    }

    /// The users whose lookup lost its answer.
    pub(super) fn lost(&self, now: Instant) -> Vec<String> {
        let lost = |uid: &&String| !self.looks(uid, now);
        self.looking.keys().filter(lost).cloned().collect()
    }

    /// The session ended, and with it every answer that was awaited.
    pub(super) fn session_ended(&mut self) {
        self.looking.clear();
        self.waiting.clear();
        self.reading = None;
    }

    /// The wait for `uid` ended: the clicks that waited.
    pub fn looked(&mut self, uid: &str) -> Vec<Held> {
        self.looking.remove(uid);
        let (mine, rest) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(u, _)| u == uid);
        self.waiting = rest;
        let mine: Vec<(String, Held)> = mine;
        mine.into_iter().map(|(_, h)| h).collect()
    }

    /// One answer holds for a message as it was edited last, app, block,
    /// action, value and address; for a text field whatever the edits and the
    /// text.
    fn answer_key(&self, held: &Held) -> u64 {
        let r = &held.req;
        let (rid, mid) = match &r.surface {
            SurfaceKey::Message { rid, mid, .. } => (rid.as_str(), mid.as_str()),
            _ => ("", ""),
        };
        let place = r.block_id.is_empty().then_some(r.block);
        let seen = (!held.typed).then(|| (r.value.as_ref().map(Value::to_string), held.edited));
        self.answers.hasher().hash_one((
            (rid, mid, r.app_id.as_deref()),
            (r.block_id.as_str(), place, r.action_id.as_str()),
            (seen, r.url.as_deref()),
        ))
    }

    /// Remembers a yes, and a no to a field that is typed into (its next
    /// character would ask again).
    pub fn answer(&mut self, held: &Held, yes: bool) {
        if !yes && !held.typed {
            return;
        }
        if yes && let (Some(uid), Some(app)) = (&held.unlisted, &held.req.app_id) {
            if self.unlisted.len() >= UNLISTED_MAX {
                self.unlisted.clear();
            }
            self.unlisted.insert((uid.clone(), app.clone()));
        }
        let key = self.answer_key(held);
        if self.answers.insert(key, yes).is_none() {
            self.order.push_back(key);
        }
        if self.order.len() > ANSWERS_MAX
            && let Some(old) = self.order.pop_front()
        {
            self.answers.remove(&old);
        }
    }

    /// Forgets the no to a field, which was emptied.
    pub fn forget_no(&mut self, held: &Held) {
        let key = self.answer_key(held);
        if self.answers.get(&key) == Some(&false) {
            self.answers.remove(&key);
            self.order.retain(|k| *k != key);
        }
    }

    /// What happens to `held`, a click on `msg`. `named`: the reader's own
    /// message with the id of the button's block, of the same room.
    /// `looked`: the lookup has just ended, whatever it brought.
    pub fn verdict(
        &self,
        msg: &Message,
        is_ephemeral: bool,
        held: &Held,
        named: Option<&Message>,
        looked: bool,
    ) -> Verdict {
        let r = &held.req;
        let app = resolved(r.app_id.as_deref());
        // What may not be sent at all needs no question; the information
        // button of a call goes to the server's own app.
        if !actions_allowed(msg, is_ephemeral, r.in_video_conf, app, &r.action_id)
            || (r.in_video_conf && app.is_none_or(|a| a == VIDEOCONF_APP))
        {
            return Verdict::Pass;
        }
        let Some(app) = app else {
            return Verdict::Pass;
        };
        match self.answers.get(&self.answer_key(held)) {
            Some(true) => return Verdict::Pass,
            Some(false) => return Verdict::Refused,
            None => {}
        }
        if app.ends_with("-core") {
            return match core_ask(app, &r.action_id, r.value.as_ref(), named) {
                Some(ask) => Verdict::Ask(Why::Core(ask)),
                None => Verdict::Pass,
            };
        }
        let uid = msg.u.id.as_str();
        let look = || Verdict::Look(uid.to_owned());
        let Some(author) = self.authors.get(uid) else {
            return if looked || uid.is_empty() {
                Verdict::Ask(Why::Unknown)
            } else {
                look()
            };
        };
        if !author.app {
            return Verdict::Ask(Why::Author(author.username.clone()));
        }
        let of_app = self.app(app).map(AppRef::username);
        if of_app.as_deref() == Some(author.username.as_str()) && (!self.stale || looked) {
            return Verdict::Pass;
        }
        // The list is there and nothing changed since.
        let sure = !self.apps_due();
        let listed = self
            .apps
            .iter()
            .flatten()
            .any(|a| a.username() == author.username);
        let known = || (uid.to_owned(), app.to_owned());
        if sure && !listed && self.unlisted.contains(&known()) {
            return Verdict::Pass;
        }
        if !looked && (!sure || of_app.is_none()) {
            return look();
        }
        Verdict::Ask(if listed {
            Why::Author(author.username.clone())
        } else if sure {
            Why::Unlisted(uid.to_owned())
        } else {
            Why::Unknown
        })
    }
}

/// What the button `action_id` of core app `app` has to ask: nothing for
/// "dismiss" (it only writes to the reader) and for people mentioned in the
/// reader's own message `named`.
fn core_ask(
    app: &str,
    action_id: &str,
    value: Option<&Value>,
    named: Option<&Message>,
) -> Option<CoreAsk> {
    if app != MENTION_APP {
        return Some(CoreAsk::Other);
    }
    let ask = match action_id {
        "dismiss" => return None,
        "add-users" => CoreAsk::AddUsers,
        "share-message" => CoreAsk::ShareMessage,
        _ => return Some(CoreAsk::Other),
    };
    let Some(mut people) = people(value).filter(|p| !p.is_empty()) else {
        return Some(CoreAsk::Other);
    };
    let mentioned = |p: &Named| {
        named
            .and_then(|m| m.mentions.as_ref())
            .into_iter()
            .flatten()
            .any(|m| m.id == p.id && m.username.as_deref() == Some(p.username.as_str()))
    };
    // The question names the first few: those who are not mentioned.
    people.sort_by_key(mentioned);
    (!people.iter().all(mentioned)).then(|| ask(people))
}

/// The people in the value of a `mention-core` button, a JSON text; `None`
/// when an entry is not one.
fn people(value: Option<&Value>) -> Option<Vec<Named>> {
    let list: Vec<Value> = serde_json::from_str(value?.as_str()?).ok()?;
    list.iter()
        .map(|p| {
            let text = |k: &str| p.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
            Some(Named {
                id: text("_id")?.to_owned(),
                username: text("username")?.to_owned(),
            })
        })
        .collect()
}
