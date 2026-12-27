//! Image service: avatars (and later attachments) fetched through the server's
//! `RestClient::download`, decoded off the UI thread, kept in a memory LRU and
//! a private per-server disk cache keyed by URL.
//!
//! Safety rules:
//! - SVG is never parsed. Rocket.Chat's default avatars are SVG letter
//!   avatars; for them (and any SVG answer) the local initials avatar is shown
//!   and that decision is cached (memory and disk), so it is not refetched. An
//!   SVG for the server's own picture counts only when it was asked for with the
//!   account's credentials: without them the server answers with letters.
//! - Raster images are decoded here with dimension/allocation limits (no
//!   decompression bombs), at most [`MAX_CONCURRENT_DECODES`] at a time, and
//!   avatars are downscaled to [`AVATAR_MAX_PX`] before caching. The disk cache
//!   stores the decoded image (PNG, at most [`IMAGE_MAX_PX`]), not the source; the
//!   memory keeps it at [`SHOWN_MAX`], and as large as the disk has it only for the
//!   picture viewer ([`Images::get_full`]).
//! - Downloads are streamed with a byte limit.
//! - The disk cache lives in `0700` directories, one per server, files `0600`.
//!   Every server has a cache generation; purging (logout, removal) bumps it and
//!   results of older generations are dropped by the app, which also does the
//!   disk write, so in-flight fetches cannot repopulate a purged cache.
//! - The memory LRU is bounded by entry count and bytes ([`MEMORY_BUDGET`]). What
//!   the last pass of the views showed is not evicted, so that shown pictures do
//!   not fetch each other out: it may take one and a half times the bytes (384 MiB)
//!   and four times the entries. Past the budget those asked for longest ago are
//!   kept at a quarter of their area, for as long as they are kept; where not even
//!   that fits, those asked for last stay and the others wait for room (`Crowded`).
//!   Room is for 932 of the largest at a quarter, or 4096 of any size.
//!   The initials and failure sets are bounded too ([`MAX_INITIALS`],
//!   [`MAX_FAILED`]), so a long session does not grow without limit.
//! - The disk cache is capped ([`set_disk_cap_mb`], Settings → Storage): when
//!   it grows past the cap the oldest files (by modification time; a hit on a
//!   versioned entry refreshes it) are deleted down to 90% ([`trim_disk`]).
//! - At most [`MAX_FETCHES_PER_SERVER`] fetches of the server's own asset
//!   routes and [`MAX_FOREIGN_FETCHES_PER_SERVER`] of other URLs (message
//!   content) run per server; the rest wait in a queue served newest request
//!   first (what the last frame showed). Every network fetch ends after
//!   [`FETCH_DEADLINE`], so a trickling host cannot hold a slot.
//!
//! Views only read ([`Images::get`], [`Images::avatar`]). Misses are recorded
//! and fetched after the next update, or right after the next frame (the app
//! listens for redraws while [`VIEW_MISSES`] is set, which only a request that
//! is new does). Components should request what they will show from
//! `update`/`on_changes` with [`Images::want`]. Memoised views take
//! [`Images::state`] into their key: it changes when they have to ask again.
//!
//! A failed fetch is tried again after a pause that doubles ([`pause`]), one
//! that the network failed also when the server is reached again.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use ::image::metadata::Orientation;
use ::image::{DynamicImage, ImageDecoder};
use iced::futures::StreamExt;
use iced::widget::image;
use rocketchat::{RestClient, ServerUrl};
use rustket_core::ServerId;
use rustket_core::room_list::Avatar;
use rustket_ui::widget::AvatarSource;
use sha2::{Digest, Sha256};

/// Avatar pixel size requested from the server.
pub const AVATAR_PX: u32 = 64;
/// Avatars are downscaled to at most this size (×2 of the largest display size).
pub const AVATAR_MAX_PX: u32 = 128;
/// Other images (attachments) are downscaled to at most this size.
pub const IMAGE_MAX_PX: u32 = 1600;
/// The box an image is kept in for the views: twice the largest one they draw.
pub const SHOWN_MAX: (u32, u32) = (720, 600);
/// Minimum memory LRU capacity (entries).
pub const MEMORY_CAPACITY: usize = 1024;
/// Memory LRU byte budget (decoded RGBA).
pub const MEMORY_BUDGET: usize = 256 * 1024 * 1024;
/// Most initials decisions kept in memory (they are cheap to restore from the
/// disk markers).
pub const MAX_INITIALS: usize = 50_000;
/// Most failures remembered for the backoff, with the pictures that wait for
/// room. While the views show that many, nothing new is asked for.
pub const MAX_FAILED: usize = 4096;
/// Up to this many bytes a picture is a face or an emoji: evicted after the
/// larger ones, and not made smaller.
const FACE_BYTES: usize = (AVATAR_MAX_PX * AVATAR_MAX_PX * 4) as usize;
/// One megabyte (decimal, as Settings → Storage labels the cap).
pub const MB: u64 = 1_000_000;
/// Disk entries of URLs without an `etag` are revalidated after this age.
pub const UNVERSIONED_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// First and longest pause after a failure of the network.
const NETWORK_PAUSE: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(300)];
/// First and longest pause after a refusal or an image that cannot be shown.
const REFUSED_PAUSE: [Duration; 2] = [Duration::from_secs(300), Duration::from_secs(3600)];
/// Timers for pictures that are due again fire at least this far apart.
const WAKE_MIN: Duration = Duration::from_secs(1);
/// Largest download accepted.
pub const MAX_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024;
/// Largest source dimension accepted.
pub const MAX_DIMENSION: u32 = 10_000;
/// Largest decode allocation accepted.
pub const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
/// Raster decodes running at the same time.
pub const MAX_CONCURRENT_DECODES: usize = 4;
/// Fetches (disk or network) of the server's own asset routes (avatars,
/// emoji, uploads) running at the same time per server.
pub const MAX_FETCHES_PER_SERVER: usize = 12;
/// Fetches of other URLs (attachment `image_url`s on foreign hosts, other
/// paths) per server: a separate pool, so they never take the avatar slots.
pub const MAX_FOREIGN_FETCHES_PER_SERVER: usize = 4;
/// Total time a network download may take (connect, headers and body).
pub const FETCH_DEADLINE: Duration = Duration::from_secs(60);

/// Set when a view recorded a miss; the app flushes it after the next frame.
pub static VIEW_MISSES: AtomicBool = AtomicBool::new(false);

/// A URL to fetch with a given server's client (auth, TLS pins), tagged with
/// the server's cache generation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageRequest {
    pub server_id: ServerId,
    pub url: String,
    /// As large as it is kept on the disk, for the picture viewer.
    pub full: bool,
}

/// Ends the key of an image in full size. No request has a NUL in its URL.
const FULL: &str = "\0full";

/// What an image is known by: its URL, marked for the full size.
fn key_of(url: &str, full: bool) -> Cow<'_, str> {
    if full {
        format!("{url}{FULL}").into()
    } else {
        url.into()
    }
}

impl ImageRequest {
    /// The request of a view that draws the image in a box of its own.
    pub fn new(server_id: ServerId, url: String) -> Self {
        Self {
            server_id,
            url,
            full: false,
        }
    }

    /// The name [`Images::finish`] knows it by.
    pub fn key(&self) -> String {
        key_of(&self.url, self.full).into_owned()
    }
}

/// Decoded image ready for widgets.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// May have fewer pixels than `width` and `height` say, which the views
    /// lay it out by.
    pub handle: image::Handle,
    pub width: u32,
    pub height: u32,
}

impl Loaded {
    fn bytes(&self) -> usize {
        (self.width as usize * self.height as usize * 4).max(64)
    }

    /// The same picture with a quarter of its pixels.
    fn quarter(&self) -> image::Handle {
        let image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = &self.handle
        else {
            return self.handle.clone();
        };
        let all = ::image::ImageBuffer::<::image::Rgba<u8>, _>::from_raw(
            *width,
            *height,
            pixels.as_ref(),
        );
        let Some(all) = all else {
            return self.handle.clone();
        };
        let (w, h) = ((width / 2).max(1), (height / 2).max(1));
        let small = ::image::imageops::thumbnail(&all, w, h);
        image::Handle::from_rgba(w, h, small.into_raw())
    }
}

/// What a fetch produced.
#[derive(Debug, Clone)]
pub enum Fetched {
    Image(Loaded),
    /// The copy on the disk is old and the network failed: shown, and asked for
    /// again like a failure.
    Old(Loaded),
    /// The source is SVG (e.g. a default letter avatar): use initials.
    Initials,
}

/// Why a fetch failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchError {
    pub text: String,
    /// The network or a server that is down, not the picture: worth another
    /// try once the server is reached again ([`Images::retry_failed`]).
    pub network: bool,
    /// Not tried: where it leads is allowed or not only by the server's next
    /// answer (`RestClient::download_now`).
    pub unanswered: bool,
}

impl FetchError {
    fn timed_out() -> Self {
        Self::network("image fetch timed out")
    }

    fn network(text: &str) -> Self {
        Self {
            network: true,
            ..text.into()
        }
    }

    pub fn unanswered() -> Self {
        Self {
            unanswered: true,
            ..Self::network("waits for the server")
        }
    }

    /// `text` for a request that failed with `e`.
    pub fn of(e: &rocketchat::Error, text: String) -> Self {
        use rocketchat::Error as E;
        Self {
            network: e.is_transient() || matches!(e, E::Http(_) | E::Io(_)),
            ..text.into()
        }
    }
}

impl From<String> for FetchError {
    fn from(text: String) -> Self {
        Self {
            text,
            network: false,
            unanswered: false,
        }
    }
}

impl From<&str> for FetchError {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<rocketchat::Error> for FetchError {
    fn from(e: rocketchat::Error) -> Self {
        Self::of(&e, e.to_string())
    }
}

/// A fetch result plus the disk-cache write the app performs if the server's
/// cache generation is still current.
#[derive(Debug, Clone)]
pub struct FetchResult {
    pub fetched: Result<Fetched, FetchError>,
    pub write: Option<(PathBuf, Vec<u8>)>,
}

struct Entry {
    loaded: Loaded,
    /// Of the pixels that are kept.
    bytes: usize,
    /// Kept at a quarter of its area.
    small: bool,
    used: Cell<u64>,
    /// The last pass of the views that showed it.
    seen: Cell<u64>,
    /// The last pass that showed it in a list beside the rooms.
    beside: Cell<u64>,
    /// When it was asked for: a higher number later.
    asked: u64,
    /// Another one for every picture and size that comes here.
    stamp: u64,
}

impl Entry {
    fn is_face(&self) -> bool {
        self.loaded.bytes() <= FACE_BYTES
    }
}

/// There was no room for a shown picture: asked for again as soon as there is
/// ([`Images::make_way`]), or when it is shown anew.
struct Crowded {
    /// What it takes at a quarter of its area.
    bytes: usize,
    asked: u64,
    seen: Cell<u64>,
    /// Room is kept for it.
    called: bool,
}

/// What a view shows of an image: part of the key of a memoised one. It changes
/// when the image comes, goes or is another one, when a fetch failed and when it
/// is to be asked for again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct State {
    /// 0: nothing, 1: initials, else the picture's [`Entry::stamp`].
    shown: u64,
    /// The last failure's [`Failed::stamp`], or 0.
    failed: u64,
    due: bool,
    /// Waits for room.
    crowded: bool,
}

#[derive(Debug, Clone, Copy)]
struct Queued {
    /// (batch, order): later batches are served first.
    at: (u64, u64),
    /// Given back because the server had not answered yet.
    unanswered: bool,
}

pub struct Images {
    cache: HashMap<String, Entry>,
    /// URLs whose answer was SVG: shown as initials, not refetched.
    initials: HashSet<String>,
    bytes: usize,
    clock: Cell<u64>,
    /// Passes of the views so far ([`Self::begin_pass`]).
    pass: Cell<u64>,
    capacity: usize,
    budget: usize,
    /// URL → running fetch.
    in_flight: HashMap<String, InFlight>,
    failed: HashMap<String, Failed>,
    crowded: HashMap<String, Crowded>,
    /// When the timer for the next failed fetch that is due fires.
    wake: Option<Instant>,
    wanted: RefCell<HashMap<ImageRequest, Queued>>,
    /// Current batch (bumped by every [`Self::take_wanted`]) and order counter.
    want_batch: Cell<u64>,
    want_seq: Cell<u64>,
    generations: HashMap<ServerId, u64>,
    disk_dir: Option<PathBuf>,
    /// What the viewer needs in full size ([`Self::keep_full`]).
    full: RefCell<Option<Full>>,
    /// How far the tests' clock is ahead.
    #[cfg(test)]
    ahead: Duration,
}

/// Keys of the pictures in full size that are of use.
struct Full {
    /// May be on their way.
    fetched: HashSet<String>,
    /// Stay decoded once they are there.
    kept: HashSet<String>,
}

struct Failed {
    server_id: ServerId,
    network: bool,
    /// In a row, of the same kind.
    tries: u32,
    at: Instant,
    pause: Duration,
    /// Not asked for before.
    due: Instant,
    /// The last pass of the views that showed it.
    seen: Cell<u64>,
    /// A reconnect ended a pause early since it was last there.
    forgiven: bool,
    /// When it had failed the time before.
    previous: Option<Instant>,
    /// Another one for every failure: one that is due at once is told from the
    /// one before, for which the views have asked already.
    stamp: u64,
}

/// How long a URL that failed `tries` times in a row is not asked for.
fn pause(network: bool, tries: u32) -> Duration {
    let [first, longest] = if network {
        NETWORK_PAUSE
    } else {
        REFUSED_PAUSE
    };
    first
        .saturating_mul(1 << tries.saturating_sub(1).min(16))
        .min(longest)
}

impl Failed {
    /// The server is reached again: due now. Once that did not help, only when the
    /// last two tries are further apart than the pause, as the connection may come
    /// and go.
    fn forgive(&mut self, now: Instant) {
        let rare = |t| now.duration_since(t) >= self.pause;
        let may = !self.forgiven || self.previous.is_none_or(rare);
        if self.network && self.due > now && may {
            self.due = now;
            self.forgiven = true;
        }
    }
}

struct InFlight {
    server_id: ServerId,
    generation: u64,
    /// Started before the server's last reconnect: the connection it uses
    /// may be a dead one.
    old: bool,
    /// Counted in the server's own pool ([`MAX_FETCHES_PER_SERVER`]).
    own: bool,
    started: Instant,
    asked: u64,
    /// Ends it ([`Images::keep_full`]).
    abort: Option<iced::task::Handle>,
}

impl Default for Images {
    fn default() -> Self {
        Self::new(default_cache_dir())
    }
}

pub fn default_cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "rustket").map(|d| d.cache_dir().join("images"))
}

