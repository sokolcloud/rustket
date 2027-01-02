//! The lists behind a room's page as Rocket.Chat 8.9.1 gives them:
//! `chat.getPinnedMessages`, `chat.getStarredMessages`,
//! `chat.getMentionedMessages`, `chat.getDiscussions` (`api/v1/chat.ts`,
//! `api/lib/messages.ts`), `channels.files`, `groups.files` and `im.files`
//! (`api/v1/channels.ts`, `groups.ts`, `im.ts`) and `teams.listRooms`
//! (`api/v1/teams.ts`, `services/team/service.ts`). Compared with an 8.9.4.
//!
//! As there, whatever a phone may expect: the pinned messages come in the
//! order in which they were written, the oldest first, and a `sort` of theirs
//! is ignored; the filter of a team's rooms looks at `name` alone.
//!
//! Left out: several complaints of a schema, of which the mock has the first
//! alone but for the one that asks for a room; `query` and `fields`, which the
//! server ignores by default; `type` of `teams.listRooms`; a `name` of a file
//! that is more than [`Pattern`] can run (a 400 in the mock's own words); the
//! thumbnails, which the server leaves out too.

use super::changes::unfit;
use super::finding::order;
use super::messages::{MOST, param, readable, refused, thrown};
use super::query::{BEYOND, Pattern, Unread};
use super::threads::PAGE;
use super::*;
use crate::answers::failure;

type Answer = Result<Reply, Box<Reply>>;
/// A field and whether it ascends.
type Sort = Vec<(String, bool)>;

const PAGED: [&str; 2] = ["offset", "count"];

fn misfit(what: &str) -> Box<Reply> {
    unfit("error-invalid-params", what)
}

fn missing(name: &str) -> String {
    format!("must have required property '{name}'")
}

fn plainly_refused() -> Box<Reply> {
    failure(400, "error-not-allowed").into()
}

/// Whether the query has nothing but `known` and the two of a page, with
/// numbers in those.
pub(super) fn only(r: &Request, known: &[&str]) -> Result<(), Box<Reply>> {
    for (key, value) in form_urlencoded::parse(r.query.as_bytes()) {
        if PAGED.contains(&&*key) {
            if value.parse::<f64>().is_err() {
                return Err(misfit("must be number"));
            }
        } else if !known.contains(&&*key) {
            return Err(misfit("must NOT have additional properties"));
        }
    }
    Ok(())
}

/// The value of a key that the query must have; it may be empty.
pub(super) fn needed(r: &Request, name: &str) -> Result<String, Box<Reply>> {
    r.query_param(name).ok_or_else(|| misfit(&missing(name)))
}

/// Exactly one of two keys.
fn one_of(r: &Request, names: [&str; 2]) -> Result<(), Box<Reply>> {
    let one = "must match exactly one schema in oneOf";
    let there = names.map(|name| r.query_param(name).is_some());
    match there {
        [false, false] => {
            let [a, b] = names.map(missing);
            Err(misfit(&format!("{a}\n {b}\n {one}")))
        }
        [true, true] => Err(misfit(one)),
        _ => Ok(()),
    }
}

/// `offset` as it was sent, and how many rows `count` asks for
/// (`getPaginationItems.ts`). The database takes one below 0 as the number
/// above it.
pub(super) fn paged(r: &Request) -> (i64, usize) {
    let number = |name| param(r, name).and_then(|v| v.parse::<f64>().ok());
    let count = number("count").map(|n| n as i64).filter(|n| *n != 0);
    let count = count.map_or(PAGE, |n| {
        let most = i64::try_from(MOST).unwrap_or(i64::MAX);
        usize::try_from(n.min(most).unsigned_abs()).unwrap_or(MOST)
    });
    (number("offset").map_or(0, |n| n as i64), count)
}

/// The `sort` of `r` (`parseJsonQuery.ts`).
fn sort_of(r: &Request) -> Result<Option<Sort>, Box<Reply>> {
    let Some(sort) = param(r, "sort") else {
        return Ok(None);
    };
    let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_str(&sort).ok();
    let all = parsed.into_iter().flatten();
    let all = all.map(|(key, way)| match way.as_i64() {
        Some(1) => Some((key, true)),
        Some(-1) => Some((key, false)),
        _ => None,
    });
    let all: Option<Sort> = all.collect();
    all.filter(|all| !all.is_empty()).map(Some).ok_or_else(|| {
        let text = format!("Invalid sort parameter provided: \"{sort}\"");
        let details = json!({"helperMethod": "parseJsonQuery"});
        thrown("error-invalid-sort", &text, details).into()
    })
}

