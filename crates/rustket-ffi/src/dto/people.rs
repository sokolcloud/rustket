//! A room's people: what a user's card offers for a member
//! (`UserCard.member`), the member actions (`Room.member_action`), adding
//! people (`Room.invite`) and the room's invite link (`Room.invite_link`).
//! What is offered is decided by the core's rules
//! (`rustket_core::room_admin::available_actions`, `add_users_offered`,
//! `invite_link_offered`) and nothing else.
//!
//! User names here are the host's own (from `Account.find` or a card), each
//! at most 255 bytes, at most [`MAX_INVITES`] a call. The invite link is a
//! capability (who has it may join the room): [`InviteLink`] has no `Debug`
//! that prints it, and neither has a record that carries user names.

use std::fmt;

use rustket_core::Workspace;
use rustket_core::room_admin::{self as core, Role, UserAction};

use crate::error::{ErrorInfo, Refusal};

/// The most user names one `Room.invite` takes.
pub const MAX_INVITES: usize = 50;

/// A room role the card offers to give or take away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RoleAction {
    NotOffered,
    /// Give the role (the member has it not, as the room's roles say).
    Set,
    /// Take the role away (the member has it).
    Remove,
}

/// Muting the member, as offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MuteAction {
    NotOffered,
    /// The member is not muted: mute.
    Mute,
    /// The member is muted: unmute.
    Unmute,
    /// The account does not know whether the member is muted (the room's
    /// list of muted people was too long to keep whole): offer both, as the
    /// desktop does; the server refuses what does not apply.
    Either,
}

/// Ignoring the member (the user no longer sees their messages here).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum IgnoreAction {
    NotOffered,
    Ignore,
    Unignore,
}

/// Blocking the partner of a 1:1 direct room (`UserCard.block`): the
/// partner's messages are collapsed for the user and neither can write to
/// the other there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BlockAction {
    NotOffered,
    /// Not blocked: block (`MemberAction::Block`).
    Block,
    /// Blocked by the user: unblock (`MemberAction::Unblock`).
    Unblock,
}

impl BlockAction {
    /// The card's offer from the core's `block_offer`.
    pub(crate) fn of(offer: Option<bool>) -> Self {
        match offer {
            None => Self::NotOffered,
            Some(false) => Self::Block,
            Some(true) => Self::Unblock,
        }
    }
}

/// Blocking the person of a card wherever it was opened
/// (`UserCard.blocking`, `Account.block_person`), by the core's
/// `person_block`: the state of the user's one-to-one direct room with
/// them, which is the only place the server blocks in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Blocking {
    /// `Unblock` when they are blocked in that room; `Block` when they are
    /// not, or no such room is known and the user may create one;
    /// `NotOffered` for the user themselves and where neither holds.
    pub action: BlockAction,
    /// `Block` also ignores them in the room the card names (`rid`): Ignore
    /// is offered there and they are not ignored yet.
    pub ignores: bool,
}

impl Blocking {
    pub(crate) fn of(ws: &Workspace, rid: Option<&str>, uid: &str, username: &str) -> Self {
        use rustket_core::moderation::{PersonBlock, block_ignores, person_block};
        let action = BlockAction::of(person_block(ws, uid, username).map(|b| match b {
            PersonBlock::Direct { blocked, .. } => blocked,
            PersonBlock::Create => false,
        }));
        Self {
            action,
            ignores: action == BlockAction::Block
                && rid.is_some_and(|rid| block_ignores(ws, rid, uid, username)),
        }
    }
}

/// What `Account.block_person` did about the person's messages in the room
/// it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BlockIgnore {
    /// Nothing: no room was named, Ignore is not offered there, they were
    /// ignored already, or the call was an unblock.
    NotAsked,
    /// They are ignored there now: their messages are collapsed.
    Ignored,
    /// The server refused it (they are no longer in the room, say): their
    /// messages stay as they are. The blocking went on.
    Refused,
}

/// What `Account.block_person` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BlockOutcome {
    pub ignore: BlockIgnore,
    /// `None`: the person is blocked (or unblocked). Else they are ignored in
    /// the room (`ignore` is `Ignored`) and the blocking after it ended with
    /// this error, which reads as an error of the call does:
    /// `ErrorInfo.may_have_happened` says whether the person may be blocked
    /// all the same (a direct room made for it may stay also when it says
    /// `false`). Show from `ignore` what was
    /// done and from `failed` what was not, or is not known.
    pub failed: Option<ErrorInfo>,
}