impl Images {
    pub fn new(disk_dir: Option<PathBuf>) -> Self {
        Self {
            cache: HashMap::new(),
            initials: HashSet::new(),
            bytes: 0,
            clock: Cell::new(0),
            pass: Cell::new(1),
            capacity: MEMORY_CAPACITY,
            budget: MEMORY_BUDGET,
            in_flight: HashMap::new(),
            failed: HashMap::new(),
            crowded: HashMap::new(),
            wake: None,
            wanted: RefCell::new(HashMap::new()),
            want_batch: Cell::new(0),
            want_seq: Cell::new(0),
            generations: HashMap::new(),
            disk_dir,
            full: RefCell::new(None),
            #[cfg(test)]
            ahead: Duration::ZERO,
        }
    }

    /// The clock of the timers, which a test can stop.
    fn now(&self) -> Instant {
        let now = tokio::time::Instant::now().into_std();
        #[cfg(test)]
        return now + self.ahead;
        #[cfg(not(test))]
        now
    }

    /// The views are built anew: what they show from here on is what
    /// [`Self::evict`] spares.
    pub fn begin_pass(&self) {
        self.pass.set(self.pass.get().wrapping_add(1));
    }

    /// Avatar URL for a room-list avatar (with `etag` when known).
    pub fn avatar_url(server: &ServerUrl, avatar: &Avatar) -> String {
        match avatar {
            Avatar::User { username } => server.avatar_user(username, Some(AVATAR_PX)),
            Avatar::UserId { uid } => server.avatar_user_id(uid, Some(AVATAR_PX)),
            Avatar::Room { rid, etag } => {
                let mut url = server.avatar_room(rid, Some(AVATAR_PX));
                if let Some(etag) = etag.as_deref().filter(|e| !e.is_empty()) {
                    url.push_str("&etag=");
                    url.push_str(&encode_query(etag));
                }
                url
            }
        }
    }

    /// The loaded image or `None` (also for initials); a miss is recorded for
    /// [`Self::take_wanted`].
    pub fn get(&self, server_id: &ServerId, url: &str) -> Option<&Loaded> {
        self.show(server_id, url, false)
    }

    /// [`Self::get`] in full size: `None` also while only the small one is there.
    pub fn get_full(&self, server_id: &ServerId, url: &str) -> Option<&Loaded> {
        self.show(server_id, url, true)
    }

    fn show(&self, server_id: &ServerId, url: &str, full: bool) -> Option<&Loaded> {
        let key = key_of(url, full);
        if full && let Some(f) = &mut *self.full.borrow_mut() {
            // Shown again, after another viewer.
            for of_use in [&mut f.fetched, &mut f.kept] {
                if !of_use.contains(&*key) {
                    of_use.insert(key.clone().into_owned());
                }
            }
        }
        if self.asks(&key)
            && self.want(ImageRequest {
                full,
                ..ImageRequest::new(server_id.clone(), url.to_owned())
            })
        {
            VIEW_MISSES.store(true, Ordering::Relaxed);
        }
        self.see(&key);
        self.cache.get(&*key).map(|e| &e.loaded)
    }

    /// The image as [`Self::get`] would give it, without asking for it.
    pub fn peek(&self, url: &str) -> Option<&Loaded> {
        self.see(url);
        self.cache.get(url).map(|e| &e.loaded)
    }

    /// Whether the last try to fetch `url` in full size failed, or gave an SVG.
    pub fn full_failed(&self, url: &str) -> bool {
        let key = key_of(url, true);
        self.failed.contains_key(&*key) || self.initials.contains(&*key)
    }