/// The page of `all` that `r` asks for, under `key`; without `sort` in the
/// order they have.
fn page(r: &Request, key: &str, mut all: Vec<Value>, sort: &[(String, bool)]) -> Answer {
    let (offset, count) = paged(r);
    let Ok(skip) = usize::try_from(offset) else {
        return Err(failure(400, "BSON field 'skip' value must be >= 0").into());
    };
    all.sort_by(|a, b| {
        let by = sort.iter().map(|(key, ascending)| {
            let order = order(&a[key], &b[key]);
            if *ascending { order } else { order.reverse() }
        });
        by.fold(std::cmp::Ordering::Equal, std::cmp::Ordering::then)
    });
    let total = all.len();
    let page: Vec<_> = all.into_iter().skip(skip).take(count).collect();
    let mut answer = json!({"count": page.len(), "offset": offset, "total": total,
                            "success": true});
    answer[key] = json!(page);
    Ok(Reply::json(200, answer))
}

fn newest() -> Sort {
    vec![("ts".into(), false)]
}

/// Whether the message is pinned. Only this list leaves the removed ones out:
/// one that the user has starred stays so, and one that is removed mentions
/// nobody.
fn is_pinned(m: &Value) -> bool {
    m["pinned"] == true && m["t"] != "rm"
}

fn hidden(m: &Value) -> bool {
    m["_hidden"] == true
}

/// Whether the message mentions the user.
fn mentions(m: &Value, me: &User) -> bool {
    let mut all = m["mentions"].as_array().into_iter().flatten();
    all.any(|one| one["username"] == *me.username)
}

/// Whether the user has starred the message.
pub(super) fn is_starred(m: &Value, me: &User) -> bool {
    let mut all = m["starred"].as_array().into_iter().flatten();
    all.any(|one| one["_id"] == *me.id)
}

fn holds(m: &Value, f: &File) -> bool {
    let mut all = m["files"].as_array().into_iter().flatten();
    all.any(|one| one["_id"] == *f.id)
}

impl World {
    pub(super) fn route_lists(&self, mock: &MockRc) {
        type List = fn(&State, &Request) -> Answer;
        let lists: [(&str, List); 8] = [
            ("chat.getPinnedMessages", State::pinned),
            ("chat.getStarredMessages", State::starred),
            ("chat.getMentionedMessages", State::mentioned),
            ("chat.getDiscussions", State::discussions),
            ("channels.files", State::channel_files),
            ("groups.files", State::group_files),
            ("im.files", State::direct_files),
            ("teams.listRooms", State::team_rooms),
        ];
        for (name, list) in lists {
            let world = self.clone();
            mock.route_fn("GET", &format!("/api/v1/{name}"), move |r| {
                list(&world.lock(), r).unwrap_or_else(|refusal| *refusal)
            });
        }
    }
}

impl State {
    /// The room of a list of messages, if the user may read it.
    fn list_of(&self, r: &Request, known: &[&str]) -> Result<Option<&Row>, Box<Reply>> {
        let rid = needed(r, "roomId")?;
        if rid.is_empty() {
            return Err(misfit("must NOT have fewer than 1 characters"));
        }
        only(r, known)?;
        Ok(self.room(&rid).filter(|row| readable(row)))
    }

    fn pinned(&self, r: &Request) -> Answer {
        let Some(row) = self.list_of(r, &["roomId", "sort"])? else {
            return Err(refused("error-not-allowed", "Not allowed").into());
        };
        let all = row.messages.iter();
        let all = all.filter(|m| !hidden(m) && is_pinned(m));
        page(r, "messages", all.cloned().collect(), &[])
    }

    fn starred(&self, r: &Request) -> Answer {
        self.own_messages(r, is_starred)
    }

    fn mentioned(&self, r: &Request) -> Answer {
        self.own_messages(r, mentions)
    }

    fn own_messages(&self, r: &Request, of: fn(&Value, &User) -> bool) -> Answer {
        let row = self.list_of(r, &["roomId", "sort"])?;
        let sort = sort_of(r)?.unwrap_or_else(newest);
        let row = row.ok_or_else(plainly_refused)?;
        let me = &self.people[0].user;
        let all = row.messages.iter().filter(|m| !hidden(m) && of(m, me));
        page(r, "messages", all.cloned().collect(), &sort)
    }

    /// The messages that the server writes for the discussions of a room.
    fn discussions(&self, r: &Request) -> Answer {
        let row = self.list_of(r, &["roomId", "text"])?;
        let row = row.ok_or_else(plainly_refused)?;
        let text = param(r, "text").unwrap_or_default().to_lowercase();
        let says = |m: &&Value| {
            let msg = m["msg"].as_str().unwrap_or_default();
            m["drid"].is_string() && msg.to_lowercase().contains(&text)
        };
        let all = row.messages.iter().filter(says);
        page(r, "messages", all.cloned().collect(), &newest())
    }

