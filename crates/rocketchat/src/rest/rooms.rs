//! Rooms and subscriptions.

use serde::Serialize;
use serde_json::{Value, json};

use super::record::{Element, OneSlot, Record};
use super::{Query, RestClient};
use crate::RcDate;
use crate::error::{Error, Result};
use crate::models::{
    BINDING_PREFERENCE, FileItem, Paginated, RecoveryRefusal, Room, RoomRole, RoomType,
    ServiceBinding, ServiceFields, ServiceRecovery, Subscription, UpdatedSince, UserSummary,
};

/// First server version with `POST im.blockUser`.
pub const IM_BLOCK_USER_SINCE: (u32, u32, u32) = (8, 6, 0);

/// Body of `im.blockUser`.
pub fn im_block_user_body(rid: &str, block: bool) -> Value {
    json!({ "roomId": rid, "block": block })
}

/// Name and params of the pre-8.6 method (`blocked`: the partner's id).
pub fn block_user_method(rid: &str, partner: &str, block: bool) -> (&'static str, Value) {
    (
        if block { "blockUser" } else { "unblockUser" },
        json!([{ "rid": rid, "blocked": partner }]),
    )
}

/// Parameters of `channels.create` / `groups.create`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRoom {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// Room `customFields` (`groups.create` / `channels.create`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fields: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_data: Option<Value>,
}

impl CreateRoom {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }
}

/// Options of [`RestClient::room_members`].
#[derive(Debug, Clone, Default)]
pub struct RoomMembersOptions {
    pub offset: Option<u64>,
    pub count: Option<u64>,
    /// Text filter on username/name.
    pub filter: Option<String>,
    /// e.g. `["online", "away"]`.
    pub status: Vec<String>,
}

impl RoomMembersOptions {
    fn query(&self, rid: &str) -> Query {
        let mut q = Query::new()
            .push("roomId", rid)
            .opt("offset", self.offset)
            .opt("count", self.count)
            .opt("filter", self.filter.as_deref());
        for s in &self.status {
            q = q.push("status[]", s);
        }
        q
    }
}

impl RestClient {
    /// `GET subscriptions.get[?updatedSince=]`.
    pub async fn subscriptions_get(
        &self,
        updated_since: Option<RcDate>,
    ) -> Result<UpdatedSince<Subscription>> {
        let q = Query::new().opt("updatedSince", updated_since.map(|d| d.to_iso()));
        self.updated_since(self.get_request("subscriptions.get", &q))
            .await
    }

    /// `GET subscriptions.getOne?roomId=`.
    pub async fn subscriptions_get_one(&self, rid: &str) -> Result<Subscription> {
        self.get_one(
            "subscriptions.getOne",
            &Query::new().push("roomId", rid),
            "subscription",
        )
        .await
    }

    /// `GET rooms.get[?updatedSince=]`.
    pub async fn rooms_get(&self, updated_since: Option<RcDate>) -> Result<UpdatedSince<Room>> {
        let q = Query::new().opt("updatedSince", updated_since.map(|d| d.to_iso()));
        self.updated_since(self.get_request("rooms.get", &q)).await
    }

    /// `GET rooms.info?roomId=`.
    pub async fn rooms_info(&self, rid: &str) -> Result<Room> {
        self.get_one("rooms.info", &Query::new().push("roomId", rid), "room")
            .await
    }

    /// `GET rooms.info?roomName=` (a room the user may not have joined,
    /// e.g. the public channel of a permalink).
    pub async fn rooms_info_by_name(&self, name: &str) -> Result<Room> {
        self.get_one("rooms.info", &Query::new().push("roomName", name), "room")
            .await
    }

    /// `GET rooms.nameExists?roomName=`: whether a room of that name exists
    /// (any room, joined or not). An answer without a boolean `exists` is
    /// `false`.
    pub async fn rooms_name_exists(&self, name: &str) -> Result<bool> {
        let q = Query::new().push("roomName", name);
        let p = self
            .records(
                self.get_request("rooms.nameExists", &q),
                (OneSlot::<bool>::new("exists", self.element_cap()),),
            )
            .await?;
        let (exists,) = p.slots;
        Ok(exists.kept().unwrap_or(false))
    }

    /// Mark a room (and its threads) as read.
    pub async fn subscriptions_read(&self, rid: &str) -> Result<()> {
        self.subscriptions_read_with(rid, true).await
    }