/// What the user may do to a member of a room now (`UserCard.member`), by
/// the desktop's rule: the role actions with the permission (`set-owner`,
/// `set-moderator`, `set-leader`) once the member's room roles are known;
/// mute with `mute-user` and remove with `remove-user`, never on oneself;
/// ignore in a room the user is in, never oneself. Channels and private
/// groups only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct MemberActions {
    pub owner: RoleAction,
    pub moderator: RoleAction,
    pub leader: RoleAction,
    pub mute: MuteAction,
    /// Remove the member from the room (from the team in a team's main
    /// room).
    pub remove: bool,
    pub ignore: IgnoreAction,
}

/// One action on a member (`Room.member_action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MemberAction {
    SetOwner,
    RemoveOwner,
    SetModerator,
    RemoveModerator,
    SetLeader,
    RemoveLeader,
    Mute,
    Unmute,
    Remove,
    Ignore,
    Unignore,
    /// Block the partner of the direct room of the handle
    /// (`UserCard.block`).
    Block,
    /// Unblock them.
    Unblock,
}

impl MemberAction {
    /// The core's action, or (`Err`) a block (`true`) or an unblock of a
    /// direct room's partner, which the core's member actions do not have.
    pub(crate) fn split(self) -> Result<UserAction, bool> {
        use MemberAction as M;
        Ok(match self {
            M::SetOwner => UserAction::SetRole(Role::Owner, true),
            M::RemoveOwner => UserAction::SetRole(Role::Owner, false),
            M::SetModerator => UserAction::SetRole(Role::Moderator, true),
            M::RemoveModerator => UserAction::SetRole(Role::Moderator, false),
            M::SetLeader => UserAction::SetRole(Role::Leader, true),
            M::RemoveLeader => UserAction::SetRole(Role::Leader, false),
            M::Mute => UserAction::Mute(true),
            M::Unmute => UserAction::Mute(false),
            M::Remove => UserAction::Remove,
            M::Ignore => UserAction::Ignore(true),
            M::Unignore => UserAction::Ignore(false),
            M::Block => return Err(true),
            M::Unblock => return Err(false),
        })
    }
}

/// The member actions offered for `uid` (`username`) in `rid`, by
/// `available_actions` with the member's room roles (`None`: not known, no
/// role action). `None` when nothing is offered (also a direct message, a
/// room the account does not hold).
pub(crate) fn member_actions(
    ws: &Workspace,
    rid: &str,
    uid: &str,
    username: &str,
    room_roles: Option<&[String]>,
) -> Option<MemberActions> {
    let offered = core::available_actions(ws, rid, uid, username, room_roles);
    if offered.is_empty() {
        return None;
    }
    let role = |r: Role| {
        offered
            .iter()
            .find_map(|a| match a {
                UserAction::SetRole(x, add) if *x == r => Some(if *add {
                    RoleAction::Set
                } else {
                    RoleAction::Remove
                }),
                _ => None,
            })
            .unwrap_or(RoleAction::NotOffered)
    };
    let has = |a: &UserAction| offered.contains(a);
    let mute = match (has(&UserAction::Mute(true)), has(&UserAction::Mute(false))) {
        (true, true) => MuteAction::Either,
        (true, false) => MuteAction::Mute,
        (false, true) => MuteAction::Unmute,
        (false, false) => MuteAction::NotOffered,
    };
    let ignore = if has(&UserAction::Ignore(true)) {
        IgnoreAction::Ignore
    } else if has(&UserAction::Ignore(false)) {
        IgnoreAction::Unignore
    } else {
        IgnoreAction::NotOffered
    };
    Some(MemberActions {
        owner: role(Role::Owner),
        moderator: role(Role::Moderator),
        leader: role(Role::Leader),
        mute,
        remove: has(&UserAction::Remove),
        ignore,
    })
}