    fn channel_files(&self, r: &Request) -> Answer {
        fits_files(r, "roomName", false)?;
        let row = self.file_room(r).filter(|row| row.room["t"] == "c");
        let row = row.ok_or_else(|| no_such("channel"))?;
        self.files_of(r, row)
    }

    fn group_files(&self, r: &Request) -> Answer {
        // The only one of the three whose schema lets other keys through.
        fits_files(r, "roomName", true)?;
        let row = self.file_room(r);
        let row = row.filter(|row| row.room["t"] == "p" && row.sub.is_some());
        let row = row.ok_or_else(|| no_such("group"))?;
        self.files_of(r, row)
    }

    fn direct_files(&self, r: &Request) -> Answer {
        fits_files(r, "username", false)?;
        sort_of(r)?;
        let row = self.file_room(r).filter(|row| row.room["t"] == "d");
        let row = row.ok_or_else(|| {
            let kind = "invalid-channel";
            let refusal =
                json!({"success": false, "error": "[invalid-channel]", "errorType": kind});
            Box::new(Reply::json(400, refusal))
        })?;
        self.files_of(r, row)
    }

    fn file_room(&self, r: &Request) -> Option<&Row> {
        match param(r, "roomId") {
            Some(rid) => self.room(&rid),
            None => {
                let name = param(r, "roomName")?;
                self.rows.iter().find(|row| row.room["name"] == name)
            }
        }
    }

    fn files_of(&self, r: &Request, row: &Row) -> Answer {
        let sort = sort_of(r)?.unwrap_or_else(|| vec![("name".into(), true)]);
        let name = param(r, "name").map(|name| Pattern::of_database(&name));
        let name = name.transpose().map_err(|unread| {
            let text = match unread {
                Unread::Refused(why) => format!("Regular expression is invalid: {why}"),
                Unread::Beyond | Unread::Broken => BEYOND.to_owned(),
            };
            failure(400, &text)
        })?;
        let confirmed = param(r, "onlyConfirmed").as_deref() == Some("true");
        let group = param(r, "typeGroup");
        let of_room = self.files.iter().filter(|f| f.rid == row.rid());
        // That of a removed message with replies is kept, and hidden.
        let gone = |f: &&File| {
            let m = row.messages.iter().find(|m| holds(m, f));
            m.is_some_and(|m| m["t"] == "rm")
        };
        let all = of_room.filter(|f| !f.id.ends_with("-thumb") && !gone(f));
        let all = all.map(|f| self.upload_record(f, row));
        let all = all.filter(|f| {
            let called = f["name"].as_str().unwrap_or_default();
            name.as_ref().is_none_or(|name| name.is_in(called))
                && group.as_ref().is_none_or(|group| f["typeGroup"] == **group)
                && !(confirmed && f.get("expiresAt").is_some())
        });
        page(r, "files", all.collect(), &sort)
    }

    /// The file as the server keeps it: sent by the author of its first message
    /// when that was written. One without a message waits for a day.
    fn upload_record(&self, f: &File, row: &Row) -> Value {
        let m = row.messages.iter().find(|m| holds(m, f));
        let came = || {
            let mut all = self.uploads.iter().map(|(_, entry)| entry);
            let entry = all.find(|entry| entry["file"] == *f.id)?;
            let at = DateTime::from_timestamp_millis(entry["atMs"].as_i64()?)?;
            Some(at + self.shift.unwrap_or_default())
        };
        let said = m.and_then(|m| m["ts"].as_str()).and_then(time);
        let at = said.or_else(came).unwrap_or_default();
        let me = || self.people[0].user.json();
        let user = m.map_or_else(me, |m| m["u"].clone());
        let (address, url) = (f.address(), self.mock.url());
        let stored = address.replacen("/file-upload/", "/ufs/GridFS:Uploads/", 1);
        let group = f.mime.split('/').next().unwrap_or_default();
        let mut all = json!({
            "_id": f.id, "name": f.name, "size": f.content.len(), "type": f.mime, "rid": f.rid,
            "userId": user["_id"], "content": f.about, "store": "GridFS:Uploads",
            "_updatedAt": iso(at), "complete": true, "etag": f.id, "path": address,
            "progress": 1, "uploadedAt": iso(at), "uploading": false,
            "url": format!("{url}{stored}"), "typeGroup": group, "user": user,
        });
        if m.is_none() {
            all["expiresAt"] = json!(iso(at + TimeDelta::days(1)));
        }
        if let Some((format, (width, height))) = f.picture {
            let size = json!({"width": width, "height": height});
            all["identify"] = json!({"format": format, "size": size, "pages": null});
        }
        let a = m.map(|m| &m["attachments"][0]).unwrap_or(&Value::Null);
        let said = ["description", "image_alt"].map(|key| &a[key]);
        if let Some(text) = said.into_iter().find(|v| v.is_string()) {
            all["description"] = text.clone();
        }
        all
    }