    /// Mark a room as read; `read_threads` also clears its unread threads
    /// (`tunread`). The web client sends it only for the explicit "Mark as
    /// read" actions, not for the automatic read mark of an open room.
    pub async fn subscriptions_read_with(&self, rid: &str, read_threads: bool) -> Result<()> {
        let body = if read_threads {
            json!({ "rid": rid, "readThreads": true })
        } else {
            json!({ "rid": rid })
        };
        self.post_ok("subscriptions.read", &body).await
    }

    /// Mark as unread starting from `first_unread_message_id`, or the whole room.
    pub async fn subscriptions_unread(
        &self,
        rid: &str,
        first_unread_message_id: Option<&str>,
    ) -> Result<()> {
        let body = match first_unread_message_id {
            Some(id) => json!({ "firstUnreadMessage": { "_id": id } }),
            None => json!({ "roomId": rid }),
        };
        self.post_ok("subscriptions.unread", &body).await
    }

    pub async fn rooms_favorite(&self, rid: &str, favorite: bool) -> Result<()> {
        self.post_ok(
            "rooms.favorite",
            &json!({ "roomId": rid, "favorite": favorite }),
        )
        .await
    }

    /// Hide a room from the sidebar (until a new message arrives).
    pub async fn rooms_hide(&self, rid: &str) -> Result<()> {
        self.post_ok("rooms.hide", &json!({ "roomId": rid })).await
    }

    /// Re-open a hidden room.
    pub async fn rooms_open(&self, rid: &str) -> Result<()> {
        self.post_ok("rooms.open", &json!({ "roomId": rid })).await
    }

    pub async fn rooms_leave(&self, rid: &str) -> Result<()> {
        self.post_ok("rooms.leave", &json!({ "roomId": rid })).await
    }

    /// Join a public room (`rooms.join` works for any joinable room type).
    pub async fn rooms_join(&self, rid: &str, join_code: Option<&str>) -> Result<Room> {
        let mut body = json!({ "roomId": rid });
        if let Some(c) = join_code {
            body["joinCode"] = Value::String(c.into());
        }
        self.post_one("rooms.join", &body, "room").await
    }

    /// `channels.join`.
    pub async fn channels_join(&self, rid: &str) -> Result<Room> {
        self.post_one("channels.join", &json!({ "roomId": rid }), "channel")
            .await
    }

    /// Open (or create) a DM with one user.
    pub async fn im_create(&self, username: &str) -> Result<Room> {
        self.post_one("im.create", &json!({ "username": username }), "room")
            .await
    }

    /// Open (or create) a group DM.
    pub async fn im_create_group(&self, usernames: &[&str]) -> Result<Room> {
        self.post_one(
            "im.create",
            &json!({ "usernames": usernames.join(",") }),
            "room",
        )
        .await
    }

    /// Blocks (`block`) or unblocks the other member of DM `rid`
    /// (`partner`: their user id). Servers from 8.6 take `im.blockUser`;
    /// older ones (or an unknown version whose server lacks the endpoint)
    /// the `blockUser`/`unblockUser` methods.
    pub async fn dm_set_blocked(
        &self,
        rid: &str,
        partner: &str,
        block: bool,
        server_version: Option<(u32, u32, u32)>,
    ) -> Result<()> {
        let rest = || async {
            self.post_ok("im.blockUser", &im_block_user_body(rid, block))
                .await
        };
        let method = || async {
            let (name, params) = block_user_method(rid, partner, block);
            self.method_call_raw(name, params, false).await.map(|_| ())
        };
        match server_version {
            Some(v) if v >= IM_BLOCK_USER_SINCE => rest().await,
            Some(_) => method().await,
            None => match rest().await {
                Err(e) if e.is_endpoint_not_found() => method().await,
                r => r,
            },
        }
    }

    pub async fn channels_create(&self, params: &CreateRoom) -> Result<Room> {
        self.post_one("channels.create", params, "channel").await
    }

    pub async fn groups_create(&self, params: &CreateRoom) -> Result<Room> {
        self.post_one("groups.create", params, "group").await
    }

    /// `groups.setCustomFields`: replaces the group's whole `customFields`
    /// (and every member's subscription copy). Needs `edit-room`.
    pub async fn groups_set_custom_fields(&self, rid: &str, custom_fields: &Value) -> Result<Room> {
        self.post_one(
            "groups.setCustomFields",
            &json!({ "roomId": rid, "customFields": custom_fields }),
            "group",
        )
        .await
    }

