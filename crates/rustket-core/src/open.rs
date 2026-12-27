//! Opening a room found outside the room list (directory, quick switcher,
//! new rooms, links): the room (and subscription, if any) is put into the
//! workspace first, because a client opens only rooms it knows. Rooms the
//! user has not joined open as a preview.

use rocketchat::models::{Room, RoomType, Subscription};
use rocketchat::rest::UserLookup;
use rocketchat::{Error, RestClient, Result};

use crate::moderation::is_direct_of;
use crate::workspace::{Change, Workspace};

/// What to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A room by id (joined or not).
    Room(String),
    /// A room by name (permalinks), joined or not.
    Name(String),
    /// Join a public room, then open it.
    Join(String),
    /// A direct message with a user (created if needed).
    User(String),
    /// A group DM with these users.
    Users(Vec<String>),
}

/// A room fetched from the server, ready for the workspace.
#[derive(Debug, Clone)]
pub struct Opened {
    pub room: Room,
    pub sub: Option<Subscription>,
}

/// The existing 1:1 DM with `username`, if the sidebar has it.
pub fn local_dm(ws: &Workspace, username: &str) -> Option<String> {
    ws.rooms()
        .values()
        .find(|e| {
            e.room_type() == RoomType::Direct && e.sub.as_ref().is_some_and(|s| s.name == username)
        })
        .map(|e| e.rid().to_owned())
}

/// Whether `target` can be opened without a request. A hidden room
/// (`open: false`) needs `rooms.open` first to come back to the sidebar.
pub fn local(ws: &Workspace, target: &Target) -> Option<String> {
    let rid = match target {
        Target::Room(rid) => ws.room(rid).map(|_| rid.clone()),
        Target::Name(name) => ws
            .rooms()
            .values()
            .filter(|e| !e.is_service_room())
            .find(|e| e.name() == name)
            .map(|e| e.rid().to_owned()),
        Target::Join(rid) => ws.subscription(rid).map(|_| rid.clone()),
        Target::User(u) => local_dm(ws, u),
        Target::Users(_) => None,
    }?;
    let hidden = ws.subscription(&rid).is_some_and(|s| !s.open);
    (!hidden).then_some(rid)
}

/// The room and the user's subscription; a hidden subscription is opened
/// again (`rooms.open`).
pub async fn fetch(rest: &RestClient, rid: &str) -> Result<Opened> {
    let room = rest.rooms_info(rid).await?;
    let mut sub = rest.subscriptions_get_one(rid).await.ok();
    if let Some(s) = sub.as_mut().filter(|s| !s.open) {
        rest.rooms_open(rid).await?;
        s.open = true;
    }
    Ok(Opened { room, sub })
}

pub async fn resolve(rest: RestClient, target: Target) -> Result<Opened> {
    match target {
        Target::Room(rid) => fetch(&rest, &rid).await,
        Target::Name(name) => {
            let room = rest.rooms_info_by_name(&name).await?;
            fetch(&rest, &room.id).await
        }
        Target::Join(rid) => {
            rest.rooms_join(&rid, None).await?;
            fetch(&rest, &rid).await
        }
        Target::User(u) => {
            let r = rest.im_create(&u).await?;
            fetch(&rest, &r.id).await
        }
        Target::Users(list) => {
            let refs: Vec<&str> = list.iter().map(String::as_str).collect();
            let r = if refs.len() == 1 {
                rest.im_create(refs[0]).await?
            } else {
                rest.im_create_group(&refs).await?
            };
            fetch(&rest, &r.id).await
        }
    }
}

/// What became of the direct message with a person ([`direct`]).
#[derive(Debug, Clone)]
pub enum Direct {
    Room(Box<Opened>),
    /// The server knows nobody with the person's id (any more).
    NoAccount,
    /// The server's answer is not the direct message of the two.
    NotTheirs,
}

