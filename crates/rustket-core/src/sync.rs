//! REST-based synchronisation: initial load, delta sync after reconnects and
//! per-room message sync. The results are plain data applied with
//! [`Workspace::apply_initial`](crate::Workspace::apply_initial),
//! [`Workspace::apply_delta`](crate::Workspace::apply_delta) and
//! [`Workspace::apply_room_sync`](crate::Workspace::apply_room_sync).
//!
//! # How `since` is chosen
//!
//! `updatedSince` is compared with server-side `_updatedAt` / `_deletedAt`, so the
//! client's clock must not be used directly: a client clock running ahead of the
//! server would skip changes. Each sync therefore computes the next `since` from
//! **server timestamps** it received — the newest `_updatedAt`/`_deletedAt` among
//! subscriptions and rooms — minus [`SAFETY_MARGIN`] to cover writes that were in
//! flight while the lists were read. When a response carries no timestamps (no
//! changes) the previous `since` is kept. Only when nothing is known at all (an
//! empty account on the first load) the local start time minus
//! [`CLOCK_SKEW_MARGIN`] is used. Re-applying an already known change is harmless
//! because every apply method is idempotent.
//!
//! Permissions and custom emoji are asked from a `since` of their own
//! ([`SyncSince`]), which only their own success moves.
//!
//! # Optional parts
//!
//! Subscriptions and rooms (at the start also `/me`, unless the user is known
//! and it is only rate limited) are essential: without them a sync fails. Every other part may fail, or still be missing
//! [`OPTIONAL_WAIT`] after the essential ones and the room syncs are in: it
//! is `None`, replaces nothing and is owed ([`Owed`]).

use rocketchat::models::{
    CustomEmoji, CustomUserStatus, Message, Permission, Presence, Removed, Role, Room, ServerInfo,
    Setting, Subscription, UpdatedSince, User, UserStatus, UserSummary,
};
use rocketchat::{RcDate, RestClient};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

pub mod driver;
pub mod owed;
#[cfg(test)]
mod parts_tests;

pub use driver::{After, Fetch, SyncDriver};
pub use owed::{Owed, OwedDriver, OwedRetry, Parts, SyncSince};

/// Subtracted from the newest server timestamp seen.
pub const SAFETY_MARGIN: chrono::Duration = chrono::Duration::seconds(30);
/// Subtracted from the local clock when no server timestamp is available.
pub const CLOCK_SKEW_MARGIN: chrono::Duration = chrono::Duration::minutes(10);

/// How long a sync waits for its optional parts once everything else is in.
pub const OPTIONAL_WAIT: Duration = Duration::from_secs(5);

/// How long a full load whose settings failed or were late waits for the few
/// encryption goes by, asked apart.
const E2E_SETTINGS_WAIT: Duration = Duration::from_secs(3);

/// How long owed parts asked alone wait for one another once one is in: more
/// than `settings_public_all` takes to give up its first request.
const OWED_WAIT: Duration = Duration::from_secs(20);

/// A non-essential request that failed, or was late, during a sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncWarning {
    /// Endpoint or data set, e.g. `permissions.listAll`.
    pub what: &'static str,
    pub error: String,
}

/// `None` for a part that did not arrive: what was known stays.
#[derive(Debug, Clone, Default)]
pub struct InitialData {
    /// The default, and not applied, while `owed` names [`Parts::ME`].
    pub me: User,
    pub server_info: Option<ServerInfo>,
    pub settings: Option<Vec<Setting>>,
    /// Without `settings`: the settings encryption goes by, asked apart;
    /// empty when those failed too.
    pub e2e_settings: Vec<Setting>,
    pub permissions: Option<Vec<Permission>>,
    pub roles: Option<Vec<Role>>,
    pub subscriptions: Vec<Subscription>,
    pub rooms: Vec<Room>,
    pub custom_emoji: Option<Vec<CustomEmoji>>,
    pub custom_statuses: Option<Vec<CustomUserStatus>>,
    /// Everyone who is not offline, and the DM partners the server left out
    /// as offline.
    pub presence: Vec<UserSummary>,
    /// As [`DeltaData::presence_full`].
    pub presence_full: bool,
    /// `since` for the next [`delta_sync`] (always set by this module).
    pub next_since: Option<RcDate>,
    /// When the requests were sent (set by this module). Realtime events after
    /// this instant win over the snapshot; `None`: after the previous snapshot.
    pub started_at: Option<std::time::Instant>,
    pub warnings: Vec<SyncWarning>,
    pub owed: Owed,
}