    /// Creates a service room (see [`crate::models::ServiceFields`]) named
    /// `name` and hides it. A failed hide is only logged: the room exists, and
    /// the caller re-hides it ([`Self::hide_service_room`]) whenever it sees its
    /// subscription open. A taken name fails with
    /// [`Error::is_duplicate_room_name`]; another device may have just created
    /// the room, so re-read the subscriptions before trying another name.
    pub async fn create_service_room(&self, name: &str, fields: &ServiceFields) -> Result<Room> {
        let room = self
            .groups_create(&CreateRoom {
                custom_fields: Some(fields.to_custom_fields()),
                ..CreateRoom::new(name)
            })
            .await?;
        if let Err(e) = self.hide_service_room(&room.id).await {
            tracing::warn!(rid = %room.id, error = %e, "could not hide the new service room");
        }
        Ok(room)
    }

    /// `rooms.hide`; a room that is already hidden is fine.
    pub async fn hide_service_room(&self, rid: &str) -> Result<()> {
        match self.rooms_hide(rid).await {
            Err(e) if e.api_error_code() == Some("error-room-already-hidden") => Ok(()),
            r => r,
        }
    }

    /// The service room's current fields from the room itself (`rooms.info`),
    /// for a re-read after a write. `None` when the marker is gone;
    /// [`Error::ServiceDataUnreadable`] when the gate dropped the fields.
    pub async fn read_service_fields(&self, rid: &str) -> Result<Option<ServiceFields>> {
        let room = self.rooms_info(rid).await?;
        readable(room.bounded.custom_fields_dropped)?;
        Ok(room.service_fields())
    }

    /// The service room's fields as the user's subscription holds them
    /// (`subscriptions.getOne`; the server updates subscriptions together with
    /// the room). A rate-limit bucket apart from `rooms.info`. `Ok(None)`: not
    /// subscribed (the room is gone or was left); `Ok(Some(None))`: the
    /// marker is gone; [`Error::ServiceDataUnreadable`]: the gate dropped the
    /// fields.
    pub async fn read_service_subscription(
        &self,
        rid: &str,
    ) -> Result<Option<Option<ServiceFields>>> {
        let sub: Option<Subscription> = self
            .get_one(
                "subscriptions.getOne",
                &Query::new().push("roomId", rid),
                "subscription",
            )
            .await?;
        match sub {
            Some(s) => {
                readable(s.bounded.custom_fields_dropped)?;
                Ok(Some(s.service_fields()))
            }
            None => Ok(None),
        }
    }

    /// The service room's subscription read for the recovery of a room the
    /// gate cannot read ([`ServiceRecovery`]): `customFields` up to
    /// [`crate::models::RECOVERY_FIELDS_MAX`] bytes of JSON instead of the
    /// gate's bound; the transport's element cap applies first.
    /// `Ok(None)`: not subscribed; [`Error::ServiceDataUnreadable`]: past
    /// even this bound; [`Error::Refused`]: an id past
    /// [`crate::bound::MAX_ID`] bytes, or the element past the cap.
    pub async fn read_service_fields_for_recovery(
        &self,
        rid: &str,
    ) -> Result<Option<ServiceRecovery>> {
        let found: Option<ServiceRecovery> = self
            .get_one(
                "subscriptions.getOne",
                &Query::new().push("roomId", rid),
                "subscription",
            )
            .await?;
        match found {
            Some(r) if r.is_over() => Err(Error::ServiceDataUnreadable),
            found => Ok(found),
        }
    }

    /// Writes the whole `fields` object and returns what the server stored, as
    /// echoed by the response.
    pub async fn write_service_fields(
        &self,
        rid: &str,
        fields: &ServiceFields,
    ) -> Result<ServiceFields> {
        let room = self
            .groups_set_custom_fields(rid, &fields.to_custom_fields())
            .await?;
        readable(room.bounded.custom_fields_dropped)?;
        room.service_fields().ok_or_else(|| {
            Error::Protocol("groups.setCustomFields: no service marker in the response".into())
        })
    }