/// The direct message of the user `me` with the person `uid`: `known`, or the
/// one the server has or makes. `im.create` takes a user name, answers for a
/// name nobody has too and for one that is another person's by now; so the
/// name is the one the server gives the id now, and the room's members must be
/// exactly the two. A hidden one is brought back. The subscription belongs to
/// it: without it nothing could be written there.
pub async fn direct(
    rest: RestClient,
    me: String,
    uid: String,
    known: Option<String>,
) -> Result<Direct> {
    if me == uid {
        return Ok(Direct::NotTheirs);
    }
    let rid = match known {
        Some(rid) => rid,
        None => {
            let user = match rest.users_info(UserLookup::Id(&uid)).await {
                Err(e) if names_no_user(&e) => return Ok(Direct::NoAccount),
                r => r?,
            };
            match user.username {
                Some(name) if user.id == uid && !name.is_empty() => rest.im_create(&name).await?.id,
                _ => return Ok(Direct::NotTheirs),
            }
        }
    };
    let room = rest.rooms_info(&rid).await?;
    let theirs = room.id == rid
        && room.t == RoomType::Direct
        && room
            .uids
            .as_deref()
            .is_some_and(|uids| is_direct_of(uids, &me, &uid));
    if !theirs {
        return Ok(Direct::NotTheirs);
    }
    let mut sub = rest.subscriptions_get_one(&rid).await?;
    if sub.rid != rid {
        return Ok(Direct::NotTheirs);
    }
    if !sub.open {
        rest.rooms_open(&rid).await?;
        sub.open = true;
    }
    let sub = Some(sub);
    Ok(Direct::Room(Box::new(Opened { room, sub })))
}

/// Whether `users.info` answered that there is no such user.
fn names_no_user(e: &Error) -> bool {
    let Error::Api {
        status: 400 | 404,
        error,
        error_type,
        message,
        ..
    } = e
    else {
        return false;
    };
    [error, error_type, message].iter().any(|s| {
        s.as_deref().filter(|s| s.len() <= 1024).is_some_and(|s| {
            let s = s.to_ascii_lowercase();
            s.contains("user not found") || s.contains("error-invalid-user")
        })
    })
}

/// Puts a fetched room into the workspace; returns its id.
pub fn apply(ws: &mut Workspace, o: Opened) -> String {
    let rid = o.room.id.clone();
    ws.apply_room(Change::Updated, o.room);
    if let Some(s) = o.sub {
        ws.apply_subscription(Change::Updated, s);
    }
    rid
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::UserRef;

    #[test]
    fn local_targets() {
        let mut ws = Workspace::new();
        let room = Room {
            id: "d1".into(),
            t: RoomType::Direct,
            ..Default::default()
        };
        let sub = Subscription {
            id: "s".into(),
            rid: "d1".into(),
            name: "bob".into(),
            t: RoomType::Direct,
            open: true,
            u: UserRef {
                id: "me".into(),
                username: None,
                name: None,
            },
            ..Default::default()
        };
        assert_eq!(
            apply(
                &mut ws,
                Opened {
                    room,
                    sub: Some(sub)
                }
            ),
            "d1"
        );
        assert_eq!(local(&ws, &Target::User("bob".into())), Some("d1".into()));
        assert_eq!(local(&ws, &Target::User("carol".into())), None);
        assert_eq!(local(&ws, &Target::Room("d1".into())), Some("d1".into()));
        assert_eq!(local(&ws, &Target::Join("d1".into())), Some("d1".into()));
        // A previewed room (no subscription) still needs the join.
        ws.apply_room(
            Change::Updated,
            Room {
                id: "c1".into(),
                t: RoomType::Channel,
                ..Default::default()
            },
        );
        assert_eq!(local(&ws, &Target::Room("c1".into())), Some("c1".into()));
        assert_eq!(local(&ws, &Target::Join("c1".into())), None);
        // A hidden DM is opened through the server (`rooms.open`).
        let mut sub = ws.subscription("d1").unwrap().clone();
        sub.open = false;
        ws.apply_subscription(Change::Updated, sub);
        assert_eq!(local(&ws, &Target::User("bob".into())), None);
        assert_eq!(local(&ws, &Target::Room("d1".into())), None);
    }

    #[test]
    fn a_shown_name_is_no_target() {
        let mut ws = Workspace::new();
        let sub = serde_json::json!({"_id": "s", "rid": "p1", "t": "p", "name": "finance-1",
            "fname": "finance", "open": true, "u": {"_id": "me"}});
        ws.apply_subscription(Change::Inserted, serde_json::from_value(sub).unwrap());
        assert_eq!(local(&ws, &Target::Name("finance".into())), None);
        let own = local(&ws, &Target::Name("finance-1".into()));
        assert_eq!(own.as_deref(), Some("p1"));
    }
}