/// A delta, or the owed parts alone ([`fetch_owed`]). `None` for a part that
/// did not arrive or was not asked.
#[derive(Debug, Clone, Default)]
pub struct DeltaData {
    pub me: Option<User>,
    /// Asked only when owed.
    pub server_info: Option<ServerInfo>,
    pub subscriptions: UpdatedSince<Subscription>,
    pub rooms: UpdatedSince<Room>,
    pub permissions: Option<UpdatedSince<Permission>>,
    /// `permissions` was asked without a `since`: it is the whole table.
    pub permissions_full: bool,
    pub custom_emoji: Option<UpdatedSince<CustomEmoji>>,
    /// `custom_emoji` was asked without a `since`: it is the whole table.
    pub custom_emoji_full: bool,
    /// All public settings (there is no delta endpoint).
    pub settings: Option<Vec<Setting>>,
    pub roles: Option<Vec<Role>>,
    pub custom_statuses: Option<Vec<CustomUserStatus>>,
    pub presence: Vec<UserSummary>,
    /// `presence` is complete (`users.presence` answered with `full: true`, which
    /// it does for a `from` older than 10 minutes): it lists every user who is not
    /// offline, so everyone missing from it is offline.
    pub presence_full: bool,
    /// The DM partners in `presence` when only theirs was asked and a request
    /// failed: the others are still owed ([`Owed::partners_only`]).
    pub partners_answered: Vec<String>,
    /// `since` for the next [`delta_sync`] (always set by [`delta_sync`],
    /// `None` from [`fetch_owed`]).
    pub next_since: Option<RcDate>,
    /// `since` for the next request of permissions and custom emoji, for
    /// those of the two that arrived (always set by this module).
    pub parts_since: Option<RcDate>,
    /// When the requests were sent (set by this module). Realtime events after
    /// this instant win over the snapshot; `None`: after the previous snapshot.
    pub started_at: Option<std::time::Instant>,
    pub warnings: Vec<SyncWarning>,
    pub owed: Owed,
}

#[derive(Debug, Clone, Default)]
pub struct RoomSync {
    pub rid: String,
    pub updated: Vec<Message>,
    /// Ids of deleted messages.
    pub deleted: Vec<String>,
    /// Entries that failed to parse; when non-zero the timeline should be reloaded.
    pub dropped: usize,
    /// Entries kept out by the client's bounds: they reset nothing.
    pub refused: usize,
    /// The newest `_updatedAt` of every entry the server sent, refused and
    /// dropped ones included: the catch-up time passes them.
    pub raw_newest_updated: Option<RcDate>,
}

fn max_date(a: Option<RcDate>, b: Option<RcDate>) -> Option<RcDate> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if x > y { x } else { y }),
        (x, None) => x,
        (None, y) => y,
    }
}

fn newest_server_ts(
    subs: &UpdatedSince<Subscription>,
    rooms: &UpdatedSince<Room>,
) -> Option<RcDate> {
    let mut m = None;
    for s in &subs.update {
        m = max_date(m, s.updated_at);
    }
    for r in &rooms.update {
        m = max_date(m, r.updated_at);
    }
    for r in subs.remove.iter().chain(rooms.remove.iter()) {
        m = max_date(m, r.deleted_at);
    }
    // Refused and unparsable entries too: they would be fetched again on
    // every delta otherwise.
    m = max_date(m, subs.raw_newest_updated);
    max_date(m, rooms.raw_newest_updated)
}

/// `d - margin`, or `d` itself where that leaves chrono's range.
fn minus(d: RcDate, margin: chrono::Duration) -> RcDate {
    d.0.checked_sub_signed(margin).map_or(d, RcDate)
}

fn next_since(
    previous: Option<RcDate>,
    subs: &UpdatedSince<Subscription>,
    rooms: &UpdatedSince<Room>,
    local_start: RcDate,
) -> RcDate {
    match (newest_server_ts(subs, rooms), previous) {
        (Some(n), prev) => {
            let candidate = minus(n, SAFETY_MARGIN);
            // Never move backwards past a previous since.
            match prev {
                Some(p) if p > candidate => p,
                _ => candidate,
            }
        }
        (None, Some(p)) => p,
        (None, None) => minus(local_start, CLOCK_SKEW_MARGIN),
    }
}