/// The core's `block_offer` for `uid` (`username`) in `rid`, with the
/// partner the facade names a direct room by (`dto::timeline::dm_partner`):
/// `Some(blocked now)` when Block/Unblock is offered. Only once the room's
/// record lists its members: its `uids` (two at most, `uid` among them), or
/// without `uids` its `usernames` (exactly two). Before that the
/// subscription's name alone cannot tell a direct room of two from one of
/// three.
pub(crate) fn block_offered(ws: &Workspace, rid: &str, uid: &str, username: &str) -> Option<bool> {
    let entry = ws.room(rid)?;
    let room = entry.room.as_ref()?;
    match &room.uids {
        Some(uids) if !uids.iter().any(|u| u == uid) => return None,
        Some(_) => {}
        None if room.usernames.as_ref().is_none_or(|u| u.len() != 2) => return None,
        None => {}
    }
    let partner = super::timeline::dm_partner(ws, entry);
    rustket_core::moderation::block_offer(ws, rid, uid, username, partner)
}

/// Whether `action` on `uid` (`username`) in `rid` is offered now, by the
/// rule that offers it on the card ([`member_actions`]), apart from what
/// only the server knows: whether the member has the role already or is
/// muted already (the explicit action goes out as asked). A user name that
/// is the user's own counts as oneself, whatever the id.
pub(crate) fn member_action_offered(
    ws: &Workspace,
    rid: &str,
    uid: &str,
    username: &str,
    action: &UserAction,
) -> bool {
    let own_name = ws
        .username()
        .is_some_and(|me| me.to_lowercase() == username.to_lowercase());
    let uid = match ws.user_id() {
        Some(me) if own_name => me,
        _ => uid,
    };
    // The roles that make the rule offer this direction of a role action.
    let roles: Vec<String> = match action {
        UserAction::SetRole(role, false) => vec![role.id().to_owned()],
        _ => Vec::new(),
    };
    core::available_actions(ws, rid, uid, username, Some(&roles))
        .iter()
        .any(|a| match (a, action) {
            (UserAction::SetRole(x, p), UserAction::SetRole(y, q)) => x == y && p == q,
            (UserAction::Mute(_), UserAction::Mute(_))
            | (UserAction::Remove, UserAction::Remove)
            | (UserAction::Ignore(_), UserAction::Ignore(_)) => true,
            _ => false,
        })
}

/// What `Room.invite` did: the names in the order they were asked, each in
/// exactly one place (`added`, `failed`, or `stopped`'s `unsure` or
/// `not_tried`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct InviteOutcome {
    /// The server added them (or they were members already: the server
    /// answers both alike).
    pub added: Vec<String>,
    /// The server refused them, each by its code; the others were still
    /// tried.
    pub failed: Vec<InviteFailure>,
    /// The call ended before its last name: why, and the names it did not
    /// carry out. `None` when every name was tried.
    pub stopped: Option<InviteStop>,
}

/// A name the server refused to add.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct InviteFailure {
    pub username: String,
    /// `UnknownUser` (no such user), `NotAllowed` (the user may not be
    /// added: banned from the room, or the server refused it), `Other`.
    pub refusal: Refusal,
}

/// Why `Room.invite` ended early.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct InviteStop {
    /// The error that ended it: a refusal that holds for every name
    /// (`Refused { NotAllowed }`, an archived room, `UnknownRoom`), a rate
    /// limit, a lost or refused connection, a timeout, a server failure,
    /// the sign-out (`NotSignedIn`), the suspension (`NotConnected`).
    pub error: ErrorInfo,
    /// The name whose request may or may not have been carried out (a
    /// timeout, a failure after the request was written, a server failure):
    /// it may be a member now. Not asked again.
    pub unsure: Option<String>,
    /// The names not carried out, in their order (the one refused for all
    /// is in `failed`).
    pub not_tried: Vec<String>,
}

impl fmt::Debug for InviteOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteOutcome")
            .field("added", &self.added.len())
            .field(
                "failed",
                &self.failed.iter().map(|x| x.refusal).collect::<Vec<_>>(),
            )
            .field("stopped", &self.stopped)
            .finish()
    }
}

impl fmt::Debug for InviteStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteStop")
            .field("error", &self.error.kind)
            .field("unsure", &self.unsure.is_some())
            .field("not_tried", &self.not_tried.len())
            .finish()
    }
}