    /// The viewer went to another picture or closed: of the pictures in full
    /// size only `kept` stay decoded, and only `fetched` are fetched on; the
    /// other fetches end ([`Self::settle_full`]).
    pub fn keep_full<'a>(
        &self,
        fetched: impl IntoIterator<Item = &'a str>,
        kept: impl IntoIterator<Item = &'a str>,
    ) {
        let keys = |urls: &mut dyn Iterator<Item = &'a str>| -> HashSet<String> {
            urls.map(|u| key_of(u, true).into_owned()).collect()
        };
        let fetched = keys(&mut fetched.into_iter());
        let mut kept = keys(&mut kept.into_iter());
        kept.extend(fetched.iter().cloned());
        self.wanted
            .borrow_mut()
            .retain(|r, _| !r.full || fetched.contains(&r.key()));
        *self.full.borrow_mut() = Some(Full { fetched, kept });
    }

    /// Lets go of what [`Self::keep_full`] did not name.
    fn settle_full(&mut self) {
        let full = self.full.get_mut().take();
        if let Some(f) = &full {
            let gone =
                |k: &String, of_use: &HashSet<String>| k.ends_with(FULL) && !of_use.contains(k);
            let old: Vec<String> = self
                .cache
                .keys()
                .filter(|k| gone(k, &f.kept))
                .cloned()
                .collect();
            for k in old {
                self.remove(&k);
            }
            self.in_flight.retain(|k, flight| {
                let ends = gone(k, &f.fetched);
                if ends && let Some(h) = &flight.abort {
                    h.abort();
                }
                !ends
            });
        }
        *self.full.get_mut() = full;
    }

    /// The running fetch of `key` can be ended with `handle`.
    pub fn runs_as(&mut self, key: &str, handle: iced::task::Handle) {
        if let Some(f) = self.in_flight.get_mut(key) {
            f.abort = Some(handle);
        }
    }

    /// What a memoised view of `url` shows, which counts as shown.
    pub fn state(&self, url: &str) -> State {
        self.see(url);
        let failed = self.failed.get(url);
        State {
            shown: match self.cache.get(url) {
                Some(e) => e.stamp,
                None => u64::from(self.initials.contains(url)),
            },
            failed: failed.map_or(0, |f| f.stamp),
            due: failed.is_some_and(|f| f.due <= self.now()),
            crowded: self.crowded.get(url).is_some_and(|c| !c.called),
        }
    }

    /// [`Self::state`] of a face in a list that stands beside the rooms: it keeps
    /// its place whatever a room shows. A failure changes nothing until it is due.
    pub fn face_state(&self, url: &str) -> State {
        if let Some(e) = self.cache.get(url) {
            e.beside.set(self.pass.get());
        }
        let state = self.state(url);
        State {
            failed: if state.due { state.failed } else { 0 },
            ..state
        }
    }

    /// The pass shows what is known by `key`, or that it is missing.
    fn see(&self, key: &str) {
        let pass = self.pass.get();
        if let Some(e) = self.cache.get(key) {
            self.touch(e);
            e.seen.set(pass);
        }
        if let Some(f) = self.failed.get(key) {
            f.seen.set(pass);
        }
        if let Some(c) = self.crowded.get(key) {
            c.seen.set(pass);
        }
    }

    fn tick(&self) -> u64 {
        self.clock.set(self.clock.get() + 1);
        self.clock.get()
    }

    fn next_seq(&self) -> u64 {
        let seq = self.want_seq.get();
        self.want_seq.set(seq.wrapping_add(1));
        seq
    }

    fn touch(&self, e: &Entry) {
        e.used.set(self.tick());
    }

    /// Whether the image known by `key` is to be fetched: nothing of it is there
    /// and no fetch runs, or the last one failed and its pause is over.
    fn asks(&self, key: &str) -> bool {
        !self.in_flight.contains_key(key)
            && self.crowded.get(key).is_none_or(|c| c.called)
            && match self.failed.get(key) {
                Some(f) => f.due <= self.now(),
                None => !self.cache.contains_key(key) && !self.initials.contains(key),
            }
    }

    pub fn contains(&self, url: &str) -> bool {
        self.cache.contains_key(url)
    }

    pub fn shows_initials(&self, url: &str) -> bool {
        self.initials.contains(url)
    }

    /// Avatar for views: image when loaded, initials otherwise.
    pub fn avatar(
        &self,
        server_id: &ServerId,
        server: &ServerUrl,
        avatar: &Avatar,
        name: &str,
    ) -> AvatarSource {
        let key = match avatar {
            Avatar::User { username } => username.clone(),
            Avatar::UserId { uid } => uid.clone(),
            Avatar::Room { rid, .. } => rid.clone(),
        };
        let url = Self::avatar_url(server, avatar);
        AvatarSource::initials(name, key)
            .with_image(self.get(server_id, &url).map(|l| l.handle.clone()))
    }

    /// Records a request (deduplicated; skips cached, initials, in-flight and
    /// recently failed URLs). A cached entry counts as used (LRU). Whether the
    /// request is new.
    pub fn want(&self, req: ImageRequest) -> bool {
        let key = key_of(&req.url, req.full);
        if let Some(e) = self.cache.get(&*key) {
            self.touch(e);
        }
        if !self.asks(&key) || req.url.contains('\0') {
            return false;
        }
        let batch = self.want_batch.get();
        let seq = self.next_seq();
        let mut w = self.wanted.borrow_mut();
        match w.get_mut(&req) {
            // Asked again in a later frame: it is still on screen.
            Some(q) if q.at.0 != batch => q.at = (batch, seq),
            Some(_) => {}
            None => {
                let at = (batch, seq);
                w.insert(
                    req,
                    Queued {
                        at,
                        unanswered: false,
                    },
                );
                return true;
            }
        }
        false
    }

    /// Images that hold the picture of user `username`.
    #[cfg(test)]
    pub(crate) fn with_face(server_id: &ServerId, server: &ServerUrl, username: &str) -> Self {
        let mut images = Self::new(None);
        let face = Avatar::User {
            username: username.to_owned(),
        };
        let mut px = ::image::RgbaImage::new(2, 2);
        px.fill(0x80);
        let url = Self::avatar_url(server, &face);
        images.finish(server_id, 0, url, Ok(Fetched::Image(loaded(px))));
        images
    }

    /// Number of queued requests.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.wanted.borrow().len()
    }

    /// Number of running fetches.
    pub fn fetching(&self) -> usize {
        self.in_flight.len()
    }

    pub fn has_wanted(&self) -> bool {
        !self.wanted.borrow().is_empty()
    }

    /// Requests to start now, marked in flight: per server at most
    /// [`MAX_FETCHES_PER_SERVER`] running for which `own` holds (the server's
    /// asset routes, `ServerUrl::is_credentialed_asset`) and
    /// [`MAX_FOREIGN_FETCHES_PER_SERVER`] for the rest; the most recently
    /// requested first (in request order within a batch), what failed before last.
    /// The rest stay queued,
    /// and what is new does while the views show [`MAX_FAILED`] that are missing.
    pub fn take_wanted(&mut self, own: impl Fn(&ImageRequest) -> bool) -> Vec<ImageRequest> {
        self.take_ready(|r, _| Some(own(r)))
    }

    /// [`Self::take_wanted`] where `own` may say that a request cannot go out
    /// yet (`None`): it stays queued and holds no slot. Its second argument is
    /// whether the request was given back unanswered ([`FetchError::unanswered`]).
    pub fn take_ready(
        &mut self,
        own: impl Fn(&ImageRequest, bool) -> Option<bool>,
    ) -> Vec<ImageRequest> {
        self.want_batch.set(self.want_batch.get().wrapping_add(1));
        self.settle_full();
        self.make_way();
        let mut running: HashMap<(ServerId, bool), usize> = HashMap::new();
        for f in self.in_flight.values() {
            *running.entry((f.server_id.clone(), f.own)).or_default() += 1;
        }
        let full = |key: &(ServerId, bool), running: &HashMap<(ServerId, bool), usize>| {
            let cap = if key.1 {
                MAX_FETCHES_PER_SERVER
            } else {
                MAX_FOREIGN_FETCHES_PER_SERVER
            };
            running.get(key).copied().unwrap_or(0) >= cap
        };
        let mut w = self.wanted.borrow_mut();
        let both_full = |sid: &ServerId| {
            full(&(sid.clone(), true), &running) && full(&(sid.clone(), false), &running)
        };
        if w.keys().all(|r| both_full(&r.server_id)) {
            return Vec::new();
        }
        let mut queued: Vec<(ImageRequest, Queued)> = w.drain().collect();
        // What failed before goes last: it may hang once more.
        queued.sort_by_cached_key(|(r, q)| {
            let failed = self.failed.contains_key(&*key_of(&r.url, r.full));
            (failed, std::cmp::Reverse(q.at.0), q.at.1)
        });
        let mut out = Vec::new();
        let marked =
            |s: &Self, key: &str| s.failed.contains_key(key) || s.crowded.contains_key(key);
        // Each that runs may fail.
        let mut marks = self.failed.len()
            + self.crowded.len()
            + self.in_flight.keys().filter(|k| !marked(self, k)).count();
        for (req, q) in queued {
            let name = req.key();
            if self.in_flight.contains_key(&name) {
                continue;
            }
            let new = !marked(self, &name);
            if new && marks >= MAX_FAILED {
                w.insert(req, q);
                continue;
            }
            let Some(own) = own(&req, q.unanswered) else {
                w.insert(req, q);
                continue;
            };
            let key = (req.server_id.clone(), own);
            if full(&key, &running) {
                w.insert(req, q);
                continue;
            }
            *running.entry(key.clone()).or_default() += 1;
            marks += usize::from(new);
            self.in_flight.insert(
                name,
                InFlight {
                    server_id: key.0,
                    generation: self.generations.get(&req.server_id).copied().unwrap_or(0),
                    old: false,
                    own: key.1,
                    started: self.now(),
                    asked: q.at.1,
                    abort: None,
                },
            );
            out.push(req);
        }
        out
    }

    pub fn disk_dir(&self) -> Option<&Path> {
        self.disk_dir.as_deref()
    }

    /// Per-server disk directory.
    pub fn server_dir(&self, server_id: &ServerId) -> Option<PathBuf> {
        self.disk_dir
            .as_ref()
            .map(|d| d.join(sanitize_component(server_id.as_str())))
    }

    /// Current cache generation of a server (bumped by [`Self::purge_server`]).
    pub fn generation(&self, server_id: &ServerId) -> u64 {
        self.generations.get(server_id).copied().unwrap_or(0)
    }

    /// Entry capacity for the avatar working set of all servers.
    pub fn set_working_set(&mut self, entries: usize) {
        self.capacity = entries.saturating_add(256).max(MEMORY_CAPACITY);
        self.evict();
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn memory_bytes(&self) -> usize {
        self.bytes
    }

    /// Applies a fetch result of generation `generation` for `server_id`; `url`
    /// is the request's [`ImageRequest::key`].
    /// Returns `false` (and drops the result) when the cache was purged since.
    pub fn finish(
        &mut self,
        server_id: &ServerId,
        generation: u64,
        url: String,
        result: Result<Fetched, FetchError>,
    ) -> bool {
        // A result of an older generation must not free a newer fetch's slot.
        let current = |f: &InFlight| &f.server_id == server_id && f.generation == generation;
        let fetch = match self.in_flight.get(&url) {
            Some(f) if current(f) => self.in_flight.remove(&url),
            _ => None,
        };
        if generation != self.generation(server_id) {
            return false;
        }
        // Given up while its answer was already here.
        if url.ends_with(FULL)
            && let Some(f) = &*self.full.borrow()
            && !f.kept.contains(&url)
        {
            return true;
        }
        self.crowded.remove(&url);
        let (old, asked, took) = match fetch {
            Some(f) => (f.old, f.asked, self.now().duration_since(f.started)),
            None => (false, self.next_seq(), Duration::ZERO),
        };
        match result {
            Ok(Fetched::Image(img)) => {
                self.initials.remove(&url);
                self.failed.remove(&url);
                self.insert(url, img, asked);
            }
            Ok(Fetched::Old(img)) => {
                if !self.cache.contains_key(&url) {
                    self.insert(url.clone(), img, asked);
                }
                self.fail(server_id, url, true, old, took);
            }
            Ok(Fetched::Initials) => {
                self.failed.remove(&url);
                // An older picture.
                self.remove(&url);
                if self.initials.len() >= MAX_INITIALS {
                    // Restored from the disk markers when shown again.
                    self.initials.clear();
                }
                self.initials.insert(url);
            }
            Err(e) if e.unanswered => {
                let (url, full) = match url.strip_suffix(FULL) {
                    Some(url) => (url.to_owned(), true),
                    None => (url, false),
                };
                let at = (self.want_batch.get(), self.next_seq());
                let req = ImageRequest {
                    full,
                    ..ImageRequest::new(server_id.clone(), url)
                };
                let unanswered = true;
                self.wanted
                    .borrow_mut()
                    .insert(req, Queued { at, unanswered });
            }
            Err(e) => {
                tracing::debug!(error = %e.text, "image fetch failed");
                self.fail(server_id, url, e.network, old, took);
            }
        }
        true
    }

    /// Remembers a failure after a try that `took` so long: the pause is not
    /// shorter, so that what hangs leaves the slots to others. One over a
    /// connection of before the last reconnect (`old`) counts as failed before it.
    fn fail(
        &mut self,
        server_id: &ServerId,
        url: String,
        network: bool,
        old: bool,
        took: Duration,
    ) {
        let now = self.now();
        let before = self.failed.remove(&url);
        self.forget_marks();
        let tries = match &before {
            Some(f) if f.network == network => f.tries.saturating_add(1),
            _ => 1,
        };
        let pause = pause(network, tries).max(took);
        let mut failed = Failed {
            server_id: server_id.clone(),
            network,
            tries,
            at: now,
            pause,
            due: now + pause,
            seen: Cell::new(self.pass.get()),
            forgiven: before.as_ref().is_some_and(|f| f.forgiven),
            previous: before.map(|f| f.at),
            stamp: self.tick(),
        };
        if old {
            failed.forgive(now);
        }
        self.failed.insert(url, failed);
    }

    /// Where there may be [`MAX_FAILED`] missing pictures, should all that are asked
    /// for fail, only those stay remembered that the last pass showed: a view that
    /// shows one asks again when it is forgotten.
    fn forget_marks(&mut self) {
        let asked = self.in_flight.len() + self.wanted.borrow().len();
        if self.failed.len() + self.crowded.len() + asked >= MAX_FAILED {
            let pass = self.pass.get();
            self.failed.retain(|_, f| f.seen.get() == pass);
        }
    }

    /// The server is reached again: the pictures it asked for that failed
    /// with a network error are due, so the views that show them ask again
    /// (their memoised parts too: [`Self::state`] changes). A picture that failed
    /// after that once more is not due at every reconnect ([`Failed::forgive`]).
    /// What the server refused, or cannot be decoded, waits its [`pause`].
    pub fn retry_failed(&mut self, server_id: &ServerId) {
        for f in self.in_flight.values_mut() {
            f.old |= &f.server_id == server_id;
        }
        let now = self.now();
        for f in self.failed.values_mut() {
            if &f.server_id == server_id {
                f.forgive(now);
            }
        }
    }

    /// How long until the views have to be built again for a failed picture
    /// that is due then, when no timer for it runs yet. A picture that nobody
    /// asks for again is waited for once.
    pub fn next_wake(&mut self) -> Option<Duration> {
        let now = self.now();
        let due = self
            .failed
            .values()
            .map(|f| f.due)
            .filter(|d| *d > now)
            .min()?
            .max(now + WAKE_MIN);
        if self.wake.is_some_and(|w| w > now && w <= due) {
            return None;
        }
        self.wake = Some(due);
        Some(due.duration_since(now))
    }

    /// Keeps `img`, or what there is room for ([`Self::evict`]).
    fn insert(&mut self, url: String, img: Loaded, asked: u64) {
        self.remove(&url);
        let now = self.tick();
        let bytes = img.bytes();
        self.bytes += bytes;
        let entry = Entry {
            loaded: img,
            bytes,
            small: false,
            used: Cell::new(now),
            seen: Cell::new(self.pass.get()),
            beside: Cell::new(0),
            asked,
            stamp: now + 1,
        };
        self.cache.insert(url, entry);
        self.evict();
        self.shrink();
        self.crowd_out();
    }

    fn remove(&mut self, key: &str) -> Option<Entry> {
        let e = self.cache.remove(key)?;
        self.bytes -= e.bytes;
        Some(e)
    }

    /// Past the budget pictures are kept at a quarter of their area, which is as
    /// sharp on a screen of a plain scale: those asked for longest ago first. The
    /// viewer's stays, and so do faces.
    fn shrink(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let pass = self.pass.get();
        let mut by_ask: Vec<_> = self
            .cache
            .iter()
            .filter(|(k, e)| !e.small && !e.is_face() && !k.ends_with(FULL))
            .map(|(k, e)| (e.seen.get() == pass, e.asked, k.clone()))
            .collect();
        by_ask.sort_unstable();
        for (.., k) in by_ask {
            if self.bytes <= self.budget {
                break;
            }
            let stamp = self.tick() + 1;
            if let Some(e) = self.cache.get_mut(&k) {
                e.loaded.handle = e.loaded.quarter();
                let bytes = (e.bytes / 4).max(64);
                self.bytes -= e.bytes - bytes;
                (e.bytes, e.small, e.stamp) = (bytes, true, stamp);
            }
        }
    }

    /// Evicts least recently used entries down to 90% of a limit passed, but none
    /// that was shown, or came, since the last pass of the views began. Faces go
    /// after the larger ones, and not for their bytes while they are few.
    fn evict(&mut self) {
        if self.cache.len() <= self.capacity && self.bytes <= self.budget {
            return;
        }
        // Too heavy, but not too many: none goes for its number.
        let max_entries = match self.capacity {
            n if self.cache.len() > n => n - n / 10,
            n => n,
        };
        let max_bytes = self.budget - self.budget / 10;
        let pass = self.pass.get();
        let faces = self.cache.values().filter(|e| e.is_face());
        let mut faces: usize = faces.map(|e| e.bytes).sum();
        let mut by_age: Vec<(bool, u64, String)> = self
            .cache
            .iter()
            .filter(|(_, e)| e.seen.get() != pass)
            .map(|(k, e)| (e.is_face(), e.used.get(), k.clone()))
            .collect();
        by_age.sort_unstable();
        for (face, _, k) in by_age {
            let heavy = self.bytes > max_bytes && !(face && faces <= self.budget / 8);
            if self.cache.len() <= max_entries && !heavy {
                break;
            }
            if let Some(e) = self.remove(&k) {
                faces -= if face { e.bytes } else { 0 };
            }
        }
    }

    /// The most that shown pictures take: entries and bytes.
    fn most(&self) -> (usize, usize) {
        (self.capacity * 4, self.budget / 2 * 3)
    }

    /// Brings what [`Self::evict`] and [`Self::shrink`] left under [`Self::most`],
    /// the pictures in full size aside: the viewer has at most three, for which
    /// there is always room. Those asked for longest ago go, and wait, the faces of a list
    /// beside the rooms last.
    fn crowd_out(&mut self) {
        let (most, most_bytes) = self.most();
        let of_viewer = self.cache.iter().filter(|(k, _)| k.ends_with(FULL));
        let (n, bytes) = of_viewer.fold((0, 0), |(n, b), (_, e)| (n + 1, b + e.bytes));
        let over = |s: &Self| (s.cache.len() - n > most, s.bytes - bytes > most_bytes);
        if over(self) == (false, false) {
            return;
        }
        let pass = self.pass.get();
        let keys = self.cache.iter().filter(|(k, _)| !k.ends_with(FULL));
        let mut by_ask: Vec<_> = keys
            .map(|(k, e)| {
                let [shown, beside] = [&e.seen, &e.beside].map(|p| p.get() == pass);
                (shown, beside, e.asked, k.clone(), e.is_face())
            })
            .collect();
        by_ask.sort_unstable();
        // For their bytes the faces go last.
        for faces in [false, true] {
            for (shown, _, asked, k, face) in &by_ask {
                let (many, heavy) = over(self);
                if !many && !heavy {
                    return;
                }
                if (many || faces || !face)
                    && let Some(e) = self.remove(k)
                    && *shown
                {
                    let waits = Crowded {
                        bytes: e.bytes,
                        asked: *asked,
                        seen: Cell::new(pass),
                        called: false,
                    };
                    self.crowded.insert(k.clone(), waits);
                }
            }
        }
    }

    /// Calls the pictures that wait for room and fit beside what is kept, so that
    /// none has to go for them: those asked for last first. One that the last pass
    /// did not show waits no more.
    fn make_way(&mut self) {
        self.evict();
        let pass = self.pass.get();
        self.crowded.retain(|_, c| c.seen.get() == pass);
        self.forget_marks();
        if self.crowded.values().all(|c| c.called) {
            return;
        }
        let (most, most_bytes) = self.most();
        let kept = self.cache.iter().filter(|(k, _)| !k.ends_with(FULL));
        let called = self.crowded.values().filter(|c| c.called);
        let taken = kept.map(|(_, e)| e.bytes).chain(called.map(|c| c.bytes));
        let (mut n, mut bytes) = taken.fold((0, 0), |(n, sum), b| (n + 1, sum + b));
        let mut waiting: Vec<_> = self.crowded.values_mut().filter(|c| !c.called).collect();
        waiting.sort_unstable_by_key(|c| std::cmp::Reverse(c.asked));
        for c in waiting {
            if n < most && bytes + c.bytes <= most_bytes {
                (n, bytes) = (n + 1, bytes + c.bytes);
                c.called = true;
            }
        }
    }

    /// Whether something waits for the views to show less: worth a look at what
    /// the next pass shows.
    pub fn is_crowded(&self) -> bool {
        !self.crowded.is_empty() || self.failed.len() >= MAX_FAILED && self.has_wanted()
    }

    /// Drops cached avatars of a user / room (memory and disk) after an
    /// `AvatarUpdated` event and requests them again right away.
    pub fn invalidate_avatar(
        &mut self,
        server_id: &ServerId,
        server: &ServerUrl,
        username: Option<&str>,
        uid: Option<&str>,
        rid: Option<&str>,
    ) -> Vec<String> {
        let mut prefixes = Vec::new();
        if let Some(u) = username {
            prefixes.push(server.avatar_user(u, None));
        }
        if let Some(id) = uid {
            prefixes.push(server.avatar_user_id(id, None));
        }
        if let Some(r) = rid {
            prefixes.push(server.avatar_room(r, None));
        }
        let matches = |url: &str| {
            prefixes.iter().any(|p| {
                url == p || url.starts_with(&format!("{p}?")) || url.starts_with(&format!("{p}&"))
            })
        };
        let mut dropped: Vec<String> = self.cache.keys().filter(|u| matches(u)).cloned().collect();
        dropped.extend(self.initials.iter().filter(|u| matches(u)).cloned());
        let dir = self.server_dir(server_id);
        for url in &dropped {
            self.remove(url);
            self.initials.remove(url);
            self.failed.remove(url);
            if let Some(dir) = &dir {
                for p in disk_paths(dir, url) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        for url in &dropped {
            self.want(ImageRequest::new(server_id.clone(), url.clone()));
        }
        dropped
    }

    /// Drops the queued and in-flight requests of a server (suspended by the
    /// policy) and bumps its generation so results still on the way are
    /// dropped. The memory and disk caches stay.
    pub fn forget_requests(&mut self, server_id: &ServerId) {
        *self.generations.entry(server_id.clone()).or_default() += 1;
        self.in_flight.retain(|_, f| &f.server_id != server_id);
        self.wanted
            .borrow_mut()
            .retain(|r, _| &r.server_id != server_id);
    }

    /// Forgets everything of a server (logout, removal) and bumps its cache
    /// generation. Returns the disk directory to delete (off the UI thread).
    pub fn purge_server(&mut self, server_id: &ServerId, server: &ServerUrl) -> Option<PathBuf> {
        *self.generations.entry(server_id.clone()).or_default() += 1;
        let prefix = format!("{}/", server.as_str());
        let mut freed = 0;
        self.cache.retain(|k, e| {
            let keep = !k.starts_with(&prefix);
            if !keep {
                freed += e.bytes;
            }
            keep
        });
        self.bytes -= freed;
        self.initials.retain(|k| !k.starts_with(&prefix));
        self.failed.retain(|k, _| !k.starts_with(&prefix));
        self.crowded.retain(|k, _| !k.starts_with(&prefix));
        self.in_flight
            .retain(|k, f| !k.starts_with(&prefix) && &f.server_id != server_id);
        self.wanted
            .borrow_mut()
            .retain(|r, _| &r.server_id != server_id);
        PURGES.fetch_add(1, Ordering::AcqRel);
        DISK_USAGE.store(USAGE_UNKNOWN, Ordering::Relaxed);
        self.server_dir(server_id)
    }

    /// Entries in the initials and failure sets (for the bound tests).
    #[cfg(test)]
    pub(crate) fn side_sets(&self) -> (usize, usize) {
        (self.initials.len(), self.failed.len())
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}

pub(crate) fn encode_query(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn sanitize_component(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn hash(url: &str) -> String {
    hex::encode(Sha256::digest(url.as_bytes()))
}

/// The extension of the markers of older versions: some of them stand for letters
/// the server gave to who had not said who asks. [`trim_disk`] deletes them.
const OLD_MARKER: &str = "initials";

/// The extension of the initials markers.
const MARKER: &str = "letters";

/// `(initials marker, decoded PNG)` cache file names of `url` in a server directory.
/// The PNG is the image at [`IMAGE_MAX_PX`] ([`AVATAR_MAX_PX`] for an avatar), whoever
/// asked for it, as in older versions.
pub fn disk_paths(dir: &Path, url: &str) -> [PathBuf; 2] {
    let h = hash(url);
    [
        dir.join(format!("{h}.{MARKER}")),
        dir.join(format!("{h}.png")),
    ]
}

fn has_version(url: &str) -> bool {
    url.contains("etag=")
}

/// Whether `url` is one of `server`'s own avatar URLs.
pub fn is_server_avatar(server: &ServerUrl, url: &str) -> bool {
    url.starts_with(&server.join("avatar/"))
}

/// Creates `dir` (and parents) private to the user. On Windows the ACL of the
/// per-user profile directory is the protection; nothing is changed.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "tmp{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options.open(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(tmp, path)
}

/// Writes a cache entry (called by the app when the generation is current): an
/// address has a picture or letters, so the other one goes. Trims the cache when enough was written since the last trim.
pub fn write_cache_entry(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no dir"))?;
    if let Some(root) = dir.parent() {
        private_dir(root)?;
    }
    private_dir(dir)?;
    write_private(path, bytes)?;
    let marker = path.extension().is_some_and(|e| e == MARKER);
    let _ = std::fs::remove_file(path.with_extension(if marker { "png" } else { MARKER }));
    let n = bytes.len() as u64;
    let mut usage = DISK_USAGE.load(Ordering::Relaxed);
    while usage != USAGE_UNKNOWN {
        match DISK_USAGE.compare_exchange_weak(
            usage,
            usage.saturating_add(n).min(USAGE_UNKNOWN - 1),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(now) => usage = now,
        }
    }
    let written = DISK_WRITTEN.fetch_add(n, Ordering::Relaxed) + n;
    let cap = disk_cap();
    let usage = DISK_USAGE.load(Ordering::Relaxed);
    if (written >= cap / 20 || (usage != USAGE_UNKNOWN && usage > cap))
        && let Some(root) = dir.parent()
    {
        trim_disk(root, cap);
    }
    Ok(())
}

/// Default disk cache cap.
pub const DEFAULT_DISK_CAP: u64 = rustket_core::config::DEFAULT_IMAGE_CACHE_MB as u64 * MB;
/// Unfinished temporary files older than this are removed by [`trim_disk`].
const STALE_TMP: Duration = Duration::from_secs(3600);
const USAGE_UNKNOWN: u64 = u64::MAX;
/// Bumped by every purge: a trim scan that started before one does not
/// report its (stale) total.
static PURGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DISK_CAP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(DEFAULT_DISK_CAP);
/// Bytes written since the last trim.
static DISK_WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Size of the disk cache as of the last trim plus later writes.
static DISK_USAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(USAGE_UNKNOWN);
static TRIMMING: AtomicBool = AtomicBool::new(false);

/// Sets the disk cache cap (`UiPrefs::image_cache_mb`). Returns whether it
/// went down (the caller then runs [`trim_task`]).
pub fn set_disk_cap_mb(mb: u32) -> bool {
    let cap = u64::from(mb.max(1)) * MB;
    DISK_CAP.swap(cap, Ordering::Relaxed) > cap
}

pub fn disk_cap() -> u64 {
    DISK_CAP.load(Ordering::Relaxed)
}

/// Size of the disk cache in bytes, when known (after a trim scan).
pub fn disk_usage() -> Option<u64> {
    Some(DISK_USAGE.load(Ordering::Relaxed)).filter(|u| *u != USAGE_UNKNOWN)
}

/// Deletes the oldest files of the disk cache under `root` (one directory
/// per server) until it is at most 90% of `cap` when it is over `cap`, and
/// leftover temporary files and old markers. Returns the remaining size. Blocking: run it
/// off the UI thread. Concurrent calls return right away.
pub fn trim_disk(root: &Path, cap: u64) -> u64 {
    if TRIMMING.swap(true, Ordering::AcqRel) {
        return DISK_USAGE.load(Ordering::Relaxed);
    }
    DISK_WRITTEN.store(0, Ordering::Relaxed);
    let purges = PURGES.load(Ordering::Acquire);
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let now = SystemTime::now();
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(kind) = dir.file_type() else { continue };
        if !kind.is_dir() {
            continue;
        }
        for f in std::fs::read_dir(dir.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(meta) = f.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let path = f.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default();
            if ext == OLD_MARKER {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if ext.starts_with("tmp") {
                if now.duration_since(mtime).unwrap_or_default() > STALE_TMP {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            files.push((mtime, meta.len(), path));
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total > cap {
        let target = cap - cap / 10;
        files.sort_unstable_by_key(|f| f.0);
        let mut removed = 0usize;
        for (_, len, path) in files {
            if total <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                removed += 1;
            }
        }
        tracing::debug!(removed, total, cap, "image disk cache trimmed");
    }
    if PURGES.load(Ordering::Acquire) == purges {
        DISK_USAGE.store(total, Ordering::Relaxed);
    }
    TRIMMING.store(false, Ordering::Release);
    total
}

/// [`trim_disk`] of `root` with the current cap, in a task.
pub fn trim_task<M: Send + 'static>(root: Option<&Path>, done: M) -> iced::Task<M> {
    let Some(root) = root.map(Path::to_path_buf) else {
        return iced::Task::none();
    };
    iced::Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || trim_disk(&root, disk_cap())).await;
        },
        move |()| done,
    )
}

/// Marks a versioned disk entry as recently used (its freshness does not
/// depend on the modification time), so trimming evicts the least recently
/// used first.
fn touch_file(path: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

fn decode_permits() -> &'static tokio::sync::Semaphore {
    static S: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(MAX_CONCURRENT_DECODES))
}

/// What the disk has of a URL.
enum OnDisk {
    Letters,
    Image(Vec<u8>),
    /// An image past its age.
    Old,
    Nothing,
}

/// Loads `req` from the disk cache (`server_dir`) or the network and decodes
/// it. Never call from `update`/`view`; run it in a task. The disk write is
/// returned to the caller (see [`FetchResult`]).
pub async fn fetch(
    rest: RestClient,
    server_dir: Option<PathBuf>,
    req: ImageRequest,
) -> FetchResult {
    let ImageRequest { url, full, .. } = req;
    let only = |fetched| FetchResult {
        fetched,
        write: None,
    };
    let (max_px, shown) = if is_server_avatar(rest.server(), &url) {
        (AVATAR_MAX_PX, (AVATAR_MAX_PX, AVATAR_MAX_PX))
    } else if full {
        (IMAGE_MAX_PX, (IMAGE_MAX_PX, IMAGE_MAX_PX))
    } else {
        (IMAGE_MAX_PX, SHOWN_MAX)
    };
    let decoded = |bytes: Vec<u8>| limited(move || decode_into(&bytes, shown));
    // End-to-end encrypted files: decrypted in memory, never cached on disk.
    let e2e = tokio::time::timeout(
        FETCH_DEADLINE,
        crate::e2e::files::fetch_image(&rest, &url, MAX_DOWNLOAD_BYTES),
    )
    .await
    .unwrap_or_else(|_| Some(Err(FetchError::timed_out())));
    if let Some(r) = e2e {
        return only(match r {
            Ok(bytes) => decoded(bytes)
                .await
                .map(Fetched::Image)
                .map_err(FetchError::from),
            Err(e) => Err(e),
        });
    }
    let mut old = None;
    if let Some(dir) = &server_dir {
        let [marker, png] = disk_paths(dir, &url);
        let versioned = has_version(&url);
        let old_png = png.clone();
        let cached = tokio::task::spawn_blocking(move || {
            if read_fresh(&marker, versioned).is_some() {
                if versioned {
                    touch_file(&marker);
                }
                return OnDisk::Letters;
            }
            match read_fresh(&png, versioned) {
                Some(bytes) => {
                    if versioned {
                        touch_file(&png);
                    }
                    OnDisk::Image(bytes)
                }
                None if png.is_file() => OnDisk::Old,
                None => OnDisk::Nothing,
            }
        })
        .await
        .unwrap_or(OnDisk::Nothing);
        match cached {
            OnDisk::Letters => return only(Ok(Fetched::Initials)),
            OnDisk::Image(bytes) => {
                if let Ok(img) = decoded(bytes).await {
                    return only(Ok(Fetched::Image(img)));
                }
            }
            OnDisk::Old => old = Some(old_png),
            OnDisk::Nothing => {}
        }
    }
    let signed_in = rest.is_authenticated();
    let fetched = download(&rest, &url, FETCH_DEADLINE).await;
    let (fetched, store) = match fetched {
        Err(e) => {
            if e.network
                && !e.unanswered
                && let Some(path) = old
                && let Ok(Some(bytes)) =
                    tokio::task::spawn_blocking(move || read_fresh(&path, true)).await
                && let Ok(img) = decoded(bytes).await
            {
                tracing::debug!(error = %e.text, "showing an old copy of an image");
                return only(Ok(Fetched::Old(img)));
            }
            (Err(e), None)
        }
        // Letters for anybody, not what this account would get.
        Ok(Body::Svg) if !signed_in && rest.server().is_credentialed_asset(&url) => {
            (Err(FetchError::network("asked without credentials")), None)
        }
        Ok(Body::Svg) => (Ok(Fetched::Initials), Some(Vec::new())),
        Ok(Body::Raster(bytes)) => {
            match limited(move || decode_and_encode(&bytes, max_px, shown)).await {
                Ok((img, png)) => (Ok(Fetched::Image(img)), Some(png)),
                Err(e) => (Err(e.into()), None),
            }
        }
    };
    let write = match (server_dir, store) {
        (Some(dir), Some(bytes)) => {
            let [marker, png] = disk_paths(&dir, &url);
            Some(if bytes.is_empty() {
                (marker, bytes)
            } else {
                (png, bytes)
            })
        }
        _ => None,
    };
    FetchResult { fetched, write }
}

enum Body {
    Svg,
    Raster(Vec<u8>),
}

/// Downloads `url` within `deadline` (connect, headers and body together).
async fn download(rest: &RestClient, url: &str, deadline: Duration) -> Result<Body, FetchError> {
    tokio::time::timeout(deadline, download_body(rest, url))
        .await
        .unwrap_or_else(|_| Err(FetchError::timed_out()))
}

async fn download_body(rest: &RestClient, url: &str) -> Result<Body, FetchError> {
    let Some(dl) = rest.download_now(url).await? else {
        return Err(FetchError::unanswered());
    };
    let svg_type = dl
        .content_type
        .as_deref()
        .is_some_and(|t| t.to_ascii_lowercase().contains("svg"));
    if svg_type {
        // Not parsed at all; the body is not even read.
        return Ok(Body::Svg);
    }
    if dl.content_length.is_some_and(|n| n > MAX_DOWNLOAD_BYTES) {
        return Err("image too large".into());
    }
    let mut body = Vec::new();
    let mut stream = Box::pin(dl.stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len() as u64 + chunk.len() as u64 > MAX_DOWNLOAD_BYTES {
            return Err("image too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    if looks_like_svg(&body) {
        return Ok(Body::Svg);
    }
    Ok(Body::Raster(body))
}

fn read_fresh(path: &Path, versioned: bool) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_DOWNLOAD_BYTES {
        return None;
    }
    if !versioned {
        let age = meta
            .modified()
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .unwrap_or(Duration::MAX);
        if age > UNVERSIONED_MAX_AGE {
            return None;
        }
    }
    std::fs::read(path).ok()
}

/// Runs `decode` on a blocking thread, [`MAX_CONCURRENT_DECODES`] at a time.
async fn limited<T: Send + 'static>(
    decode: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let _permit = decode_permits()
        .acquire()
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(decode)
        .await
        .map_err(|e| e.to_string())?
}

/// Text that looks like SVG/XML (never parsed; answered with initials).
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let s = String::from_utf8_lossy(head);
    let s = s.trim_start_matches('\u{feff}').trim_start();
    s.starts_with('<') && (s.contains("<svg") || s.starts_with("<?xml"))
}

/// Decodes raster `bytes` with limits and downscales to `max_px`.
pub fn decode(bytes: &[u8], max_px: u32) -> Result<Loaded, String> {
    decode_into(bytes, (max_px, max_px))
}

/// [`decode`] into a box of its own.
fn decode_into(bytes: &[u8], max: (u32, u32)) -> Result<Loaded, String> {
    fitted(bytes, max).map(|img| loaded(img.into_rgba8()))
}

fn loaded(rgba: ::image::RgbaImage) -> Loaded {
    let (width, height) = rgba.dimensions();
    Loaded {
        handle: image::Handle::from_rgba(width, height, rgba.into_raw()),
        width,
        height,
    }
}

/// Whether `turn` makes the width the height.
fn swaps_sides(turn: Orientation) -> bool {
    match turn {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => true,
        Orientation::NoTransforms
        | Orientation::Rotate180
        | Orientation::FlipHorizontal
        | Orientation::FlipVertical => false,
    }
}

/// The picture `bytes` as it is shown, downscaled to `max`.
fn fitted(bytes: &[u8], (w, h): (u32, u32)) -> Result<DynamicImage, String> {
    if bytes.is_empty() {
        return Err("empty image".into());
    }
    if looks_like_svg(bytes) {
        return Err("SVG is not decoded".into());
    }
    let (img, turn) = read(bytes, MAX_DIMENSION, MAX_DECODE_ALLOC).map_err(|e| e.to_string())?;
    let max = if swaps_sides(turn) { (h, w) } else { (w, h) };
    let mut img = shrunk(img, max);
    img.apply_orientation(turn);
    Ok(img)
}

fn shrunk(img: DynamicImage, (w, h): (u32, u32)) -> DynamicImage {
    if img.width() > w || img.height() > h {
        img.thumbnail(w, h)
    } else {
        img
    }
}

/// The pixels of `bytes` as the file has them, at most `max_side` each way and
/// `max_alloc` bytes, and how the file says they are to be turned.
pub fn read(
    bytes: &[u8],
    max_side: u32,
    max_alloc: u64,
) -> ::image::ImageResult<(DynamicImage, Orientation)> {
    let mut reader =
        ::image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    // `ImageReader::decode` counts the picture's own buffer, `into_decoder` does not.
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let turn = orientation(bytes, &mut decoder);
    Ok((DynamicImage::from_decoder(decoder)?, turn))
}

/// The sides of the picture `bytes` as it is shown: turned as the file says.
pub fn shown_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut decoder = ::image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = decoder.dimensions();
    Some(if swaps_sides(orientation(bytes, &mut decoder)) {
        (h, w)
    } else {
        (w, h)
    })
}