/// The optional parts of one sync: what failed, and until when to wait.
struct Optional {
    /// The moment the parts still missing are given up, once it is known.
    until: watch::Sender<Option<Instant>>,
    warnings: Vec<SyncWarning>,
    owed: Owed,
}

impl Optional {
    fn new() -> Self {
        Self {
            until: watch::channel(None).0,
            warnings: Vec::new(),
            owed: Owed::default(),
        }
    }

    /// What arrived of `part`; a failure is noted.
    fn take<T>(&mut self, part: Parts, what: &'static str, r: rocketchat::Result<T>) -> Option<T> {
        r.inspect_err(|e| {
            tracing::warn!(what, error = %e, "sync: non-essential request failed");
            self.warnings.push(SyncWarning {
                what,
                error: e.to_string(),
            });
            self.owed.note(part, e);
        })
        .ok()
    }
}

/// `request`, given up at the moment `until` names.
async fn in_time<T>(
    until: &watch::Sender<Option<Instant>>,
    request: impl Future<Output = rocketchat::Result<T>>,
) -> rocketchat::Result<T> {
    let late = async {
        let mut until = until.subscribe();
        let at = until.wait_for(Option::is_some).await.map(|at| *at);
        match at {
            Ok(Some(at)) => tokio::time::sleep_until(at).await,
            _ => std::future::pending().await,
        }
    };
    tokio::select! {
        biased;
        r = request => r,
        () = late => Err(rocketchat::Error::Timeout("optional part of a sync")),
    }
}

/// The essential part of a sync is over: the optional ones get `wait` more,
/// or nothing when it failed.
fn essential_over(until: &watch::Sender<Option<Instant>>, ok: bool, wait: Duration) {
    let now = Instant::now();
    until.send_replace(Some(if ok { now + wait } else { now }));
}

/// `request` when `asked`, else `None`; given up at the moment `until`
/// names. With `rest`, the first success names it: that much later.
async fn asked<T>(
    asked: bool,
    until: &watch::Sender<Option<Instant>>,
    rest: Option<Duration>,
    request: impl Future<Output = rocketchat::Result<T>>,
) -> Option<rocketchat::Result<T>> {
    if !asked {
        return None;
    }
    let answer = in_time(until, request).await;
    if let (Some(rest), Ok(_)) = (rest, &answer) {
        first_is_in(until, rest);
    }
    Some(answer)
}

/// A part asked alone arrived: the first one names the moment, `rest` later.
fn first_is_in(until: &watch::Sender<Option<Instant>>, rest: Duration) {
    until.send_if_modified(|at| {
        let first = at.is_none();
        at.get_or_insert_with(|| Instant::now() + rest);
        first
    });
}

/// DM partners' user ids (from `uids`, or derived from the rid of 1:1 DMs).
pub fn dm_partner_ids<'a>(
    me: &str,
    subs: impl IntoIterator<Item = &'a Subscription>,
    rooms: impl IntoIterator<Item = &'a Room>,
) -> Vec<String> {
    use std::collections::{BTreeSet, HashMap};
    let rooms: HashMap<&str, &Room> = rooms.into_iter().map(|r| (r.id.as_str(), r)).collect();
    let mut out = BTreeSet::new();
    for s in subs
        .into_iter()
        .filter(|s| s.t == rocketchat::models::RoomType::Direct)
    {
        if let Some(uids) = rooms.get(s.rid.as_str()).and_then(|r| r.uids.as_ref()) {
            out.extend(uids.iter().filter(|u| *u != me).cloned());
        } else if !me.is_empty() && s.rid.len() == me.len() * 2 && s.rid.contains(me) {
            let other = s.rid.replacen(me, "", 1);
            if !other.is_empty() && other != me {
                out.insert(other);
            }
        }
    }
    out.into_iter().collect()
}