/// The room's invite link (`Room.invite_link`): whoever has `url` may join
/// the room until it expires or is used up. Show it, copy or share it on
/// the user's request only; never log it. No `Debug` prints `url`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct InviteLink {
    /// An `https://` address (the server's link service), or one of the
    /// account's own server; at most 8 KiB.
    pub url: String,
    /// When it stops working, Unix milliseconds; `None`: never.
    pub expires_ms: Option<i64>,
    /// How many more people may use it; `None`: no limit.
    pub uses_left: Option<u64>,
}

impl fmt::Debug for InviteLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteLink")
            .field("expires_ms", &self.expires_ms)
            .field("uses_left", &self.uses_left)
            .finish_non_exhaustive()
    }
}

/// The checks of `Room.invite`'s names before anything is asked: one to
/// [`MAX_INVITES`], each not empty and at most 255 bytes, none twice
/// (compared as the server does, in lower case). The error says which rule,
/// never a name.
pub(crate) fn check_invites(names: &[String]) -> Result<(), crate::FfiError> {
    use crate::FfiError;
    if names.is_empty() || names.len() > MAX_INVITES {
        return Err(FfiError::invalid_argument(
            "invite takes one to 50 user names",
        ));
    }
    if names
        .iter()
        .any(|n| n.is_empty() || n.len() > super::text::MAX_ID_LEN)
    {
        return Err(FfiError::invalid_argument(
            "a user name is empty or longer than 255 bytes",
        ));
    }
    let mut seen = std::collections::HashSet::new();
    if !names.iter().all(|n| seen.insert(n.to_lowercase())) {
        return Err(FfiError::invalid_argument("a user name is given twice"));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn actions_convert_to_the_cores() {
        use MemberAction as M;
        assert_eq!(
            M::RemoveLeader.split(),
            Ok(UserAction::SetRole(Role::Leader, false))
        );
        assert_eq!(M::Unmute.split(), Ok(UserAction::Mute(false)));
        assert_eq!(M::Ignore.split(), Ok(UserAction::Ignore(true)));
        assert_eq!(M::Remove.split(), Ok(UserAction::Remove));
        assert_eq!(M::Block.split(), Err(true));
        assert_eq!(M::Unblock.split(), Err(false));
        assert_eq!(BlockAction::of(None), BlockAction::NotOffered);
        assert_eq!(BlockAction::of(Some(false)), BlockAction::Block);
        assert_eq!(BlockAction::of(Some(true)), BlockAction::Unblock);
    }

    /// The link and the user names never reach a `Debug` output.
    #[test]
    fn debug_prints_no_link_and_no_name() {
        let link = InviteLink {
            url: "https://go.example/invite?secret-token".into(),
            expires_ms: Some(5),
            uses_left: None,
        };
        let out = InviteOutcome {
            added: vec!["secret-added".into()],
            failed: vec![InviteFailure {
                username: "secret-failed".into(),
                refusal: Refusal::UnknownUser,
            }],
            stopped: Some(InviteStop {
                error: ErrorInfo::from(crate::FfiError::Timeout),
                unsure: Some("secret-unsure".into()),
                not_tried: vec!["secret-rest".into()],
            }),
        };
        let printed = format!("{link:?} {out:?} {out:#?}");
        assert!(!printed.contains("secret"), "{printed}");
        assert!(printed.contains("expires_ms"));
    }

    #[test]
    fn invite_names_are_checked() {
        let n = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(check_invites(&n(&["bob"])).is_ok());
        assert!(check_invites(&[]).is_err());
        assert!(check_invites(&n(&["bob", "BOB"])).is_err());
        assert!(check_invites(&n(&[""])).is_err());
        assert!(check_invites(&["u".repeat(256)]).is_err());
        assert!(check_invites(&["u".repeat(255)]).is_ok());
        let fifty: Vec<String> = (0..50).map(|i| format!("u{i}")).collect();
        assert!(check_invites(&fifty).is_ok());
        let more: Vec<String> = (0..51).map(|i| format!("u{i}")).collect();
        let e = check_invites(&more).unwrap_err();
        assert!(!format!("{e}").contains("u50"));
    }
}
