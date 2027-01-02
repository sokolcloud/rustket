//! A room's details and lists, and a user's card: `Room.details` (from the
//! workspace, no request), `Room.members`, `Room.message_list`, `Room.files`
//! and `Account.user_card`, the desktop's room panels without their widgets
//! (`rustket_core::room_details`).
//!
//! The four requests are reads, as `Room.search` (`super::search`): they
//! change no state. The actor checks the call, the request runs in a task of
//! its own that holds the caller's reply and posts its end back, and the
//! actor builds the answer against the workspace of that moment (names,
//! presence, the user's rooms). A caller that stops waiting (Kotlin) closes
//! its reply, which stops the request at once; so do a sign-out and the
//! account's end, which answer at once (`NotSignedIn`, `AccountStopped`).
//!
//! Filter texts, names, bios and addresses reach no log line and no error
//! text; the commands and ends that carry them have no `Debug`.

use std::future::Future;

use rocketchat::models::{FileItem, Message, Paginated, User, UserSummary};
use rocketchat::rest::UserLookup;
use rustket_core::room_details as core;

use super::*;
use crate::account::find::Ended;
use crate::dto::details::{
    self as dto_details, FilesPage, FilesQuery, MembersPage, MembersQuery, MessageListKind,
    RoomDetails, UserCard, UserRef, bounded_roles,
};
use crate::dto::discussions::{
    self as dto_discussions, DiscussionsPage, RoomsQuery, TeamChannelsPage,
};
use crate::dto::encryption;
use crate::dto::search::{self, SearchPage};

/// The commands of this area. No `Debug`: they carry the user's texts.
pub(crate) enum DetailsCmd {
    Details {
        handle: u64,
        reply: Reply<RoomDetails>,
    },
    /// `Account.room_details`.
    DetailsOf {
        rid: String,
        reply: Reply<RoomDetails>,
    },
    /// `Room.settings`.
    Settings {
        handle: u64,
        reply: Reply<crate::dto::settings::RoomSettings>,
    },
    Members {
        handle: u64,
        query: MembersQuery,
        reply: Reply<MembersPage>,
    },
    List {
        handle: u64,
        kind: MessageListKind,
        offset: u32,
        reply: Reply<SearchPage>,
    },
    Files {
        handle: u64,
        query: FilesQuery,
        reply: Reply<FilesPage>,
    },
    Discussions {
        handle: u64,
        query: RoomsQuery,
        reply: Reply<DiscussionsPage>,
    },
    TeamChannels {
        handle: u64,
        query: RoomsQuery,
        reply: Reply<TeamChannelsPage>,
    },
    Card {
        who: UserRef,
        rid: Option<String>,
        reply: Reply<UserCard>,
    },
}

/// The end of a request of this area, with its caller's reply.
pub(crate) struct DetailsDone {
    epoch: u64,
    end: End,
}

enum End {
    Members {
        offset: u32,
        result: Ended<Paginated<UserSummary>>,
        reply: Reply<MembersPage>,
    },
    List {
        rid: String,
        offset: u32,
        result: Ended<Paginated<Message>>,
        reply: Reply<SearchPage>,
    },
    Files {
        rid: String,
        offset: u32,
        /// It carried words to search the names for.
        searched: bool,
        result: Ended<Paginated<FileItem>>,
        reply: Reply<FilesPage>,
    },
    Discussions {
        offset: u32,
        result: Ended<Paginated<Message>>,
        reply: Reply<DiscussionsPage>,
    },
    TeamChannels {
        offset: u32,
        result: Ended<Paginated<rocketchat::models::Room>>,
        reply: Reply<TeamChannelsPage>,
    },
    Card {
        who: UserRef,
        /// The room asked about.
        rid: Option<String>,
        /// The user's record, and their roles in the room asked about
        /// (`None`: none asked, or they could not be had).
        result: Ended<Box<(User, Option<Vec<String>>)>>,
        reply: Reply<UserCard>,
    },
}