/// `users.presence` leaves out offline users (like the web client's
/// `presence.ts`, a `requested` user missing from the answer is offline).
fn with_offline_fallback(requested: Vec<String>, mut users: Vec<UserSummary>) -> Vec<UserSummary> {
    let listed: std::collections::HashSet<String> = users.iter().map(|u| u.id.clone()).collect();
    users.extend(
        requested
            .into_iter()
            .filter(|id| !listed.contains(id))
            .map(|id| UserSummary {
                id,
                status: Some(UserStatus::Offline),
                ..Default::default()
            }),
    );
    users
}

/// A presence, and why it is not all of it.
type PresenceAnswer = (Presence, Option<rocketchat::Error>);

/// The presence of `partners`, asked in chunks (a short query string), until
/// one fails or the moment `until` names: what was answered before is kept.
async fn partner_presence(
    rest: &RestClient,
    partners: &[String],
    until: &watch::Sender<Option<Instant>>,
) -> rocketchat::Result<PresenceAnswer> {
    let mut users = Vec::new();
    let mut failed = None;
    for chunk in partners.chunks(100) {
        let ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
        match in_time(until, rest.users_presence(None, &ids)).await {
            Ok(there) => users.extend(with_offline_fallback(chunk.to_vec(), there.users)),
            Err(e) if users.is_empty() => return Err(e),
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    Ok((Presence { users, full: false }, failed))
}

/// Everything a freshly logged-in workspace needs. `me`, `subscriptions.get` and
/// `rooms.get` are essential (their failure fails the load, also a `me` refused
/// past the element cap: `RestClient::me`); everything else is fetched
/// concurrently, and what fails or is late ([`OPTIONAL_WAIT`]) is owed.
pub async fn initial_load(rest: &RestClient) -> rocketchat::Result<InitialData> {
    initial_load_over(rest, None).await
}

/// [`initial_load`] into a workspace that knows the user `known`
/// ([`Workspace::user_id`](crate::Workspace::user_id)). When that is the user
/// signed in, a `me` refused for asking too often is owed and fails nothing.
pub async fn initial_load_over(
    rest: &RestClient,
    known: Option<&str>,
) -> rocketchat::Result<InitialData> {
    initial_load_within(rest, known, OPTIONAL_WAIT).await
}

async fn initial_load_within(
    rest: &RestClient,
    known: Option<&str>,
    wait: Duration,
) -> rocketchat::Result<InitialData> {
    let known = known.filter(|id| rest.user_id().as_deref() == Some(*id));
    let started_at = Some(std::time::Instant::now());
    let local_start = RcDate::now();
    let mut opt = Optional::new();
    let until = &opt.until;
    let essential = async {
        let (me, subs, rooms) = tokio::join!(
            rest.me(),
            rest.subscriptions_get(None),
            rest.rooms_get(None)
        );
        let me = match me {
            Err(e @ rocketchat::Error::RateLimited { .. }) if known.is_some() => Ok(Err(e)),
            me => me.map(Ok),
        };
        let ok = me.is_ok() && subs.is_ok() && rooms.is_ok();
        essential_over(until, ok, wait);
        Ok::<_, rocketchat::Error>((me?, subs?, rooms?))
    };
    let (essential, info, settings, perms, roles, emoji, statuses, presence) = tokio::join!(
        essential,
        in_time(until, rest.info()),
        in_time(until, rest.settings_public_all()),
        in_time(until, rest.permissions_list_all(None)),
        in_time(until, rest.roles_list()),
        in_time(until, rest.emoji_custom_list(None)),
        in_time(until, rest.custom_user_status_list()),
        in_time(until, rest.users_presence(None, &[])),
    );
    let (me, subs, rooms) = essential?;
    // At least the E2E settings (one small request): until `E2E_Enable` is
    // known, encrypted rooms stay blocked (fail closed) and the app keeps
    // fetching them with backoff.
    let e2e_settings = if settings.is_err() {
        let some = rest.settings_public_by_ids(&crate::e2e::E2E_SETTING_IDS);
        match tokio::time::timeout(E2E_SETTINGS_WAIT, some).await {
            Ok(Ok(some)) => some,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "E2E settings not available");
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };
    if subs.dropped + rooms.dropped > 0 {
        tracing::warn!(
            subscriptions = subs.dropped,
            rooms = rooms.dropped,
            "initial load: skipped unparsable entries"
        );
    }
    if subs.refused + rooms.refused > 0 {
        tracing::debug!(
            subscriptions = subs.refused,
            rooms = rooms.refused,
            "initial load: refused entries over the client's bounds"
        );
    }
    let me = opt.take(Parts::ME, "me", me);
    let my_id = me.as_ref().map(|me| me.id.as_str()).or(known);
    let server_info = opt.take(Parts::SERVER_INFO, "info", info);
    let settings = opt.take(Parts::SETTINGS, "settings.public", settings);
    let permissions = opt.take(Parts::PERMISSIONS, "permissions.listAll", perms);
    let roles = opt.take(Parts::ROLES, "roles.list", roles);
    let custom_emoji = opt.take(Parts::CUSTOM_EMOJI, "emoji-custom.list", emoji);
    let custom_statuses = opt.take(Parts::CUSTOM_STATUSES, "custom-user-status.list", statuses);
    opt.owed.partners_only = presence.is_err();
    let presence = opt.take(Parts::PRESENCE, "users.presence", presence);
    let (presence, presence_full) = match presence {
        Some(p) if p.full => {
            let partners = dm_partner_ids(my_id.unwrap_or_default(), &subs.update, &rooms.update);
            (with_offline_fallback(partners, p.users), true)
        }
        Some(p) => (p.users, false),
        None => (Vec::new(), false),
    };

    let next = next_since(None, &subs, &rooms, local_start);
    Ok(InitialData {
        me: me.unwrap_or_default(),
        server_info,
        settings,
        e2e_settings,
        permissions: permissions.map(|p| p.update),
        roles,
        subscriptions: subs.update,
        rooms: rooms.update,
        custom_emoji: custom_emoji.map(|e| e.update),
        custom_statuses,
        presence,
        presence_full,
        next_since: Some(next),
        started_at,
        warnings: opt.warnings,
        owed: opt.owed,
    })
}

/// Changes since `since`: [`SyncSince::of`] the workspace, or one time for
/// everything ([`InitialData::next_since`] or the previous
/// [`DeltaData::next_since`]). Subscriptions and rooms are essential; what
/// else fails or is late ([`OPTIONAL_WAIT`]) is owed.
pub async fn delta_sync(
    rest: &RestClient,
    since: impl Into<SyncSince>,
) -> rocketchat::Result<DeltaData> {
    delta_beside(rest, since.into(), OPTIONAL_WAIT, std::future::ready(()))
        .await
        .0
}

/// [`delta_sync`] with `beside`, asked at the same time and waited for like
/// the essential parts.
async fn delta_beside<T>(
    rest: &RestClient,
    from: SyncSince,
    wait: Duration,
    beside: impl Future<Output = T>,
) -> (rocketchat::Result<DeltaData>, T) {
    let started_at = Some(std::time::Instant::now());
    let local_start = RcDate::now();
    let since = from.since;
    let opt = Optional::new();
    let until = &opt.until;
    let essential = async {
        let (subs, rooms, beside) = tokio::join!(
            rest.subscriptions_get(Some(since)),
            rest.rooms_get(Some(since)),
            beside,
        );
        essential_over(until, subs.is_ok() && rooms.is_ok(), wait);
        (subs, rooms, beside)
    };
    let parts = Parts::ME
        | Parts::SETTINGS
        | Parts::PERMISSIONS
        | Parts::ROLES
        | Parts::CUSTOM_EMOJI
        | Parts::CUSTOM_STATUSES
        | Parts::PRESENCE
        | from.owed;
    let ((subs, rooms, beside), answers) =
        tokio::join!(essential, optional_parts(rest, &from, parts, until, None));
    let essential = subs.and_then(|subs| rooms.map(|rooms| (subs, rooms)));
    let delta = essential.map(|(subs, rooms)| {
        let next = next_since(Some(since), &subs, &rooms, local_start);
        DeltaData {
            subscriptions: subs,
            rooms,
            next_since: Some(next),
            parts_since: Some(next),
            started_at,
            ..answers.into_data(&from, opt)
        }
    });
    (delta, beside)
}

/// The parts `from` names as owed, alone. Apply it with
/// [`Workspace::apply_owed`](crate::Workspace::apply_owed), unless a sync
/// started since ([`OwedDriver::is_current`]). Once one part is in, one
/// that hangs holds it no longer than `OWED_WAIT`.
pub async fn fetch_owed(rest: &RestClient, from: SyncSince) -> DeltaData {
    fetch_owed_within(rest, from, OWED_WAIT).await
}

async fn fetch_owed_within(rest: &RestClient, from: SyncSince, wait: Duration) -> DeltaData {
    let started_at = Some(std::time::Instant::now());
    let opt = Optional::new();
    let answers = optional_parts(rest, &from, from.owed, &opt.until, Some(wait)).await;
    DeltaData {
        // A server time no later than this request: that of the last sync.
        parts_since: Some(from.since),
        started_at,
        ..answers.into_data(&from, opt)
    }
}

/// The answers of the optional parts asked, `None` for the others.
struct Answers {
    me: Option<rocketchat::Result<User>>,
    info: Option<rocketchat::Result<ServerInfo>>,
    settings: Option<rocketchat::Result<Vec<Setting>>>,
    permissions: Option<rocketchat::Result<UpdatedSince<Permission>>>,
    roles: Option<rocketchat::Result<Vec<Role>>>,
    emoji: Option<rocketchat::Result<UpdatedSince<CustomEmoji>>>,
    statuses: Option<rocketchat::Result<Vec<CustomUserStatus>>>,
    presence: Option<rocketchat::Result<PresenceAnswer>>,
}

/// Asks `parts`; `until` and `wait` as in [`asked`].
async fn optional_parts(
    rest: &RestClient,
    from: &SyncSince,
    parts: Parts,
    until: &watch::Sender<Option<Instant>>,
    wait: Option<Duration>,
) -> Answers {
    let has = |p| parts.contains(p);
    // A presence that was missed: everyone's, not only the changes, or the
    // partners' alone ([`Owed::partners_only`]).
    let presence = async {
        let Some(partners) = &from.partners else {
            let missed = from.owed.contains(Parts::PRESENCE);
            let everyone = rest.users_presence((!missed).then_some(from.since), &[]);
            let answer = asked(has(Parts::PRESENCE), until, wait, everyone).await;
            return answer.map(|r| r.map(|p| (p, None)));
        };
        if !has(Parts::PRESENCE) {
            return None;
        }
        // It looks at `until` itself, to keep what it has by then.
        let answer = partner_presence(rest, partners, until).await;
        if let (Some(wait), Ok(_)) = (wait, &answer) {
            first_is_in(until, wait);
        }
        Some(answer)
    };
    let (me, info, settings, permissions, roles, emoji, statuses, presence) = tokio::join!(
        asked(has(Parts::ME), until, wait, rest.me()),
        asked(has(Parts::SERVER_INFO), until, wait, rest.info()),
        asked(
            has(Parts::SETTINGS),
            until,
            wait,
            rest.settings_public_all()
        ),
        asked(
            has(Parts::PERMISSIONS),
            until,
            wait,
            rest.permissions_list_all(from.permissions)
        ),
        asked(has(Parts::ROLES), until, wait, rest.roles_list()),
        asked(
            has(Parts::CUSTOM_EMOJI),
            until,
            wait,
            rest.emoji_custom_list(from.custom_emoji)
        ),
        asked(
            has(Parts::CUSTOM_STATUSES),
            until,
            wait,
            rest.custom_user_status_list()
        ),
        presence,
    );
    Answers {
        me,
        info,
        settings,
        permissions,
        roles,
        emoji,
        statuses,
        presence,
    }
}

impl Answers {
    /// What arrived, with what is owed; the rest at its default.
    fn into_data(self, from: &SyncSince, mut opt: Optional) -> DeltaData {
        let me = self.me.and_then(|r| opt.take(Parts::ME, "me", r));
        let server_info = self
            .info
            .and_then(|r| opt.take(Parts::SERVER_INFO, "info", r));
        let settings = self
            .settings
            .and_then(|r| opt.take(Parts::SETTINGS, "settings.public", r));
        let permissions = self
            .permissions
            .and_then(|r| opt.take(Parts::PERMISSIONS, "permissions.listAll", r));
        let roles = self
            .roles
            .and_then(|r| opt.take(Parts::ROLES, "roles.list", r));
        let custom_emoji = self
            .emoji
            .and_then(|r| opt.take(Parts::CUSTOM_EMOJI, "emoji-custom.list", r));
        let custom_statuses = self
            .statuses
            .and_then(|r| opt.take(Parts::CUSTOM_STATUSES, "custom-user-status.list", r));
        // What was asked was the whole list, or the partners already.
        opt.owed.partners_only =
            from.owed.contains(Parts::PRESENCE) && matches!(self.presence, Some(Err(_)));
        let mut partners_answered = Vec::new();
        let (presence, presence_full) = self
            .presence
            .and_then(|r| opt.take(Parts::PRESENCE, "users.presence", r))
            .map(|(p, failed)| {
                if let Some(e) = failed {
                    partners_answered = p.users.iter().map(|u| u.id.clone()).collect();
                    opt.owed.partners_only = true;
                    opt.take::<()>(Parts::PRESENCE, "users.presence", Err(e));
                }
                (p.users, p.full)
            })
            .unwrap_or_default();
        DeltaData {
            me,
            server_info,
            permissions,
            permissions_full: from.permissions.is_none(),
            custom_emoji,
            custom_emoji_full: from.custom_emoji.is_none(),
            settings,
            roles,
            custom_statuses,
            presence,
            presence_full,
            partners_answered,
            warnings: opt.warnings,
            owed: opt.owed,
            ..DeltaData::default()
        }
    }
}

/// Messages of a room changed or deleted since `last_update` (use
/// `Timeline::last_updated_at`, a server timestamp). [`SAFETY_MARGIN`] is
/// subtracted: the server compares exclusively, several messages can share a
/// millisecond, and a message is stamped before it is broadcast (URL previews
/// can delay the broadcast by seconds), so a newer one may arrive first.
pub async fn sync_room(
    rest: &RestClient,
    rid: &str,
    last_update: RcDate,
) -> rocketchat::Result<RoomSync> {
    let r = rest
        .chat_sync_messages(rid, minus(last_update, SAFETY_MARGIN))
        .await?;
    if r.dropped > 0 {
        tracing::warn!(
            rid,
            dropped = r.dropped,
            "room sync: skipped unparsable entries"
        );
    }
    Ok(RoomSync {
        rid: rid.to_owned(),
        updated: r.updated,
        deleted: r.deleted.into_iter().map(|d: Removed| d.id).collect(),
        dropped: r.dropped,
        refused: r.refused,
        raw_newest_updated: r.raw_newest_updated,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::test_util::{fixture, sub, ts};
    use rocketchat::models::RoomType;

    fn sub_at(rid: &str, ms: i64) -> Subscription {
        let mut s = sub(rid, rid, RoomType::Channel);
        s.updated_at = Some(ts(ms));
        s
    }

    fn room_at(rid: &str, ms: i64) -> Room {
        let mut r = crate::test_util::room(rid, rid, RoomType::Channel);
        r.updated_at = Some(ts(ms));
        r
    }

    fn removed_at(id: &str, ms: i64) -> Removed {
        Removed {
            id: id.into(),
            rid: None,
            deleted_at: Some(ts(ms)),
        }
    }

    #[test]
    fn since_is_newest_server_timestamp_minus_margin() {
        let margin = SAFETY_MARGIN.num_milliseconds();
        let local = ts(10_000_000_000);
        let mut subs = UpdatedSince::<Subscription> {
            update: vec![sub_at("a", 5_000_000), sub_at("b", 3_000_000)],
            ..Default::default()
        };
        let mut rooms = UpdatedSince::<Room> {
            update: vec![room_at("a", 4_000_000), room_at("b", 1_000_000)],
            ..Default::default()
        };
        // Newest in subscriptions.
        assert_eq!(
            next_since(None, &subs, &rooms, local),
            ts(5_000_000 - margin)
        );
        // Newest in rooms.
        rooms.update.push(room_at("c", 6_000_000));
        assert_eq!(
            next_since(None, &subs, &rooms, local),
            ts(6_000_000 - margin)
        );
        // Newest in a room removal.
        rooms.remove = vec![removed_at("x", 2_000_000), removed_at("y", 7_000_000)];
        assert_eq!(
            next_since(None, &subs, &rooms, local),
            ts(7_000_000 - margin)
        );
        // Newest in a subscription removal.
        subs.remove = vec![removed_at("s", 8_000_000), removed_at("t", 100)];
        assert_eq!(
            next_since(None, &subs, &rooms, local),
            ts(8_000_000 - margin)
        );
        // Never goes backwards.
        assert_eq!(
            next_since(Some(ts(9_000_000)), &subs, &rooms, local),
            ts(9_000_000)
        );
        assert_eq!(
            next_since(Some(ts(100)), &subs, &rooms, local),
            ts(8_000_000 - margin)
        );
    }

    /// Entries the client refused or could not parse still move the catch-up
    /// time past them: otherwise every delta would fetch them again.
    #[test]
    fn next_since_advances_past_refused_entries() {
        let margin = SAFETY_MARGIN.num_milliseconds();
        let local = ts(10_000_000_000);
        let subs = UpdatedSince::<Subscription> {
            update: vec![sub_at("a", 1_000_000)],
            dropped: 1,
            raw_newest_updated: Some(ts(3_000_000)),
            ..Default::default()
        };
        let rooms = UpdatedSince::<Room> {
            refused: 1,
            raw_newest_updated: Some(ts(5_000_000)),
            ..Default::default()
        };
        assert_eq!(
            next_since(Some(ts(100)), &subs, &rooms, local),
            ts(5_000_000 - margin)
        );
        let none = UpdatedSince::<Room>::default();
        assert_eq!(
            next_since(None, &subs, &none, local),
            ts(3_000_000 - margin)
        );
    }

    #[test]
    fn margins_do_not_overflow_at_chrono_limits() {
        let min = RcDate(chrono::DateTime::<chrono::Utc>::MIN_UTC);
        assert_eq!(minus(min, SAFETY_MARGIN), min);
        assert_eq!(minus(min, CLOCK_SKEW_MARGIN), min);
        let early = chrono::DateTime::from_timestamp_millis(-8_334_601_228_800_000).unwrap();
        assert_eq!(minus(RcDate(early), SAFETY_MARGIN), RcDate(early));
        let empty = UpdatedSince::default();
        assert_eq!(next_since(None, &empty, &UpdatedSince::default(), min), min);
        assert_eq!(minus(ts(60_000), SAFETY_MARGIN), ts(30_000));
    }

    #[test]
    fn since_from_fixtures() {
        let subs: UpdatedSince<Subscription> =
            serde_json::from_value(fixture("subscriptions_get.json")).unwrap();
        let rooms: UpdatedSince<Room> = serde_json::from_value(fixture("rooms_get.json")).unwrap();
        // Newest `_updatedAt` in the captured fixtures (rooms_get.json).
        let newest = RcDate::parse_iso("2026-11-07T16:07:57.501Z").unwrap();
        // Local clock far in the future must not matter.
        let local = ts(newest.timestamp_millis() + 86_400_000);
        assert_eq!(
            next_since(None, &subs, &rooms, local),
            RcDate(newest.0 - SAFETY_MARGIN)
        );
        // Empty delta keeps the previous since.
        let empty = UpdatedSince::default();
        assert_eq!(
            next_since(Some(ts(5)), &empty, &UpdatedSince::default(), local),
            ts(5)
        );
        // Nothing known: local start minus skew margin.
        assert_eq!(
            next_since(None, &empty, &UpdatedSince::default(), local),
            RcDate(local.0 - CLOCK_SKEW_MARGIN)
        );
    }

    #[test]
    fn missing_presence_means_offline() {
        let listed = UserSummary {
            id: "a".into(),
            status: Some(rocketchat::models::UserStatus::Away),
            ..Default::default()
        };
        let out = with_offline_fallback(vec!["a".into(), "b".into()], vec![listed]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].id, "b");
        assert_eq!(out[1].status, Some(rocketchat::models::UserStatus::Offline));
    }

    #[test]
    fn dm_partners() {
        let me = "AAAAAAAAAAAAAAAAA";
        let other = "BBBBBBBBBBBBBBBBB";
        let mut a = sub(&format!("{other}{me}"), "bob", RoomType::Direct);
        a.t = RoomType::Direct;
        let mut g = sub("groupdm", "x, y", RoomType::Direct);
        g.t = RoomType::Direct;
        let mut room = crate::test_util::room("groupdm", "", RoomType::Direct);
        room.uids = Some(vec![me.into(), "C".into(), "D".into()]);
        let c = sub("chan", "c", RoomType::Channel);
        let ids = dm_partner_ids(me, &[a, g, c], &[room]);
        assert_eq!(ids, vec![other.to_owned(), "C".into(), "D".into()]);
    }
}