    /// The service rooms the account vouches for, from a fresh `/me` (see
    /// [`ServiceBinding`]).
    pub async fn read_service_binding(&self) -> Result<ServiceBinding> {
        Ok(ServiceBinding::of(&self.me().await?))
    }

    /// Binds `rids` as the account's service rooms: adds the missing entries
    /// to the user's own preference list (read from a fresh `/me`, other
    /// entries untouched) and returns the binding read back. Fails when the
    /// server did not keep them.
    pub async fn bind_service_rooms(&self, rids: &[String]) -> Result<ServiceBinding> {
        let me = self.me().await?;
        let Some(list) = ServiceBinding::preference_with(me.preferences(), rids) else {
            return Ok(ServiceBinding::of(&me));
        };
        let mut data = serde_json::Map::new();
        data.insert(BINDING_PREFERENCE.into(), list);
        self.post_ok("users.setPreferences", &json!({ "data": data }))
            .await?;
        let stored = self.read_service_binding().await?;
        if rids.iter().all(|r| r.is_empty() || stored.contains(r)) {
            Ok(stored)
        } else {
            Err(Error::Protocol(
                "users.setPreferences: the service room binding was not stored".into(),
            ))
        }
    }

    /// Room members of any room type (`rooms.membersOrderedByRole`: owners,
    /// moderators, then others; each member carries `roles`).
    pub async fn room_members(
        &self,
        rid: &str,
        opts: &RoomMembersOptions,
    ) -> Result<Paginated<UserSummary>> {
        self.get_list("rooms.membersOrderedByRole", &opts.query(rid), "members")
            .await
    }

    /// `im.members`: the members of a direct room, which
    /// `rooms.membersOrderedByRole` rejects; the same query.
    pub async fn im_members(
        &self,
        rid: &str,
        opts: &RoomMembersOptions,
    ) -> Result<Paginated<UserSummary>> {
        self.get_list("im.members", &opts.query(rid), "members")
            .await
    }