pub(super) fn handle(actor: &mut Actor, cmd: DetailsCmd) {
    match cmd {
        DetailsCmd::Details { handle, reply } => {
            let answer = handle_of(actor, handle).map(|(rid, _)| of_room(actor, &rid));
            // Through the room replies, after the batch is published.
            super::answer(actor, reply, answer);
        }
        DetailsCmd::DetailsOf { rid, reply } => {
            let answer = if !actor.is_signed_in() {
                Err(FfiError::NotSignedIn)
            } else if actor.ws.room(&rid).is_none() {
                Err(FfiError::UnknownRoom)
            } else {
                Ok(of_room(actor, &rid))
            };
            super::answer(actor, reply, answer);
        }
        DetailsCmd::Settings { handle, reply } => {
            let answer = handle_of(actor, handle)
                .map(|(rid, _)| crate::dto::settings::settings(&actor.ws, &rid));
            super::answer(actor, reply, answer);
        }
        DetailsCmd::Members {
            handle,
            query,
            reply,
        } => match checks(actor, handle) {
            Ok((rid, t, rest)) => {
                let offset = query.offset;
                spawn(
                    actor,
                    core::members(
                        rest,
                        t,
                        rid,
                        query.text,
                        query.online_only,
                        u64::from(offset),
                    ),
                    reply,
                    move |result, reply| End::Members {
                        offset,
                        result,
                        reply,
                    },
                );
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        },
        DetailsCmd::List {
            handle,
            kind,
            offset,
            reply,
        } => match checks(actor, handle) {
            Ok((rid, _, rest)) => {
                let request =
                    core::message_list(rest, rid.clone(), kind.into(), offset.into(), core::PAGE);
                spawn(actor, request, reply, move |result, reply| End::List {
                    rid,
                    offset,
                    result,
                    reply,
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        },
        DetailsCmd::Files {
            handle,
            query,
            reply,
        } => match files_checks(actor, handle, &query) {
            Ok((rid, t, rest)) => {
                let (offset, searched) = (query.offset, has_text(&query));
                let request = core::files(
                    rest,
                    t,
                    rid.clone(),
                    query.kind.type_group(),
                    query.text,
                    u64::from(offset),
                    core::PAGE,
                );
                spawn(actor, request, reply, move |result, reply| End::Files {
                    rid,
                    offset,
                    searched,
                    result,
                    reply,
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        },
        DetailsCmd::Discussions {
            handle,
            query,
            reply,
        } => match checks(actor, handle) {
            Ok((rid, _, rest)) => {
                let offset = query.offset;
                let request = core::discussions(rest, rid, query.text, offset.into());
                spawn(actor, request, reply, move |result, reply| {
                    End::Discussions {
                        offset,
                        result,
                        reply,
                    }
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        },
        DetailsCmd::TeamChannels {
            handle,
            query,
            reply,
        } => match checks(actor, handle).and_then(|(rid, _, rest)| {
            let team = dto_discussions::team_of(&actor.ws, &rid).map(str::to_owned);
            let team = team.ok_or_else(|| FfiError::invalid_argument("the room is no team"))?;
            Ok((team, rest))
        }) {
            Ok((team, rest)) => {
                let offset = query.offset;
                let request = core::team_channels(rest, team, query.text, offset.into());
                spawn(actor, request, reply, move |result, reply| {
                    End::TeamChannels {
                        offset,
                        result,
                        reply,
                    }
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        },
        DetailsCmd::Card { who, rid, reply } => card(actor, who, rid, reply),
    }
}

fn of_room(actor: &mut Actor, rid: &str) -> RoomDetails {
    let pref = real_names(actor);
    let names = actor.ws.use_real_names(pref);
    dto_details::details(&actor.ws, &actor.url, rid, names)
}

/// Refuses an id that is no room's, before anything reads it.
pub(super) fn check_rid(rid: &str) -> Result<(), FfiError> {
    if rid.is_empty() || rid.len() > crate::dto::text::MAX_ID_LEN {
        return Err(FfiError::invalid_argument(
            "the room id is empty or longer than 255 bytes",
        ));
    }
    Ok(())
}

/// The refusals of a list on handle `handle`, and the handle's room (a
/// thread handle's: its room), its type and the client to ask with.
fn checks(actor: &Actor, handle: u64) -> Result<(String, RoomType, RestClient), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let (rid, _) = handle_of(actor, handle)?;
    actor.check_cleartext()?;
    let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
    let t = actor
        .ws
        .room(&rid)
        .map_or(RoomType::Channel, |e| e.room_type());
    Ok((rid, t, rest))
}

/// Whether `query` carries words to search the files' names for.
fn has_text(query: &FilesQuery) -> bool {
    !query.text.trim().is_empty()
}

/// [`checks`], and a name to search for only where the room is searched.
fn files_checks(
    actor: &Actor,
    handle: u64,
    query: &FilesQuery,
) -> Result<(String, RoomType, RestClient), FfiError> {
    if actor.is_signed_in() && has_text(query) {
        let (rid, _) = handle_of(actor, handle)?;
        encryption::check_search(&actor.ws, &rid)?;
    }
    checks(actor, handle)
}

/// `Account.user_card`: the user's record and, with `rid`, their roles in
/// that room, asked at once; a failed record drops the roles' request.
fn card(actor: &Actor, who: UserRef, rid: Option<String>, reply: Reply<UserCard>) {
    let checked = (|| {
        if !actor.is_signed_in() {
            return Err(FfiError::NotSignedIn);
        }
        let room = match &rid {
            Some(rid) => Some((
                rid.clone(),
                actor
                    .ws
                    .room(rid)
                    .map(|e| e.room_type())
                    .ok_or(FfiError::UnknownRoom)?,
            )),
            None => None,
        };
        actor.check_cleartext()?;
        let rest = actor.rest.clone().ok_or(FfiError::NotConnected)?;
        Ok((room, rest))
    })();
    let (room, rest) = match checked {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let asked = who.clone();
    let request = async move {
        let info = rest.users_info(match &asked {
            UserRef::Username { username } => UserLookup::Username(username),
            UserRef::Id { user_id } => UserLookup::Id(user_id),
        });
        let roles = async {
            Ok(match room {
                // The card shows without them when they cannot be had, as
                // the desktop's.
                Some((rid, t)) => core::room_roles(rest.clone(), t, rid).await.ok(),
                None => None,
            })
        };
        let (user, roles) = tokio::try_join!(info, roles)?;
        // Joined by the id of the user the server answered: right for a
        // card asked by id or by a name in any case.
        let roles = roles.map(|l| {
            l.into_iter()
                .find(|r| r.u.id == user.id)
                .map(|r| bounded_roles(r.roles.iter()))
                .unwrap_or_default()
        });
        Ok(Box::new((user, roles)))
    };
    spawn(actor, request, reply, move |result, reply| End::Card {
        who,
        rid,
        result,
        reply,
    });
}

/// Runs `request` in a task of its own that stops when the caller stops
/// waiting or the account signs out, and posts its end (`wrap`) back.
fn spawn<T: Send + 'static, R: Send + 'static>(
    actor: &Actor,
    request: impl Future<Output = rocketchat::Result<T>> + Send + 'static,
    mut reply: Reply<R>,
    wrap: impl FnOnce(Ended<T>, Reply<R>) -> End + Send + 'static,
) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out();
    tokio::spawn(async move {
        let result = tokio::select! {
            r = request => Ended::Answer(r),
            () = reply.closed() => Ended::Left,
            _ = signed_out.changed() => Ended::Stopped,
        };
        let _ = tx.send(Done::Room(RoomDone::Details(Box::new(DetailsDone {
            epoch,
            end: wrap(result, reply),
        }))));
    });
}

/// A request of this area ended: the caller gets the answer built against
/// the workspace now, or the error.
pub(super) fn done(actor: &mut Actor, done: DetailsDone) {
    let current = done.epoch == actor.epoch && actor.is_signed_in();
    let pref = real_names(actor);
    let names = actor.ws.use_real_names(pref);
    let (ws, url, shown) = (&actor.ws, &actor.url, &actor.e2e.shown);
    let files = &actor.shared.e2e_files;
    match done.end {
        End::Members {
            offset,
            result,
            reply,
        } => answer(current, result, reply, read_error, |page| {
            Ok(MembersPage {
                rows: dto_details::member_rows(ws, url, &page.items, names),
                total: page.total,
                next_offset: search::next_offset(offset, page.raw_len),
            })
        }),
        End::List {
            rid,
            offset,
            result,
            reply,
        } => answer(current, result, reply, read_error, |mut page| {
            // Outside the workspace: decrypted here, before its rows.
            crate::dto::encryption::process_list(shown, ws, url, files, &mut page.items);
            Ok(SearchPage {
                hits: search::hits(ws, url, &rid, &page.items, names, Some(shown)),
                next_offset: search::next_offset_of(offset, page.raw_len, page.total),
            })
        }),
        End::Files {
            rid,
            offset,
            searched,
            result,
            reply,
        } => answer(current, result, reply, read_error, |mut page| {
            // The room may have become encrypted meanwhile.
            if searched {
                encryption::check_search(ws, &rid)?;
            }
            // Encrypted uploads: their metadata decrypted, their keys kept
            // for their addresses as the rows give them.
            for f in page.items.iter_mut() {
                if f.content.is_some() || f.content_dropped {
                    f.path = f
                        .download_path()
                        .and_then(|p| crate::dto::attachment::own_asset(url, p));
                    f.url = None;
                }
            }
            let states = files.process_file_items(ws, url, &rid, &mut page.items);
            Ok(FilesPage {
                rows: dto_details::file_rows(ws, url, &page.items, &states, names),
                next_offset: search::next_offset(offset, page.raw_len),
            })
        }),
        End::Discussions {
            offset,
            result,
            reply,
        } => answer(current, result, reply, list_error, |page| {
            Ok(DiscussionsPage {
                rows: dto_discussions::discussion_rows(ws, &page.items),
                total: page.total,
                next_offset: search::next_offset_of(offset, page.raw_len, page.total),
            })
        }),
        End::TeamChannels {
            offset,
            result,
            reply,
        } => answer(current, result, reply, list_error, |page| {
            Ok(TeamChannelsPage {
                rows: dto_discussions::channel_rows(ws, url, &page.items),
                total: page.total,
                next_offset: search::next_offset_of(offset, page.raw_len, page.total),
            })
        }),
        End::Card {
            who,
            rid,
            result,
            reply,
        } => answer(current, result, reply, card_error, |found| {
            let (user, roles) = *found;
            dto_details::card(ws, url, &who, &user, rid.as_deref(), roles).ok_or(
                FfiError::Refused {
                    refusal: Refusal::UnknownUser,
                },
            )
        }),
    }
}

/// Sends the caller the page `build` makes of an answer, or the error
/// (`NotSignedIn` once the account signed out or in again).
fn answer<T, R>(
    current: bool,
    result: Ended<T>,
    reply: Reply<R>,
    error: fn(&rocketchat::Error) -> FfiError,
    build: impl FnOnce(T) -> Result<R, FfiError>,
) {
    let answer = match result {
        Ended::Left => return,
        Ended::Answer(Ok(v)) if current => build(v),
        Ended::Answer(Err(e)) if current => {
            let error = error(&e);
            // Never the query or a name: only the error's kind is logged.
            tracing::debug!(kind = ?ErrorInfo::from(&error).kind, "room details read failed");
            Err(error)
        }
        _ => Err(FfiError::NotSignedIn),
    };
    let _ = reply.send(answer);
}

/// The error of a list's request. Rocket.Chat answers a room the user may
/// not read with a bare failure (no code), a 404 ("does not match any
/// room") or a 403 (a broadcast room's members without
/// `view-broadcast-member-list`): `Refused { NotAllowed }`, never the
/// server's text.
fn read_error(e: &rocketchat::Error) -> FfiError {
    match e {
        rocketchat::Error::Api { status: 404, .. }
        | rocketchat::Error::Api {
            status: 400,
            error: None,
            error_type: None,
            message: None,
            ..
        } => FfiError::Refused {
            refusal: Refusal::NotAllowed,
        },
        _ => FfiError::of_action(e),
    }
}

/// The error of a list of discussions or of a team's rooms: as
/// [`read_error`]; a private team the user is not in has no code of its own
/// (`user-not-on-private-team`).
fn list_error(e: &rocketchat::Error) -> FfiError {
    match e.api_error_code() {
        Some("user-not-on-private-team") => FfiError::Refused {
            refusal: Refusal::NotAllowed,
        },
        _ => read_error(e),
    }
}

/// The error of a `users.info` request: the server's "User not found." is
/// `Refused { UnknownUser }`.
pub(super) fn card_error(e: &rocketchat::Error) -> FfiError {
    match e {
        rocketchat::Error::Api {
            status: 400 | 404,
            error,
            error_type,
            message,
            ..
        } if [error, error_type, message]
            .iter()
            .any(|s| s.as_deref().is_some_and(names_no_user)) =>
        {
            FfiError::Refused {
                refusal: Refusal::UnknownUser,
            }
        }
        _ => read_error(e),
    }
}

/// Whether a code or sentence of the server says that there is no such
/// user; reads at most its first KiB.
fn names_no_user(s: &str) -> bool {
    let s = crate::dto::text::cut_at(s, 1024).to_ascii_lowercase();
    s.contains("user not found") || s.contains("error-invalid-user")
}

#[uniffi::export]
impl Account {
    /// Who a user is, as the desktop's user panel shows them: their name,
    /// avatar, presence and status text, server roles, bio, offset from
    /// UTC, and whether a direct message may be opened with them
    /// (`users.info`). `who` names the user by id or by user name: from a
    /// member's row or a message's author by id (`MemberRow.user_id`,
    /// `Author.user_id`: exact, where the author's user name is only for
    /// showing); from a mention or a direct room's partner
    /// (`RoomDetails.dm_username`) by user name. With `rid`, a room of the
    /// account, also their roles in that room (`channels.roles`,
    /// `groups.roles`; asked at the same time, none in a direct message). A
    /// read: it changes nothing, and cancelling the call (Kotlin) stops the
    /// requests; a sign-out stops them too and answers `NotSignedIn` at
    /// once. Refused, with nothing asked: `InvalidArgument` for an empty user
    /// name or id or one longer than 255 bytes, or such a `rid`;
    /// `UnknownRoom` for a `rid` the account does not have; `NotSignedIn`;
    /// `NotConnected` without a client (a cleartext server no longer
    /// allowed, an account signed in while its server was refused);
    /// `CleartextNotAllowed`. The server's answers: `Refused { UnknownUser
    /// }` for a user it does not know or show, and for an answer about
    /// another user; `RateLimited` with its wait; the others as for the
    /// other actions. When the room's roles cannot be had, the card comes
    /// without them (`room_roles` `None`). Names, the bio and the status text
    /// never reach a log line or an error.
    pub async fn user_card(&self, who: UserRef, rid: Option<String>) -> Result<UserCard, FfiError> {
        let bad = |s: &str| s.is_empty() || s.len() > crate::dto::text::MAX_ID_LEN;
        match &who {
            UserRef::Username { username } if bad(username) => {
                return Err(FfiError::invalid_argument(
                    "the user name is empty or longer than 255 bytes",
                ));
            }
            UserRef::Id { user_id } if bad(user_id) => {
                return Err(FfiError::invalid_argument(
                    "the user id is empty or longer than 255 bytes",
                ));
            }
            _ => {}
        }
        if let Some(rid) = &rid {
            check_rid(rid)?;
        }
        self.ask(|reply| Cmd::Room(RoomCmd::Details(DetailsCmd::Card { who, rid, reply })))
            .await
    }

    /// What the room `rid` is, as `Room.details` answers, without opening
    /// it: for the menu of a row of the room list, which offers what
    /// `actions` and `notifications` allow. From what the account holds, no
    /// request, also offline. Refused: `InvalidArgument` for an id that is
    /// empty or longer than 255 bytes; `NotSignedIn`; `UnknownRoom` for a
    /// room that the account does not have.
    pub async fn room_details(&self, rid: String) -> Result<RoomDetails, FfiError> {
        check_rid(&rid)?;
        self.ask(|reply| Cmd::Room(RoomCmd::Details(DetailsCmd::DetailsOf { rid, reply })))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use rocketchat::Credentials;
    use rustket_core::{Change, ServerId};
    use serde_json::json;

    /// `details` answers through the room replies, after the batch that
    /// handled it is published (`rooms::flush`), never mid-batch.
    #[test]
    fn details_answer_after_the_publish() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor.ws.apply_room(
            Change::Updated,
            serde_json::from_value(json!({"_id": "r-a", "t": "c", "name": "r"})).unwrap(),
        );
        actor.rooms.handles.insert(7, HandleOf::Room("r-a".into()));
        let (reply, mut rx) = tokio::sync::oneshot::channel();
        handle(&mut actor, DetailsCmd::Details { handle: 7, reply });
        assert!(rx.try_recv().is_err());
        super::super::flush(&mut actor);
        assert_eq!(rx.try_recv().unwrap().unwrap().rid, "r-a");
    }

    fn api(status: u16, error: Option<&str>) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: error.map(str::to_owned),
            error_type: None,
            message: None,
            details: None,
        }
    }

    #[test]
    fn errors_never_pass_the_servers_text() {
        let refused = |refusal| FfiError::Refused { refusal };
        assert_eq!(read_error(&api(400, None)), refused(Refusal::NotAllowed));
        assert_eq!(
            read_error(&api(404, Some("does not match any room"))),
            refused(Refusal::NotAllowed)
        );
        assert_eq!(
            read_error(&api(403, Some("unauthorized"))),
            refused(Refusal::NotAllowed)
        );
        assert_eq!(
            card_error(&api(400, Some("User not found."))),
            refused(Refusal::UnknownUser)
        );
        assert_eq!(
            read_error(&api(400, Some("something secret"))),
            refused(Refusal::Other)
        );
        assert_eq!(
            list_error(&api(400, Some("user-not-on-private-team"))),
            refused(Refusal::NotAllowed)
        );
        assert_eq!(
            list_error(&api(400, Some("something secret"))),
            refused(Refusal::Other)
        );
    }
}