/// A tag that cannot be read turns nothing.
fn orientation(bytes: &[u8], decoder: &mut impl ImageDecoder) -> Orientation {
    // The decoder of WebP makes room for as much as the chunk says it holds, even when
    // the file ends long before.
    let turn = if ::image::guess_format(bytes).is_ok_and(|f| f == ::image::ImageFormat::WebP) {
        webp_chunk(bytes, b"EXIF").and_then(Orientation::from_exif_chunk)
    } else {
        decoder.orientation().ok()
    };
    turn.unwrap_or(Orientation::NoTransforms)
}

/// The first chunk `name` of a WebP file that lies in the file whole.
fn webp_chunk<'a>(file: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    // "RIFF", the size of the rest, "WEBP".
    let mut rest = file.get(12..)?;
    loop {
        let (head, body) = rest.split_first_chunk::<8>()?;
        let size =
            usize::try_from(u32::from_le_bytes([head[4], head[5], head[6], head[7]])).ok()?;
        if head[..4] == name[..] {
            return body.get(..size);
        }
        rest = body.get(size.checked_next_multiple_of(2)?..)?;
    }
}

/// A download: the picture for the views, in the box `shown`, and the PNG of it at
/// `max_px` for the disk cache.
fn decode_and_encode(
    bytes: &[u8],
    max_px: u32,
    shown: (u32, u32),
) -> Result<(Loaded, Vec<u8>), String> {
    let rgba = fitted(bytes, (max_px, max_px))?.into_rgba8();
    let mut png = Vec::new();
    rgba.write_to(
        &mut std::io::Cursor::new(&mut png),
        ::image::ImageFormat::Png,
    )
    .map_err(|e| e.to_string())?;
    Ok((loaded(shrunk(rgba.into(), shown).into_rgba8()), png))
}