    /// `channels.files` / `groups.files` / `im.files`: confirmed uploads of
    /// `rid`, newest first, optionally of one `typeGroup` and with the text
    /// `name` in their names, in letters of any size.
    pub async fn room_files(
        &self,
        room_type: RoomType,
        rid: &str,
        type_group: Option<&str>,
        name: Option<&str>,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<FileItem>> {
        let prefix = match room_type {
            RoomType::Private => "groups",
            RoomType::Direct => "im",
            _ => "channels",
        };
        let q = Query::new()
            .push("roomId", rid)
            .push("offset", offset)
            .push("count", count)
            .push("sort", r#"{"uploadedAt":-1}"#)
            .opt("name", name.map(plain_pattern))
            .opt("typeGroup", type_group)
            .push("onlyConfirmed", true);
        self.get_list(&format!("{prefix}.files"), &q, "files").await
    }

    /// The holders of room roles of `rid` (`channels.roles` / `groups.roles`;
    /// a direct message has none), read one record at a time under
    /// `bound::ROOM_ROLE`; a holder that is not an object is skipped.
    pub async fn room_roles(&self, room_type: RoomType, rid: &str) -> Result<Vec<RoomRole>> {
        let prefix = match room_type {
            RoomType::Private => "groups",
            _ => "channels",
        };
        let q = Query::new().push("roomId", rid);
        self.items(self.get_request(&format!("{prefix}.roles"), &q), "roles")
            .await
    }

    /// Number of members of `rid` with one of `status` (`rooms.membersOrderedByRole`
    /// with `count=1`, its `total`); an empty `status` counts every member.
    /// Not available for direct messages.
    pub async fn room_member_total(&self, rid: &str, status: &[&str]) -> Result<u64> {
        let opts = RoomMembersOptions {
            count: Some(1),
            status: status.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        };
        Ok(self.room_members(rid, &opts).await?.total)
    }

    /// Type-specific members endpoint (`channels.members` / `groups.members` / `im.members`).
    pub async fn room_members_by_type(
        &self,
        rid: &str,
        room_type: RoomType,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<UserSummary>> {
        let prefix = match room_type {
            RoomType::Private => "groups",
            RoomType::Direct => "im",
            _ => "channels",
        };
        self.get_list(
            &format!("{prefix}.members"),
            &Query::new()
                .push("roomId", rid)
                .push("offset", offset)
                .push("count", count),
            "members",
        )
        .await
    }

    /// Delete a room (owner/admin).
    pub async fn rooms_delete(&self, rid: &str) -> Result<()> {
        self.post_ok("rooms.delete", &json!({ "roomId": rid }))
            .await
    }

    /// Create a discussion in `prid`.
    pub async fn rooms_create_discussion(
        &self,
        prid: &str,
        name: &str,
        reply: Option<&str>,
        users: &[&str],
    ) -> Result<Room> {
        self.rooms_create_discussion_from(prid, None, name, reply, users)
            .await
    }

    /// `rooms.createDiscussion` started from message `pmid` of the parent.
    pub async fn rooms_create_discussion_from(
        &self,
        prid: &str,
        pmid: Option<&str>,
        name: &str,
        reply: Option<&str>,
        users: &[&str],
    ) -> Result<Room> {
        let body = create_discussion_body(prid, pmid, name, reply, users);
        self.post_one("rooms.createDiscussion", &body, "discussion")
            .await
    }
}

/// Built by hand from the element ([`ServiceRecovery::from_value`]), not
/// through the subscription's gate.
impl Record for ServiceRecovery {
    fn from_element(v: Value) -> Element<Self> {
        match ServiceRecovery::from_value(v) {
            Ok(r) => Element::Kept(r, None),
            Err(RecoveryRefusal::Refused) => {
                tracing::debug!("service recovery: an id past its bound");
                Element::Refused
            }
            Err(RecoveryRefusal::Invalid) => {
                Element::Invalid(serde::de::Error::custom("not a subscription"))
            }
        }
    }
}

/// A service room or subscription whose `customFields` the gate dropped
/// cannot tell whether its marker is there: an error, never "gone".
fn readable(custom_fields_dropped: bool) -> Result<()> {
    if custom_fields_dropped {
        return Err(Error::ServiceDataUnreadable);
    }
    Ok(())
}

/// Body of `rooms.createDiscussion`.
fn create_discussion_body(
    prid: &str,
    pmid: Option<&str>,
    name: &str,
    reply: Option<&str>,
    users: &[&str],
) -> Value {
    let mut body = json!({ "prid": prid, "t_name": name, "users": users });
    if let Some(r) = reply {
        body["reply"] = Value::String(r.into());
    }
    if let Some(m) = pmid {
        body["pmid"] = Value::String(m.into());
    }
    body
}

/// A pattern for the server's database that finds `text` itself: the lists of
/// files take `name` as a pattern and escape nothing. A dot is left as it is:
/// it finds itself too, and so "report.pdf" is also found by a server that
/// escapes the name on its own.
fn plain_pattern(text: &str) -> String {
    let mut all = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\*+?()[]{}^$|".contains(c) {
            all.push('\\');
        }
        all.push(c);
    }
    all
}

#[cfg(test)]
mod discussion_tests {
    use super::*;

    #[test]
    fn a_files_name_is_asked_for_as_it_was_typed() {
        for (text, pattern) in [
            ("photo (1)", r"photo \(1\)"),
            ("c++", r"c\+\+"),
            (r"a*b?[2]{3}^$|\", r"a\*b\?\[2\]\{3\}\^\$\|\\"),
            ("report-2.pdf", "report-2.pdf"),
            ("отчёт 🎉", "отчёт 🎉"),
            ("", ""),
        ] {
            assert_eq!(plain_pattern(text), pattern);
        }
    }

    #[test]
    fn discussion_body_carries_the_parent_message() {
        let b = create_discussion_body("R", Some("M"), "topic", None, &["bob"]);
        assert_eq!(
            b,
            json!({"prid": "R", "pmid": "M", "t_name": "topic", "users": ["bob"]})
        );
        let b = create_discussion_body("R", None, "t", Some("hi"), &[]);
        assert_eq!(
            b,
            json!({"prid": "R", "t_name": "t", "users": [], "reply": "hi"})
        );
    }

    #[test]
    fn block_bodies() {
        assert_eq!(
            im_block_user_body("R", false),
            json!({"roomId": "R", "block": false})
        );
        assert_eq!(
            block_user_method("R", "U", true),
            ("blockUser", json!([{"rid": "R", "blocked": "U"}]))
        );
        assert_eq!(block_user_method("R", "U", false).0, "unblockUser");
        assert!((8, 6, 0) >= IM_BLOCK_USER_SINCE && (8, 5, 9) < IM_BLOCK_USER_SINCE);
    }
}