    fn team_rooms(&self, r: &Request) -> Answer {
        one_of(r, ["teamId", "teamName"])?;
        only(r, &["teamId", "teamName", "filter", "type", "sort"])?;
        let id = param(r, "teamId").map(|id| json!(id));
        let name = param(r, "teamName");
        let team = match (id, name) {
            (Some(id), _) => self.team(&id),
            (None, Some(name)) => {
                let mut all = self.rows.iter().filter(|row| row.room["teamMain"] == true);
                all.find(|row| row.room["name"] == name)
            }
            _ => None,
        };
        let id = team.and_then(|team| team.room["teamId"].as_str());
        let filter = param(r, "filter").unwrap_or_default();
        page(
            r,
            "rooms",
            self.rooms_of_team(id.unwrap_or_default(), &filter)?,
            &[],
        )
    }

    /// The rooms of a team that the user is told of, if they may see it.
    fn rooms_of_team(&self, id: &str, filter: &str) -> Result<Vec<Value>, Box<Reply>> {
        let team = self.team(&json!(id));
        let team = team.ok_or_else(|| failure(400, "team-does-not-exist"))?;
        let may = |permission| {
            let role = team.sub.as_ref().unwrap_or(&Value::Null);
            self.may_as(permission, &self.record) || self.may_as(permission, role)
        };
        if team.room["t"] == "p" && team.sub.is_none() && !may("view-all-teams") {
            return Err(failure(400, "user-not-on-private-team").into());
        }
        let filter = filter.to_lowercase();
        let every = may("view-all-team-channels");
        let all = self.rows.iter().filter(|row| {
            let (room, name) = (&row.room, row.room["name"].as_str().unwrap_or_default());
            room["teamId"] == team.room["teamId"]
                && room["teamMain"].is_null()
                && name.to_lowercase().contains(&filter)
                && (every || row.sub.is_some() || room["t"] == "c")
        });
        Ok(all.map(|row| row.room.clone()).collect())
    }
}

/// The schema of the three. `other`: the second way to name the room.
fn fits_files(r: &Request, other: &str, more: bool) -> Result<(), Box<Reply>> {
    one_of(r, ["roomId", other])?;
    let known = [
        "roomId",
        other,
        "sort",
        "name",
        "typeGroup",
        "query",
        "onlyConfirmed",
    ];
    if !more {
        only(r, &known)?;
    }
    let confirmed = param(r, "onlyConfirmed");
    if !matches!(confirmed.as_deref(), None | Some("true" | "false")) {
        return Err(misfit("must be boolean"));
    }
    Ok(())
}

fn no_such(what: &str) -> Box<Reply> {
    let text =
        format!("The required \"roomId\" or \"roomName\" param provided does not match any {what}");
    refused("error-room-not-found", &text).into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::rows::{LEO, MAYA};

    /// Nobody else stars a message in a scene.
    #[test]
    fn a_star_is_the_one_of_the_user() {
        let all = |ids: &[&str]| {
            let all: Vec<_> = ids.iter().map(|id| json!({"_id": id})).collect();
            json!({"starred": all})
        };
        let (me, other) = (&*MAYA.id, &*LEO.id);
        assert!(is_starred(&all(&[other, me]), &MAYA));
        assert!(!is_starred(&all(&[other]), &MAYA));
        assert!(!is_starred(&all(&[]), &MAYA));
    }

    /// No scene has a team whose owner looks at the rooms of others, nor one
    /// seen by an administrator alone.
    #[test]
    fn who_owns_a_team_is_told_of_all_its_rooms() {
        let main = || Row::new("p", "crewhouse", 2).room(&json!({"teamId": "t", "teamMain": true}));
        let seen = |main: Row| {
            let of_team = json!({"teamId": "t"});
            let rows = vec![
                main,
                Row::channel("open").room(&of_team).left(),
                Row::new("p", "closed", 2).room(&of_team).left(),
            ];
            let world = World::with(rows, false);
            world.allow(&[
                ("view-all-teams", &["admin"]),
                ("view-all-team-channels", &["admin", "owner"]),
            ]);
            world
        };
        let count = |world: &World| world.lock().rooms_of_team("t", "").map(|all| all.len());
        assert_eq!(count(&seen(main())).ok(), Some(1));
        let owned = main().sub(&json!({"roles": ["owner"]}));
        assert_eq!(count(&seen(owned)).ok(), Some(2));
        let outside = seen(main().left());
        assert!(count(&outside).is_err());
        outside.lock().record["roles"] = json!(["admin"]);
        assert_eq!(count(&outside).ok(), Some(2));
    }
}