/// One small file of each raster format that opens today: the formats are cargo features of
/// `image`, and one that is lost fails only where a file is opened.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod samples {
    use ::image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    use ::image::{DynamicImage, ImageEncoder, ImageFormat, Rgb, RgbImage};

    /// The width and height of every sample.
    pub(crate) const SIZE: (u32, u32) = (4, 8);
    /// The width and height of every [`turned`] sample as it is shown.
    pub(crate) const UPRIGHT: (u32, u32) = (48, 32);

    /// The same picture eight times in each format that has the tag: stored turned, with
    /// the Exif orientation (1 to 8) that says so. Shown, its upper left is red and its
    /// upper right blue.
    pub(crate) fn turned() -> Vec<(String, Vec<u8>)> {
        let shown = |x, y| match (x, y) {
            (0..16, 0..16) => Rgb([220, 0, 0]),
            (32.., 0..16) => Rgb([0, 0, 220]),
            _ => Rgb([120, 120, 120]),
        };
        let (w, h) = UPRIGHT;
        let mut files = vec![];
        for tag in 1..=8u8 {
            let (across, down) = if tag < 5 { (w, h) } else { (h, w) };
            let stored = RgbImage::from_fn(across, down, |x, y| match tag {
                1 => shown(x, y),
                2 => shown(w - 1 - x, y),
                3 => shown(w - 1 - x, h - 1 - y),
                4 => shown(x, h - 1 - y),
                5 => shown(y, x),
                6 => shown(w - 1 - y, x),
                7 => shown(w - 1 - y, h - 1 - x),
                _ => shown(y, h - 1 - x),
            });
            // A TIFF directory with one entry: 0x0112, a short.
            let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
            exif.extend([tag, 0, 0, 0, 0, 0, 0, 0]);
            for format in ["jpeg", "png", "webp"] {
                let mut file = vec![];
                let color = ::image::ExtendedColorType::Rgb8;
                match format {
                    "jpeg" => tagged(JpegEncoder::new(&mut file), &exif)
                        .write_image(&stored, across, down, color),
                    "png" => tagged(PngEncoder::new(&mut file), &exif)
                        .write_image(&stored, across, down, color),
                    _ => tagged(WebPEncoder::new_lossless(&mut file), &exif)
                        .write_image(&stored, across, down, color),
                }
                .unwrap();
                files.push((format!("{format}, tag {tag}"), file));
            }
        }
        files
    }

    fn tagged<E: ImageEncoder>(mut encoder: E, exif: &[u8]) -> E {
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        encoder
    }

    /// TGA is missing: its files have no signature, so a guess never finds them.
    pub(crate) fn one_of_each() -> Vec<(&'static str, Vec<u8>)> {
        let red = DynamicImage::from(RgbImage::from_pixel(SIZE.0, SIZE.1, Rgb([200, 0, 0])));
        let encoded = [
            ("png", ImageFormat::Png, red.clone()),
            ("jpeg", ImageFormat::Jpeg, red.clone()),
            ("gif", ImageFormat::Gif, red.clone()),
            ("webp", ImageFormat::WebP, red.clone()),
            ("bmp", ImageFormat::Bmp, red.clone()),
            ("ico", ImageFormat::Ico, red.to_rgba8().into()),
            ("tiff", ImageFormat::Tiff, red.clone()),
            ("pnm", ImageFormat::Pnm, red.clone()),
            ("qoi", ImageFormat::Qoi, red.clone()),
            ("farbfeld", ImageFormat::Farbfeld, red.to_rgba16().into()),
            ("hdr", ImageFormat::Hdr, red.to_rgb32f().into()),
            ("exr", ImageFormat::OpenExr, red.to_rgb32f().into()),
        ];
        let mut files: Vec<_> = encoded
            .into_iter()
            .map(|(name, format, image)| {
                let mut file = std::io::Cursor::new(Vec::new());
                image
                    .write_to(&mut file, format)
                    .unwrap_or_else(|e| panic!("{name} is not written: {e}"));
                (name, file.into_inner())
            })
            .collect();
        files.push(("dds", dds()));
        files
    }

    /// DXT1, for which there is no encoder: every block is one plain red.
    fn dds() -> Vec<u8> {
        let mut words = [0u32; 31];
        words[0] = 124; // size of the header
        words[1] = 0x1007; // caps, height, width and pixel format are given
        words[2] = SIZE.1;
        words[3] = SIZE.0;
        words[18] = 32; // size of the pixel format
        words[19] = 4; // a four-character code follows
        words[20] = u32::from_le_bytes(*b"DXT1");
        words[26] = 0x1000; // a texture
        let mut file = b"DDS ".to_vec();
        file.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        for _ in 0..(SIZE.0 / 4) * (SIZE.1 / 4) {
            file.extend([0x00, 0xc8, 0x00, 0xc8, 0, 0, 0, 0]);
        }
        file
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200"><rect width="100%" height="100%" fill="#2F343D"/><text x="50%" y="50%">A</text></svg>"##;

    pub(crate) fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&[255, 0, 0, 255].repeat((w * h) as usize))
            .unwrap();
        drop(wr);
        out
    }

    /// Review re-review #1/#2: SVG is never decoded.
    #[test]
    fn svg_is_never_decoded() {
        assert!(looks_like_svg(SVG.as_bytes()));
        assert!(looks_like_svg(
            format!("<?xml version=\"1.0\"?>\n{SVG}").as_bytes()
        ));
        assert!(!looks_like_svg(&png_bytes(1, 1)));
        // A `<use>` fan-out bomb returns immediately.
        let bomb = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs><g id="a"><use xlink:href="#b"/><use xlink:href="#b"/></g></defs></svg>"##;
        let t = Instant::now();
        assert!(decode(bomb.as_bytes(), AVATAR_MAX_PX).is_err());
        assert!(t.elapsed() < Duration::from_millis(50));
        assert!(decode(b"", AVATAR_MAX_PX).is_err());
    }

    #[test]
    fn raster_decode_limits_and_downscale() {
        let img = decode(&png_bytes(4, 3), AVATAR_MAX_PX).unwrap();
        assert_eq!((img.width, img.height), (4, 3));
        // Large avatars are downscaled before caching.
        let big = decode(&png_bytes(1000, 500), AVATAR_MAX_PX).unwrap();
        assert!(big.width <= AVATAR_MAX_PX && big.height <= AVATAR_MAX_PX);
        assert_eq!(big.width, AVATAR_MAX_PX);
        // A PNG header claiming a huge size is rejected before allocation.
        let mut bomb = png_bytes(1, 1);
        bomb[16..20].copy_from_slice(&50_000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&50_000u32.to_be_bytes());
        assert!(decode(&bomb, AVATAR_MAX_PX).is_err());
        assert!(decode(b"garbage", AVATAR_MAX_PX).is_err());
        // The disk copy is the decoded image, larger than the views keep it.
        let (img, png) = decode_and_encode(&png_bytes(1000, 500), 500, (100, 40)).unwrap();
        assert_eq!((img.width, img.height), (80, 40));
        let again = decode(&png, IMAGE_MAX_PX).unwrap();
        assert_eq!((again.width, again.height), (500, 250));
    }

    #[test]
    fn a_picture_is_turned_as_its_file_says() {
        for (name, file) in samples::turned() {
            assert_eq!(shown_size(&file), Some(samples::UPRIGHT), "{name}");
            for (max, size) in [(IMAGE_MAX_PX, (48, 32)), (24, (24, 16))] {
                let img = decode(&file, max).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!((img.width, img.height), size, "{name}");
                let image::Handle::Rgba { pixels, .. } = &img.handle else {
                    panic!("{name}: no pixels");
                };
                // Two pixels from each side, away from the edges between the colours.
                let at = |x: u32, y: u32| {
                    let i = ((y * size.0 + x) * 4) as usize;
                    [pixels[i], pixels[i + 1], pixels[i + 2]].map(|v| v / 64)
                };
                let (right, bottom) = (size.0 - 3, size.1 - 3);
                let corners = [(2, 2), (right, 2), (2, bottom), (right, bottom)];
                assert_eq!(
                    corners.map(|(x, y)| at(x, y)),
                    [[3, 0, 0], [0, 0, 3], [1, 1, 1], [1, 1, 1]],
                    "{name}, {max}"
                );
            }
            // The box is that of the picture as it is shown.
            let img = decode_into(&file, (48, 16)).unwrap();
            assert_eq!((img.width, img.height), (24, 16), "{name}");
        }
    }

    #[test]
    fn a_tag_is_read_only_inside_its_file() {
        let (_, file) = samples::turned()
            .into_iter()
            .find(|(name, _)| name == "webp, tag 6")
            .unwrap();
        let at = file.windows(4).position(|w| w == b"EXIF").unwrap();
        let tag = webp_chunk(&file, b"EXIF").unwrap();
        assert_eq!(tag.len(), file.len() - at - 8);
        assert_eq!(webp_chunk(&file, b"XMP "), None);
        // One that says it is longer than the file turns nothing, and the picture opens.
        let mut long = file.clone();
        long[at + 4..at + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(webp_chunk(&long, b"EXIF"), None);
        assert_eq!(webp_chunk(&long, b"XMP "), None);
        for end in 0..file.len() {
            let _ = webp_chunk(&file[..end], b"EXIF");
        }
        let (w, h) = samples::UPRIGHT;
        assert_eq!(shown_size(&long), Some((h, w)));
        let img = decode(&long, IMAGE_MAX_PX).unwrap();
        assert_eq!((img.width, img.height), (h, w));
    }

    #[test]
    fn a_picture_above_the_memory_limit_is_not_read() {
        let (w, h) = samples::SIZE;
        for (name, file) in samples::one_of_each() {
            assert!(read(&file, h, u64::from(w * h)).is_err(), "{name}");
            assert!(read(&file, h - 1, MAX_DECODE_ALLOC).is_err(), "{name}");
        }
    }

    #[test]
    fn every_raster_format_opens() {
        for (name, file) in samples::one_of_each() {
            let img = decode(&file, IMAGE_MAX_PX).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((img.width, img.height), samples::SIZE, "{name}");
            let image::Handle::Rgba { pixels, .. } = &img.handle else {
                panic!("{name}: no pixels");
            };
            let [r, g, b, a] = pixels[..4] else {
                unreachable!()
            };
            // HDR and EXR hold linear light, the others the value itself; JPEG rounds.
            assert!(
                r > 100 && g < 10 && b < 10 && a == 255,
                "{name}: {r} {g} {b} {a}"
            );
        }
    }

    fn img(w: u32) -> Loaded {
        decode(&png_bytes(w, w), IMAGE_MAX_PX).unwrap()
    }

    #[test]
    fn wanted_dedup_failures_and_initials() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        assert!(images.get(&sid, "u1").is_none());
        assert!(images.get(&sid, "u1").is_none());
        assert!(images.has_wanted());
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        assert!(images.get(&sid, "u1").is_none());
        assert!(images.take_wanted(|_| true).is_empty(), "in flight");
        assert!(images.finish(&sid, 0, "u1".into(), Ok(Fetched::Image(img(1)))));
        assert!(images.get(&sid, "u1").is_some());
        // Failures back off.
        images.get(&sid, "bad");
        images.take_wanted(|_| true);
        images.finish(&sid, 0, "bad".into(), Err("x".into()));
        assert!(images.get(&sid, "bad").is_none());
        assert!(images.take_wanted(|_| true).is_empty());
        // SVG answers become initials and are not requested again.
        images.get(&sid, "svg");
        images.take_wanted(|_| true);
        images.finish(&sid, 0, "svg".into(), Ok(Fetched::Initials));
        assert!(images.get(&sid, "svg").is_none());
        assert!(images.shows_initials("svg"));
        assert!(images.take_wanted(|_| true).is_empty());
    }

    /// At a reconnect what the network failed is asked for again, also a
    /// fetch that still hangs on the old connection; a refusal waits, and so
    /// does another server's failure.
    #[test]
    fn a_reconnect_asks_again_for_what_the_network_failed() {
        let mut images = Images::new(None);
        let (a, b) = (ServerId("a".into()), ServerId("b".into()));
        let network = || Err(FetchError::timed_out());
        for url in ["gone", "refused", "hung", "hung404"] {
            images.get(&a, url);
        }
        images.get(&b, "other");
        assert_eq!(images.take_wanted(|_| true).len(), 5);
        images.finish(&a, 0, "gone".into(), network());
        images.finish(&a, 0, "refused".into(), Err("404".into()));
        images.finish(&b, 0, "other".into(), network());
        let all = |images: &mut Images| {
            for url in ["gone", "refused", "hung", "hung404"] {
                images.get(&a, url);
            }
            images.get(&b, "other");
            let mut urls: Vec<_> = images
                .take_wanted(|_| true)
                .into_iter()
                .map(|r| r.url)
                .collect();
            urls.sort();
            urls
        };
        assert!(all(&mut images).is_empty());

        let (gone, other) = (images.state("gone"), images.state("other"));
        images.retry_failed(&a);
        assert_ne!(images.state("gone"), gone, "memoised views ask too");
        assert_eq!(images.state("other"), other);
        assert_eq!(all(&mut images), ["gone"]);
        images.finish(&a, 0, "hung".into(), network());
        images.finish(&a, 0, "hung404".into(), Err("404".into()));
        assert_eq!(all(&mut images), ["hung"]);
        // The new tries count: no loop, also when the connection comes and goes.
        images.finish(&a, 0, "gone".into(), network());
        images.finish(&a, 0, "hung".into(), network());
        assert!(all(&mut images).is_empty());
        images.retry_failed(&a);
        assert!(all(&mut images).is_empty());
    }

    #[test]
    fn network_failures_are_told_from_refusals() {
        use rocketchat::Error as E;
        let status = |status| E::Status {
            status,
            body: String::new(),
        };
        for (e, network) in [
            (E::Timeout("x"), true),
            (E::Io(std::io::ErrorKind::ConnectionReset.into()), true),
            (status(502), true),
            (status(404), false),
            (status(403), false),
            (E::BodyTooLarge, false),
            (E::Url("x".into()), false),
            // Another network may allow it.
            (E::Destination, true),
        ] {
            assert_eq!(FetchError::from(e).network, network);
        }
    }

    /// App review #57: a sidebar of 2000 rows does not start 2000 fetches at
    /// once; what the latest frame asked for goes first.
    #[test]
    fn fetches_are_bounded_per_server_newest_first() {
        let mut images = Images::new(None);
        let (a, b) = (ServerId("a".into()), ServerId("b".into()));
        for i in 0..2000 {
            images.get(&a, &format!("a{i}"));
        }
        images.get(&b, "b0");
        let first = images.take_wanted(|_| true);
        assert_eq!(first.len(), MAX_FETCHES_PER_SERVER + 1);
        assert_eq!(first[0].url, "a0", "request order within a frame");
        assert!(
            first.iter().any(|r| r.url == "b0"),
            "servers are independent"
        );
        assert!(images.take_wanted(|_| true).is_empty(), "all slots busy");
        // The next frame shows a room: its image jumps the queue.
        images.get(&a, "room-image");
        images.finish(&a, 0, "a0".into(), Err("x".into()));
        let next = images.take_wanted(|_| true);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].url, "room-image");
        // Duplicates are not queued twice.
        let queued = images.wanted.borrow().len();
        images.get(&a, "a1999");
        assert_eq!(images.wanted.borrow().len(), queued);
    }

    /// Of the viewer's pictures only the named ones stay decoded or on their
    /// way; the others' fetches end and leave their slots.
    #[test]
    fn pictures_in_full_size_are_let_go() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let want = |images: &Images, url: &str| {
            images.want(ImageRequest {
                full: true,
                ..ImageRequest::new(sid.clone(), url.into())
            })
        };
        let has = |images: &Images, url: &str| images.contains(&key_of(url, true));
        let come = |images: &mut Images, url: &str| {
            images.finish(
                &sid,
                0,
                key_of(url, true).into(),
                Ok(Fetched::Image(img(64))),
            );
        };
        images.finish(&sid, 0, "a".into(), Ok(Fetched::Image(img(8))));
        for url in ["a", "b", "c", "d"] {
            images.keep_full([url], ["a", "b", "c", "d"]);
            assert!(want(&images, url));
            assert_eq!(images.take_wanted(|_| true).len(), 1);
            come(&mut images, url);
        }
        images.keep_full(["c"], ["b", "d"]);
        images.take_wanted(|_| true);
        assert_eq!(
            ["a", "b", "c", "d"].map(|u| has(&images, u)),
            [false, true, true, true]
        );
        assert!(images.contains("a"), "the small copy is the message's");

        // Shown: d. On its way, a step ahead: e. Waiting: f.
        images.keep_full(["d", "e"], ["c"]);
        assert!(want(&images, "e"));
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        let (_task, handle) = iced::Task::<()>::none().abortable();
        images.runs_as(&key_of("e", true), handle.clone());
        images.take_wanted(|_| true);
        assert!(!handle.is_aborted() && images.fetching() == 1);
        // The person goes the other way.
        images.keep_full(["c", "b"], ["d"]);
        assert!(images.take_wanted(|_| true).is_empty(), "both are there");
        assert!(handle.is_aborted());
        assert_eq!(images.fetching(), 0);
        // Its answer was already here.
        come(&mut images, "e");
        assert!(!has(&images, "e"));
        // One that waits for its turn does not go out at all.
        images.keep_full(["c", "f"], []);
        assert!(want(&images, "f"));
        images.keep_full(["c"], []);
        assert!(images.take_wanted(|_| true).is_empty());
        // Shown again by a view that nothing named meanwhile.
        assert!(images.get_full(&sid, "e").is_none());
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        come(&mut images, "e");
        assert!(has(&images, "e"));
    }

    /// Re-review #12/#7: LRU bounded by entries and bytes; used entries stay.
    #[test]
    fn lru_entries_and_bytes() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let small = img(1);
        images.insert("hot".into(), small.clone(), 0);
        for i in 0..MEMORY_CAPACITY + 50 {
            images.begin_pass();
            images.insert(format!("u{i}"), small.clone(), 0);
            if i % 100 == 0 {
                assert!(images.get(&sid, "hot").is_some());
            }
        }
        assert!(images.len() <= MEMORY_CAPACITY);
        assert!(images.contains("hot"));
        images.set_working_set(5000);
        assert!(images.capacity() >= 5000);
        let mut images = Images::new(None);
        images.budget = 10 * 128 * 128 * 4;
        for i in 0..50 {
            images.begin_pass();
            images.insert(format!("b{i}"), img(128), 0);
        }
        assert!(images.memory_bytes() <= images.budget);
        assert!(images.len() <= 10);
    }

    #[test]
    fn avatar_urls_invalidation_and_generations() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let sid = ServerId("srv1".into());
        let u = Images::avatar_url(
            &server,
            &Avatar::User {
                username: "bob".into(),
            },
        );
        assert_eq!(u, "http://localhost:3000/avatar/bob?size=64");
        assert!(is_server_avatar(&server, &u));
        assert!(!is_server_avatar(
            &server,
            "http://localhost:3000/file-upload/x.png"
        ));
        let r = Images::avatar_url(
            &server,
            &Avatar::Room {
                rid: "R".into(),
                etag: Some("e1".into()),
            },
        );
        assert_eq!(r, "http://localhost:3000/avatar/room/R?size=64&etag=e1");
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(Some(dir.path().to_owned()));
        let sdir = images.server_dir(&sid).unwrap();
        write_cache_entry(&disk_paths(&sdir, &u)[1], &png_bytes(1, 1)).unwrap();
        images.insert(u.clone(), img(1), 0);
        images.insert(r.clone(), img(1), 0);
        let dropped = images.invalidate_avatar(&sid, &server, Some("bob"), None, None);
        assert_eq!(dropped, vec![u.clone()]);
        assert!(!images.contains(&u));
        assert!(images.contains(&r));
        assert!(!disk_paths(&sdir, &u)[1].exists());
        let w = images.take_wanted(|_| true);
        assert_eq!(w.len(), 1, "re-requested right away");
        // Review: `/avatar/uid/` copies (thread followers) go too when the
        // user's id is known.
        let by_id = Images::avatar_url(&server, &Avatar::UserId { uid: "B1".into() });
        assert_eq!(by_id, "http://localhost:3000/avatar/uid/B1?size=64");
        images.insert(by_id.clone(), img(1), 0);
        let dropped = images.invalidate_avatar(&sid, &server, Some("bob"), Some("B1"), None);
        assert_eq!(dropped, vec![by_id.clone()]);
        assert!(!images.contains(&by_id));
        assert!(images.contains(&r));
        let _ = images.take_wanted(|_| true);
        // Purge bumps the generation: an in-flight result is dropped.
        let generation = images.generation(&sid);
        assert_eq!(images.purge_server(&sid, &server), Some(sdir));
        assert!(!images.contains(&r));
        assert!(!images.finish(&sid, generation, u.clone(), Ok(Fetched::Image(img(1)))));
        assert!(!images.contains(&u));
        assert_eq!(images.memory_bytes(), 0);
    }

    /// A server suspended by the policy: its queued and in-flight requests
    /// go, late results are dropped, the caches stay.
    #[test]
    fn forget_requests_keeps_the_caches() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let sid = ServerId("srv1".into());
        let other = ServerId("srv2".into());
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(Some(dir.path().to_owned()));
        let cached = Images::avatar_url(
            &server,
            &Avatar::User {
                username: "a".into(),
            },
        );
        images.insert(cached.clone(), img(1), 0);
        let sdir = images.server_dir(&sid).unwrap();
        write_cache_entry(&disk_paths(&sdir, &cached)[1], &png_bytes(1, 1)).unwrap();
        let req = |s: &ServerId, u: &str| {
            let url = format!("http://localhost:3000/file-upload/{u}.png");
            ImageRequest::new(s.clone(), url)
        };
        images.want(req(&sid, "flying"));
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        let generation = images.generation(&sid);
        images.want(req(&sid, "queued"));
        images.want(req(&other, "kept"));
        images.forget_requests(&sid);
        let left: Vec<_> = images
            .take_wanted(|_| true)
            .into_iter()
            .map(|r| r.url)
            .collect();
        assert_eq!(left, vec![req(&other, "kept").url]);
        assert!(!images.finish(
            &sid,
            generation,
            req(&sid, "flying").url,
            Ok(Fetched::Image(img(1)))
        ));
        assert!(images.contains(&cached));
        assert!(disk_paths(&sdir, &cached)[1].exists());
        // One that may not go out stays queued, and is new only once.
        assert!(images.want(req(&sid, "again")));
        assert!(images.take_ready(|_, _| None).is_empty());
        assert!(!images.want(req(&sid, "again")));
        assert_eq!(images.take_wanted(|_| true).len(), 1);
    }

    /// Only a request that is new asks for a pass after the frame; a failed one
    /// is new again when its pause is over.
    #[test]
    fn only_a_new_request_is_told() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let want = |images: &Images| images.want(ImageRequest::new(sid.clone(), "u".into()));
        assert!(want(&images));
        assert!(!want(&images), "queued");
        images.take_wanted(|_| true);
        assert!(!want(&images), "in flight");
        images.finish(&sid, 0, "u".into(), Err("404".into()));
        assert!(!want(&images), "failed");
        images.ahead = REFUSED_PAUSE[0];
        assert!(want(&images));
        images.take_wanted(|_| true);
        images.finish(&sid, 0, "u".into(), Ok(Fetched::Image(img(1))));
        assert!(!want(&images), "loaded");
        assert!(!images.want(ImageRequest::new(sid.clone(), "a\0full".into())));
    }

    /// Pauses double up to a bound; a reconnect ends one early, but one that
    /// comes and goes every second not more often than the pause lasts.
    #[test]
    fn a_picture_that_keeps_failing_is_asked_for_ever_less() {
        let s = Duration::from_secs;
        assert_eq!(
            [1, 2, 3, 6].map(|n| pause(true, n)),
            [s(5), s(10), s(20), s(160)]
        );
        assert_eq!([7, 90, u32::MAX].map(|n| pause(true, n)), [s(300); 3]);
        assert_eq!(
            [1, 2, 5, 90].map(|n| pause(false, n)),
            [s(300), s(600), s(3600), s(3600)]
        );

        let sid = ServerId("s".into());
        for (reconnects, at_most) in [(false, 9), (true, 18)] {
            let mut images = Images::new(None);
            let mut asked = Vec::new();
            for second in 0..900u64 {
                images.ahead = s(second);
                if reconnects {
                    images.retry_failed(&sid);
                }
                images.get(&sid, "u");
                if !images.take_wanted(|_| true).is_empty() {
                    asked.push(second);
                    images.finish(&sid, 0, "u".into(), Err(FetchError::timed_out()));
                }
            }
            assert!((6..=at_most).contains(&asked.len()), "{asked:?}");
            let last = asked[asked.len() - 1] - asked[asked.len() - 2];
            assert!(last >= 100, "{asked:?}");
        }
    }

    /// The key of a built row turns when its picture is due, once per failure,
    /// and a timer wakes the views for it, one for all that are due.
    #[test]
    fn a_failed_picture_is_due_again() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let (missing, mut seen) = (images.state("u"), HashSet::new());
        assert!(seen.insert(missing));
        for _ in 0..3 {
            images.get(&sid, "u");
            assert_eq!(images.take_wanted(|_| true).len(), 1);
            let running = images.state("u");
            assert!(!seen.insert(running), "asking builds no row again");
            images.finish(&sid, 0, "u".into(), Err(FetchError::timed_out()));
            assert!(seen.insert(images.state("u")));
            let wake = images.next_wake().unwrap();
            assert_eq!(images.next_wake(), None, "one timer");
            images.ahead += wake;
            assert!(seen.insert(images.state("u")));
            assert_eq!(images.next_wake(), None, "not for what is due");
        }
        images.get(&sid, "u");
        images.take_wanted(|_| true);
        images.finish(&sid, 0, "u".into(), Ok(Fetched::Image(img(1))));
        assert!(seen.insert(images.state("u")));
    }

    /// Given back because the server had not answered: it holds no slot, waits
    /// in the queue and is no failure.
    #[test]
    fn what_waits_for_the_server_holds_no_slot() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        for i in 0..MAX_FOREIGN_FETCHES_PER_SERVER {
            images.get(&sid, &format!("http://nas/{i}.png"));
        }
        let taken = images.take_wanted(|_| false);
        assert_eq!(taken.len(), MAX_FOREIGN_FETCHES_PER_SERVER);
        images.get(&sid, "http://cdn/a.png");
        images.get_full(&sid, "http://cdn/a.png");
        assert!(images.take_wanted(|_| false).is_empty());
        for r in &taken {
            images.finish(&sid, 0, r.key(), Err(FetchError::unanswered()));
        }
        let ready = |images: &mut Images, answered: bool| {
            let own =
                |_: &ImageRequest, unanswered: bool| (answered || !unanswered).then_some(false);
            images.take_ready(own)
        };
        let others = ready(&mut images, false);
        assert_eq!(others.len(), 2);
        assert!(others.iter().all(|r| r.url == "http://cdn/a.png"));
        assert!(!images.want(taken[0].clone()), "still queued");
        // One in full size comes back as such.
        let full = others.iter().find(|r| r.full).unwrap();
        images.finish(&sid, 0, full.key(), Err(FetchError::unanswered()));
        assert_eq!(images.side_sets().1, 0);
        for r in others.iter().filter(|r| !r.full) {
            images.finish(&sid, 0, r.key(), Ok(Fetched::Image(img(1))));
        }
        assert!(ready(&mut images, false).is_empty());
        let mut last = Vec::new();
        loop {
            let now = ready(&mut images, true);
            if now.is_empty() {
                break;
            }
            for r in &now {
                images.finish(&sid, 0, r.key(), Ok(Fetched::Image(img(1))));
            }
            last.extend(now);
        }
        assert_eq!(last.len(), taken.len() + 1);
        assert!(last.contains(full));
    }

    /// Built rows that show `n` pictures of `w`×`h`, as the timeline does it: the
    /// key of each is read in every pass, and a row is built when it changed.
    /// The pictures fetched, and those of the last ten passes.
    fn passes(images: &mut Images, n: usize, (w, h): (u32, u32)) -> (usize, usize) {
        let sid = ServerId("s".into());
        let tiny = img(1).handle;
        let mut keys = vec![None; n];
        let (mut all, mut last) = (0, 0);
        // Twelve come in a pass.
        let rounds = n.min(1_100);
        for round in 0..rounds {
            images.begin_pass();
            for (i, key) in keys.iter_mut().enumerate() {
                let url = format!("http://h/{i}");
                let now = Some(images.state(&url));
                if *key != now {
                    *key = now;
                    images.get(&sid, &url);
                }
            }
            for r in images.take_wanted(|_| true) {
                all += 1;
                last += usize::from(round + 10 >= rounds);
                let img = Loaded {
                    handle: tiny.clone(),
                    width: w,
                    height: h,
                };
                images.finish(&sid, 0, r.key(), Ok(Fetched::Image(img)));
            }
            assert!(images.memory_bytes() <= MEMORY_BUDGET / 2 * 3);
            assert!(images.len() <= images.capacity() * 4);
        }
        (all, last)
    }

    /// More shown pictures than the budget: each is fetched once and kept, past
    /// the budget at a quarter of its area. Where not even that fits, or there are
    /// too many, those asked for last stay and nothing goes round. A pass that
    /// shows none of them brings the memory back under the budget.
    #[test]
    fn shown_pictures_do_not_fetch_each_other_out() {
        for (n, size, kept) in [
            (60, (1600, 1200), 60),
            (400, SHOWN_MAX, 400),
            (1100, SHOWN_MAX, 932),
            (5000, (4, 4), MEMORY_CAPACITY * 4),
        ] {
            let mut images = Images::new(None);
            let (all, last) = passes(&mut images, n, size);
            assert_eq!((all, last), (n, 0), "{n} of {size:?}");
            assert_eq!(images.len(), kept, "{n} of {size:?}");
            let there = |i: &usize| images.contains(&format!("http://h/{i}"));
            assert!((n - kept..n).all(|i| there(&i)), "{n} of {size:?}");
            // The viewer's picture and a face have room always, with all their pixels.
            let sid = ServerId("s".into());
            assert!(images.get_full(&sid, "http://h/0").is_none());
            assert!(images.get(&sid, "face").is_none());
            for r in images.take_wanted(|_| true) {
                let size = match r.full {
                    true => (1600, 1200),
                    false if r.url == "face" => (64, 64),
                    false => continue,
                };
                let whole = loaded(::image::RgbaImage::new(size.0, size.1));
                images.finish(&sid, 0, r.key(), Ok(Fetched::Image(whole)));
            }
            let full = images.get_full(&sid, "http://h/0").unwrap();
            assert_eq!(pixels(full), (1600, 1200), "{n} of {size:?}");
            let face = images.get(&sid, "face").unwrap();
            assert_eq!(pixels(face), (64, 64), "{n} of {size:?}");

            images.begin_pass();
            images.set_working_set(0);
            assert!(images.memory_bytes() <= MEMORY_BUDGET);
            assert!(images.len() <= images.capacity());
        }
    }

    /// The size of what is really there.
    fn pixels(l: &Loaded) -> (u32, u32) {
        match &l.handle {
            image::Handle::Rgba { width, height, .. } => (*width, *height),
            _ => panic!("no pixels"),
        }
    }

    /// A workspace of many custom emoji: the picker shows them all at once, those in
    /// sight first, and they take no place from the room.
    #[test]
    fn a_grid_of_emoji_has_room_beside_the_room() {
        let mut images = Images::new(None);
        let all = urls(0..60 + 3000);
        for shown in [&all[..60], &all, &all] {
            show(&mut images, shown, (64, 64));
            images.set_working_set(100);
            assert!(shown.iter().all(|u| images.contains(u)));
        }
        assert_eq!(show(&mut images, &all, (64, 64)), 0);
        assert!(!images.is_crowded());
    }

    /// Past the budget the pictures asked for last, which are on the screen, keep
    /// their pixels.
    #[test]
    fn the_newest_pictures_stay_sharp() {
        let mut images = Images::new(None);
        let all = urls(0..200);
        assert_eq!(show(&mut images, &all, SHOWN_MAX), 200);
        let small = |u: &String| images.cache[u].small;
        let sharp = all.iter().position(|u| !small(u)).unwrap();
        assert!((1..100).contains(&sharp), "{sharp}");
        assert!(all[..sharp].iter().all(small) && !all[sharp..].iter().any(small));
        assert!(images.memory_bytes() <= MEMORY_BUDGET);
    }

    /// The second try runs when the server is reached again and fails over the old
    /// connection, so it is due at once: the views ask, though the one before was
    /// due as well. In the sidebar and in a row, also after a refusal.
    #[test]
    fn a_try_that_the_reconnect_overtook_is_made_again() {
        for face in [true, false] {
            for refused in [false, true] {
                let mut images = Images::new(None);
                let sid = ServerId("s".into());
                let mut key = None;
                // A view that is built again when its key changed.
                let mut asks = |images: &mut Images| {
                    images.begin_pass();
                    let now = Some(if face {
                        images.face_state("u")
                    } else {
                        images.state("u")
                    });
                    if key != now {
                        key = now;
                        images.get(&sid, "u");
                    }
                    images.take_wanted(|_| true).len() == 1
                };
                let case = format!("face {face}, refused {refused}");
                assert!(asks(&mut images), "{case}");
                let first = if refused {
                    "403".into()
                } else {
                    FetchError::timed_out()
                };
                images.finish(&sid, 0, "u".into(), Err(first));
                assert!(!asks(&mut images), "{case}");
                let wake = images.next_wake().unwrap();
                images.ahead += wake;
                assert!(asks(&mut images), "{case}");
                images.retry_failed(&sid);
                assert!(!asks(&mut images), "{case}: still running");
                images.ahead += Duration::from_secs(30);
                images.finish(&sid, 0, "u".into(), Err(FetchError::timed_out()));
                assert!(asks(&mut images), "{case}");
                images.finish(&sid, 0, "u".into(), Ok(Fetched::Image(img(1))));
                assert!(!asks(&mut images) && images.contains("u"), "{case}");
            }
        }
    }

    /// Failures of rooms left long ago take no slot from what is shown now.
    #[test]
    fn old_failures_do_not_slow_a_room() {
        for marks in [MAX_FAILED - 20, MAX_FAILED - 2, MAX_FAILED - 1] {
            let mut images = Images::new(None);
            let sid = ServerId("s".into());
            for url in urls(1000..1000 + marks) {
                images.finish(&sid, 0, url, Err("404".into()));
            }
            images.begin_pass();
            for url in urls(0..300) {
                images.get(&sid, &url);
            }
            let first = images.take_wanted(|_| true);
            assert_eq!(first.len(), MAX_FETCHES_PER_SERVER, "{marks}");
        }
    }

    /// A picture of `size` in name only.
    fn claims(size: (u32, u32)) -> Loaded {
        Loaded {
            handle: image::Handle::from_rgba(1, 1, vec![0; 4]),
            width: size.0,
            height: size.1,
        }
    }

    /// A pass that shows `urls` as built rows and what it asks for, answered.
    /// How many were fetched.
    fn show(images: &mut Images, urls: &[String], size: (u32, u32)) -> usize {
        let sid = ServerId("s".into());
        images.begin_pass();
        for url in urls {
            images.state(url);
            images.get(&sid, url);
        }
        let mut n = 0;
        loop {
            let now = images.take_wanted(|_| true);
            if now.is_empty() {
                return n;
            }
            for r in now {
                n += 1;
                images.finish(&sid, 0, r.key(), Ok(Fetched::Image(claims(size))));
            }
        }
    }

    fn urls(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("http://h/{i}")).collect()
    }

    /// A picture that found no room is no failure: it is asked for as soon as a
    /// pass shows less, only as many as fit, and one that is shown elsewhere at once.
    #[test]
    fn what_found_no_room_comes_when_there_is() {
        let mut images = Images::new(None);
        let all = urls(0..1000);
        assert_eq!(show(&mut images, &all, SHOWN_MAX), 1000);
        assert_eq!((images.len(), images.side_sets().1), (932, 0));
        assert!(images.is_crowded());
        // Those asked for first are missing, and nobody asks while it stays so.
        let missing: Vec<_> = all
            .iter()
            .filter(|u| !images.contains(u))
            .cloned()
            .collect();
        assert_eq!(missing, all[..68]);
        let key = images.state(&all[0]);
        for _ in 0..3 {
            assert_eq!(show(&mut images, &all, SHOWN_MAX), 0);
        }
        assert_eq!(images.state(&all[0]), key);
        // Ten less: ten of the missing come, those asked for last.
        assert_eq!(show(&mut images, &all[..990], SHOWN_MAX), 0);
        images.take_wanted(|_| true);
        assert_eq!(images.state(&all[0]), key);
        assert_ne!(images.state(&all[67]), key, "built rows ask");
        assert_eq!(show(&mut images, &all[..990], SHOWN_MAX), 10);
        assert!(all[58..990].iter().all(|u| images.contains(u)));
        // In another room there is nothing to wait for.
        assert_eq!(show(&mut images, &all[..1], SHOWN_MAX), 0);
        assert_eq!(show(&mut images, &all[..1], SHOWN_MAX), 1);
        assert!(images.contains(&all[0]) && !images.is_crowded());
    }

    /// Scrolled up a room of pictures, the ones on the screen are there.
    #[test]
    fn the_pictures_scrolled_to_are_there() {
        let mut images = Images::new(None);
        for window in (60..1500).step_by(40) {
            // From the oldest down, as rows are built.
            let shown: Vec<_> = urls(0..window).into_iter().rev().collect();
            show(&mut images, &shown, SHOWN_MAX);
            assert_eq!(show(&mut images, &shown, SHOWN_MAX), 0);
            let there = |u: &&String| images.contains(u);
            assert_eq!(shown[..40].iter().filter(there).count(), 40, "{window}");
            assert!(images.memory_bytes() <= MEMORY_BUDGET / 2 * 3);
        }
    }

    /// The views lay out a picture kept at a quarter of its area as before.
    #[test]
    fn a_quarter_is_laid_out_as_the_whole() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        images.budget = 250 * 180 * 4;
        let halves = ::image::RgbaImage::from_fn(200, 180, |x, _| {
            ::image::Rgba(if x < 100 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 200, 255]
            })
        });
        for url in ["a", "b"] {
            images.insert(url.into(), loaded(halves.clone()), images.next_seq());
        }
        for (url, size) in [("a", (100, 90)), ("b", (200, 180))] {
            let l = images.get(&sid, url).unwrap();
            assert_eq!((l.width, l.height), (200, 180));
            let image::Handle::Rgba {
                width,
                height,
                pixels,
                ..
            } = &l.handle
            else {
                panic!("no pixels");
            };
            assert_eq!((*width, *height), size);
            assert_eq!(pixels.len(), (size.0 * size.1 * 4) as usize);
            assert_eq!(pixels[..4], [200, 0, 0, 255]);
            assert_eq!(pixels[pixels.len() - 4..], [0, 0, 200, 255]);
        }
        assert_eq!(images.memory_bytes(), 200 * 180 * 4 + 100 * 90 * 4);
    }

    /// Faces that no view shows go after the larger pictures and stay beside a
    /// heavy room; those of the list beside it have a place also where a room
    /// shows more than there may be.
    #[test]
    fn faces_stay_beside_a_heavy_room() {
        let mut images = Images::new(None);
        let faces: Vec<_> = (0..25).map(|i| format!("face{i}")).collect();
        let there = |images: &Images| faces.iter().filter(|f| images.contains(f)).count();
        show(&mut images, &faces, (64, 64));
        show(&mut images, &urls(0..100), SHOWN_MAX);
        // The larger ones of the room before go first, though shown later.
        for n in [120, 180, 400, 1200] {
            show(&mut images, &urls(1000..1000 + n), SHOWN_MAX);
            images.set_working_set(0);
            assert!(images.len() > n.min(900), "{n}");
            assert_eq!(there(&images), 25, "{n}");
        }
        assert!(!images.contains("http://h/0"));

        let mut images = Images::new(None);
        show(&mut images, &faces, (64, 64));
        let tiny = urls(0..5000);
        for _ in 0..3 {
            images.begin_pass();
            for f in &faces {
                images.face_state(f);
            }
            for r in tiny.iter().filter(|u| images.asks(u)).collect::<Vec<_>>() {
                images.insert(r.clone(), claims((4, 4)), images.next_seq());
            }
            assert_eq!(images.len(), MEMORY_CAPACITY * 4);
            assert_eq!(there(&images), 25);
        }
    }

    /// More failing pictures on the screen than are remembered: the rest is not
    /// asked for, each other one only after its pause, for ten minutes. Those of
    /// a room that was left make place for others.
    #[test]
    fn more_failures_than_are_remembered_ask_for_nothing_new() {
        let n = MAX_FAILED + 100;
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let rows = urls(0..n);
        let mut keys = vec![None; n];
        let mut asked: HashMap<String, usize> = HashMap::new();
        let mut ticks = |images: &mut Images, seconds: std::ops::Range<u64>, rows: &[String]| {
            for second in seconds {
                images.ahead = Duration::from_secs(second);
                loop {
                    images.begin_pass();
                    for (url, key) in rows.iter().zip(&mut keys) {
                        let now = Some(images.state(url));
                        if *key != now {
                            *key = now;
                            images.get(&sid, url);
                        }
                    }
                    let now = images.take_wanted(|_| true);
                    if now.is_empty() {
                        break;
                    }
                    for r in now {
                        images.finish(&sid, 0, r.key(), Err("404".into()));
                        *asked.entry(r.url).or_default() += 1;
                    }
                    assert!(images.failed.len() <= MAX_FAILED);
                }
            }
            (asked.len(), asked.values().sum::<usize>())
        };
        assert_eq!(
            ticks(&mut images, 0..600, &rows),
            (MAX_FAILED, 2 * MAX_FAILED)
        );
        assert!(images.is_crowded());
        // The others alone on the screen.
        let (all, _) = ticks(&mut images, 600..602, &rows[..1]);
        assert_eq!(all, n);
    }

    /// Pictures that hang leave the slots to others for as long as they held them,
    /// and take them after what was not tried yet.
    #[test]
    fn a_picture_that_hangs_leaves_its_slot_to_others() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let s = Duration::from_secs;
        let hang = urls(0..MAX_FETCHES_PER_SERVER);
        for u in &hang {
            images.get(&sid, u);
        }
        assert_eq!(images.take_wanted(|_| true).len(), hang.len());
        images.get(&sid, "face");
        assert!(images.take_wanted(|_| true).is_empty());
        for u in &hang {
            images.finish(&sid, 0, u.clone(), Err(FetchError::timed_out()));
        }
        images.ahead += s(5);
        for u in &hang {
            images.get(&sid, u);
        }
        let next = images.take_wanted(|_| true);
        assert_eq!((next.len(), &*next[0].url), (hang.len(), "face"));

        let mut images = Images::new(None);
        for (took, wait) in [(0, 5), (30, 30), (60, 60), (2, 40)] {
            images.get(&sid, "u");
            assert_eq!(images.take_wanted(|_| true).len(), 1);
            images.ahead += s(took);
            images.finish(&sid, 0, "u".into(), Err(FetchError::timed_out()));
            images.ahead += s(wait) - Duration::from_millis(500);
            images.get(&sid, "u");
            assert!(!images.has_wanted(), "{took}");
            images.ahead += s(1);
        }
    }

    /// Letters take the place of an older picture, in the memory and on the disk.
    #[tokio::test]
    async fn letters_replace_an_older_picture() {
        let sid = ServerId("s".into());
        let mut images = Images::new(None);
        images.get(&sid, "u");
        images.take_wanted(|_| true);
        images.finish(&sid, 0, "u".into(), Ok(Fetched::Old(img(4))));
        let old = images.state("u");
        images.ahead = NETWORK_PAUSE[0];
        assert!(images.get(&sid, "u").is_some());
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        images.finish(&sid, 0, "u".into(), Ok(Fetched::Initials));
        assert!(images.get(&sid, "u").is_none() && images.shows_initials("u"));
        assert_ne!(images.state("u"), old);
        assert_eq!(images.memory_bytes(), 0);

        let root = tempfile::tempdir().unwrap();
        let [marker, png] = disk_paths(&root.path().join("s"), "u");
        write_cache_entry(&png, &png_bytes(1, 1)).unwrap();
        write_cache_entry(&marker, b"").unwrap();
        assert!(marker.exists() && !png.exists());
        write_cache_entry(&png, &png_bytes(1, 1)).unwrap();
        assert!(png.exists() && !marker.exists());
    }

    /// Answers every request with `answer` and keeps the requests' heads.
    async fn stub(answer: Vec<u8>) -> (ServerUrl, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut buf).await {
                        Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
                let _ = sock.write_all(&answer).await;
            }
        });
        (ServerUrl::parse(&url).unwrap(), heads)
    }

    fn answer(status: &str, kind: &str, body: &[u8]) -> Vec<u8> {
        let len = body.len();
        let mut a = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        a.extend_from_slice(body);
        a
    }

    fn client(server: &ServerUrl) -> RestClient {
        let tls = crate::session::tls_for(&[]).unwrap();
        let rest = RestClient::new(server.clone(), &tls).unwrap();
        rest.set_credentials(Some(rocketchat::Credentials::new("u", "t")));
        rest
    }

    async fn fetch_url(rest: &RestClient, dir: &Path, url: &str, full: bool) -> FetchResult {
        let req = ImageRequest {
            full,
            ..ImageRequest::new(ServerId("s".into()), url.to_owned())
        };
        let r = fetch(rest.clone(), Some(dir.to_owned()), req).await;
        if let Some((path, bytes)) = &r.write {
            write_cache_entry(path, bytes).unwrap();
        }
        r
    }

    fn files(dir: &Path) -> Vec<PathBuf> {
        let dir = std::fs::read_dir(dir).into_iter().flatten().flatten();
        dir.map(|f| f.path()).collect()
    }

    fn age(path: &Path, age: Duration) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - age).unwrap();
    }

    /// Letters the server gives to who does not say who asks are no decision;
    /// those the account gets are. The markers of older versions count for
    /// nothing and go with the first look at the disk.
    #[tokio::test]
    async fn letters_count_only_for_the_account() {
        let (server, heads) = stub(answer("200 OK", "image/svg+xml", SVG.as_bytes())).await;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("s");
        let url = server.avatar_user("alice", Some(AVATAR_PX));
        let old = dir.join(format!("{}.initials", hash(&url)));
        write_private_entry(&old, b"");
        let rest = client(&server);
        rest.set_credentials(None);
        for _ in 0..2 {
            let e = fetch_url(&rest, &dir, &url, false)
                .await
                .fetched
                .unwrap_err();
            assert!(e.network && !e.unanswered);
            assert_eq!(files(&dir), std::slice::from_ref(&old));
        }
        assert_eq!(heads.lock().unwrap().len(), 2, "asked again");
        rest.set_credentials(Some(rocketchat::Credentials::new("u", "t")));
        for _ in 0..2 {
            let r = fetch_url(&rest, &dir, &url, false).await;
            assert!(matches!(r.fetched, Ok(Fetched::Initials)));
        }
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 3, "the marker answers");
        assert!(heads[2].contains("rc_uid=u; rc_token=t"));
        assert_eq!(files(&dir).len(), 2);
        // Another test may be looking through its own cache.
        for _ in 0..1000 {
            trim_disk(root.path(), DEFAULT_DISK_CAP);
            if !old.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(files(&dir), [disk_paths(&dir, &url)[0].clone()]);
    }

    /// The views get a small copy and the viewer the picture; one file, as large
    /// as older versions wrote it, serves both, whoever came first.
    #[tokio::test]
    async fn the_viewer_never_gets_the_small_copy() {
        let png = png_bytes(1600, 1200);
        let (server, heads) = stub(answer("200 OK", "image/png", &png)).await;
        let rest = client(&server);
        let url = server.join("file-upload/f/a.png");
        for first in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join("images").join("s");
            let mut images = Images::new(None);
            let sid = ServerId("s".into());
            for full in [first, !first] {
                let size = if full { (1600, 1200) } else { (720, 540) };
                let r = fetch_url(&rest, &dir, &url, full).await;
                let Ok(Fetched::Image(img)) = &r.fetched else {
                    panic!("{:?}", r.fetched);
                };
                assert_eq!((img.width, img.height), size);
                let _ = (images.get(&sid, &url), images.get_full(&sid, &url));
                let key = key_of(&url, full).into_owned();
                assert!(images.finish(&sid, 0, key, r.fetched));
                let shown = images.get(&sid, &url).map(|l| l.width);
                let viewer = images.get_full(&sid, &url).map(|l| l.width);
                if full == first {
                    let one = if full {
                        (None, Some(1600))
                    } else {
                        (Some(720), None)
                    };
                    assert_eq!((shown, viewer), one);
                } else {
                    assert_eq!((shown, viewer), (Some(720), Some(1600)));
                }
            }
            let kept = std::fs::read(&disk_paths(&dir, &url)[1]).unwrap();
            assert_eq!(shown_size(&kept), Some((1600, 1200)));
        }
        assert_eq!(heads.lock().unwrap().len(), 2, "one download each");
    }

    /// An old copy on the disk is shown when the network fails, not when the
    /// server says that there is nothing, and is asked for again later.
    #[tokio::test]
    async fn an_old_copy_is_shown_when_the_network_fails() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("images").join("s");
        let gone = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            ServerUrl::parse(&format!("http://{}", l.local_addr().unwrap())).unwrap()
        };
        let (refuses, _) = stub(answer("404 Not Found", "text/plain", b"no")).await;
        let (down, _) = stub(answer("502 Bad Gateway", "text/plain", b"no")).await;
        for (server, shown) in [(&gone, true), (&down, true), (&refuses, false)] {
            let url = server.avatar_user("alice", Some(AVATAR_PX));
            let png = disk_paths(&dir, &url)[1].clone();
            write_cache_entry(&png, &png_bytes(4, 4)).unwrap();
            age(&png, UNVERSIONED_MAX_AGE + Duration::from_secs(60));
            let r = fetch_url(&client(server), &dir, &url, false).await;
            assert!(r.write.is_none());
            assert_eq!(
                matches!(r.fetched, Ok(Fetched::Old(_))),
                shown,
                "{server:?}"
            );
            if !shown {
                continue;
            }
            let mut images = Images::new(None);
            let sid = ServerId("s".into());
            images.finish(&sid, 0, url.clone(), r.fetched.clone());
            let handle = images.get(&sid, &url).unwrap().handle.id();
            assert!(!images.has_wanted());
            let key = images.state(&url);
            images.retry_failed(&sid);
            assert_ne!(images.state(&url), key);
            assert_eq!(images.get(&sid, &url).unwrap().handle.id(), handle);
            assert_eq!(images.take_wanted(|_| true).len(), 1);
            images.finish(&sid, 0, url.clone(), r.fetched);
            assert_eq!(images.get(&sid, &url).unwrap().handle.id(), handle);
            assert!(!images.has_wanted(), "the old copy again: the pause grows");
        }
    }

    /// The picture of an encrypted file leaves nothing on the disk, small or full.
    #[tokio::test]
    async fn an_encrypted_picture_is_not_written() {
        use rocketchat::e2e::{FileKey, Sha256Hasher};
        let plain = png_bytes(1600, 1200);
        let key = FileKey::generate();
        let mut sealed = plain.clone();
        key.apply(&mut sealed);
        let mut hash = Sha256Hasher::new();
        hash.update(&plain);
        let (server, _) = stub(answer("200 OK", "application/octet-stream", &sealed)).await;
        let mut a = rocketchat::models::MessageAttachment {
            image_url: Some("/file-upload/f/a".into()),
            encryption: serde_json::to_value(key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": hash.finish_hex()})),
            ..Default::default()
        };
        crate::e2e::files::mark_attachment(&mut a, &server, "r", "m-disk", 0);
        let url = a.image_url.unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (full, width) in [(false, 720), (true, 1600)] {
            let r = fetch_url(&client(&server), dir.path(), &url, full).await;
            assert!(matches!(&r.fetched, Ok(Fetched::Image(l)) if l.width == width));
            assert!(r.write.is_none());
        }
        assert!(files(dir.path()).is_empty());
    }

    /// Review: untrusted image URLs (message content) used to share the
    /// server's slots, so a dozen slow foreign hosts starved every avatar.
    #[test]
    fn foreign_urls_never_take_the_servers_slots() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let own = |r: &ImageRequest| r.url.starts_with("http://srv/avatar/");
        for i in 0..50 {
            images.get(&sid, &format!("http://evil{i}/x.png"));
        }
        let first = images.take_wanted(own);
        assert_eq!(first.len(), MAX_FOREIGN_FETCHES_PER_SERVER);
        assert!(images.take_wanted(own).is_empty());
        for i in 0..20 {
            images.get(&sid, &format!("http://srv/avatar/u{i}"));
        }
        let avatars = images.take_wanted(own);
        assert_eq!(avatars.len(), MAX_FETCHES_PER_SERVER);
        assert!(avatars.iter().all(own));
    }

    /// Review: a result of a purged generation removed the in-flight marker
    /// of the newer fetch of the same URL (duplicate downloads, slots
    /// undercounted). Failures change nothing a view shows.
    #[test]
    fn stale_results_keep_newer_fetches_in_flight() {
        let mut images = Images::new(None);
        let sid = ServerId("s".into());
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let url = "http://localhost:3000/avatar/bob?size=64".to_owned();
        images.get(&sid, &url);
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        images.purge_server(&sid, &server);
        images.get(&sid, &url);
        assert_eq!(images.take_wanted(|_| true).len(), 1);
        assert!(!images.finish(&sid, 0, url.clone(), Err("old".into())));
        images.get(&sid, &url);
        assert!(images.take_wanted(|_| true).is_empty(), "still in flight");
        let face = images.face_state(&url);
        assert!(images.finish(&sid, 1, url.clone(), Err("x".into())));
        assert_eq!(images.face_state(&url), face, "a failure alone");
        images.get(&sid, &url);
        assert!(images.take_wanted(|_| true).is_empty(), "backing off");
    }

    /// Review: a host that sends headers and then one byte at a time held a
    /// fetch (and its slot) forever; the read timeout resets on every byte.
    #[tokio::test]
    async fn trickling_host_hits_the_deadline() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 1000000\r\n\r\n",
                        )
                        .await;
                    for _ in 0..1000 {
                        if sock.write_all(b"x").await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                });
            }
        });
        let server = ServerUrl::parse(&format!("http://{addr}")).unwrap();
        let tls = crate::session::tls_for(&[]).unwrap();
        let rest = RestClient::new(server, &tls).unwrap();
        let started = Instant::now();
        let r = download(
            &rest,
            &format!("http://{addr}/elsewhere/x.png"),
            Duration::from_millis(600),
        )
        .await;
        assert!(r.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// Phase 13: a long session with many large attachments, SVG avatars
    /// and failing URLs stays within the memory budget and the set bounds.
    #[test]
    fn long_sessions_stay_bounded() {
        let mut images = Images::new(None);
        images.set_working_set(20_000);
        let sid = ServerId("s".into());
        let tiny = img(1);
        // 1600x1600 RGBA claims ~10 MB each (synthetic: the handle is tiny).
        for i in 0..200 {
            images.begin_pass();
            let big = Loaded {
                handle: tiny.handle.clone(),
                width: IMAGE_MAX_PX,
                height: IMAGE_MAX_PX,
            };
            assert!(images.finish(&sid, 0, format!("http://h/big{i}"), Ok(Fetched::Image(big))));
            assert!(images.memory_bytes() <= MEMORY_BUDGET);
        }
        assert!(images.len() < 30, "{}", images.len());
        // The newest images are the ones kept.
        assert!(images.contains("http://h/big199"));
        assert!(!images.contains("http://h/big0"));
        for i in 0..MAX_INITIALS + 10 {
            images.finish(&sid, 0, format!("http://h/svg{i}"), Ok(Fetched::Initials));
        }
        for i in 0..MAX_FAILED * 3 {
            images.begin_pass();
            images.finish(&sid, 0, format!("http://h/bad{i}"), Err("x".into()));
        }
        let (initials, failed) = images.side_sets();
        assert!(initials <= MAX_INITIALS, "{initials}");
        assert!(failed <= MAX_FAILED, "{failed}");
        // The latest decisions survive the bound.
        assert!(images.shows_initials(&format!("http://h/svg{}", MAX_INITIALS + 9)));
    }

    /// Phase 13: the disk cache is trimmed oldest first down to 90% of the
    /// cap; stale temporary files go too.
    #[test]
    fn disk_cache_is_trimmed_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("images");
        let now = SystemTime::now();
        let mut paths = Vec::new();
        for (server, n) in [("a", 30u64), ("b", 30)] {
            for i in 0..n {
                let p = root.join(server).join(format!("{i:03}.png"));
                write_private_entry(&p, &[0u8; 1024]);
                // a/000 is the oldest, b/029 the newest.
                let age = Duration::from_secs(if server == "a" { 10_000 } else { 5_000 } - i * 10);
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(now - age)
                    .unwrap();
                paths.push(p);
            }
        }
        let tmp = root.join("a").join("x.tmp123-4");
        write_private_entry(&tmp, b"partial");
        std::fs::File::options()
            .write(true)
            .open(&tmp)
            .unwrap()
            .set_modified(now - Duration::from_secs(7200))
            .unwrap();
        // Under the cap: nothing but the stale temporary file goes.
        assert_eq!(trim_disk(&root, 100 * 1024), 60 * 1024);
        assert!(!tmp.exists());
        // Cap 40 KiB: down to 36 KiB, the oldest 24 files removed.
        let left = trim_disk(&root, 40 * 1024);
        assert_eq!(left, 36 * 1024);
        let gone: Vec<bool> = paths.iter().map(|p| !p.exists()).collect();
        assert!(gone[..24].iter().all(|g| *g), "oldest removed");
        assert!(gone[24..].iter().all(|g| !*g), "newest kept");
        // The cap setting: lowering it asks for a trim.
        assert!(!set_disk_cap_mb(
            rustket_core::config::DEFAULT_IMAGE_CACHE_MB
        ));
        assert!(set_disk_cap_mb(100));
        assert_eq!(disk_cap(), 100 * MB);
        assert!(!set_disk_cap_mb(
            rustket_core::config::DEFAULT_IMAGE_CACHE_MB
        ));
        assert_eq!(disk_cap(), DEFAULT_DISK_CAP);
    }

    fn write_private_entry(p: &Path, bytes: &[u8]) {
        private_dir(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn cache_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("images").join("s").join("x.png");
        write_cache_entry(&f, b"x").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(f.parent().unwrap()), 0o700);
        assert_eq!(mode(f.parent().unwrap().parent().unwrap()), 0o700);
        assert_eq!(mode(&f), 0o600);
        assert!(read_fresh(&f, true).is_some());
    }
}
