//! The user's own status as Rocket.Chat 8.9.1 has it: `users.setStatus` and
//! `custom-user-status.list` (`api/v1/users.ts`,
//! `api/v1/custom-user-status.ts`, `ee/packages/presence`), and
//! `/__mock/presence` for the user. What was set stands in the user's record:
//! `/api/v1/me`, a login and `users.info` have it.
//!
//! When a status ends is compared with the machine's clock, as the app's is,
//! also in a scene with a clock of its own. Nothing happens when it comes:
//! the status stays until somebody sets another.
//!
//! Left out: the server's limit of 5 requests a minute, as all its limits
//! (`/__mock/answer` gives one); several complaints of a schema, as in
//! `joining`; a number or a boolean for a text, which the server takes;
//! `sort` and `query` of the list, which is by name.

use super::changes::{no, unfit};
use super::messages::param;
use super::threads::page_of;
use super::*;
use crate::answers::failure;

/// The longest status text, in UTF-16 units; a longer one is cut.
const MOST: usize = 120;
/// What goes with the status of a user who set none.
const FIELDS: [&str; 3] = ["statusText", "statusSource", "statusExpiresAt"];
const DEFAULT: &str = "statusDefault";

/// The workspace's own statuses, by their names.
const CUSTOM: [(&str, &str, &str); 2] = [
    ("demo-status-market", "At the market", "away"),
    (
        "demo-status-oven",
        "Minding the oven, please knock only when something is burning",
        "busy",
    ),
];

/// What the list of writes says of a `users.setStatus`, never its text.
pub(super) fn noted(sent: &Value) -> Value {
    let text = sent["message"].as_str();
    let until = sent["expiresAt"].as_str().and_then(time);
    json!({"status": sent["status"], "length": text.map(|text| text.encode_utf16().count()),
           "expiresAtMs": until.map(|at| at.timestamp_millis())})
}

/// `text` as the server keeps it: a character that the cut halves is U+FFFD.
fn kept(text: &str) -> String {
    let units: Vec<_> = text.trim().encode_utf16().take(MOST).collect();
    String::from_utf16_lossy(&units)
}

impl World {
    pub(super) fn route_own(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/users.setStatus", move |r| {
            let mut state = world.lock();
            if let Err(refusal) = state.set_status(&r.json()) {
                return *refusal;
            }
            let entry = state.writes.iter_mut().find(|(at, _)| *at == r.at);
            if let Some((_, entry)) = entry {
                entry["done"] = json!(true);
            }
            let news = state.status_news();
            let reply = Reply::json(200, json!({"success": true}));
            world.echoed(&state, reply, move |state| state.tell_status(&news))
        });
        mock.route_fn("GET", "/api/v1/custom-user-status.list", custom);
    }

    /// `POST /__mock/presence`.
    pub fn change_presence(&self, r: &Request) -> Result<Value, Refused> {
        let mut state = self.lock();
        let person = state.named(r)?;
        let status = r.query_param("status").and_then(|s| Status::named(&s));
        let status = status.ok_or("status must be online, away, busy or offline")?;
        let text = r.query_param("text");
        let until = match r.query_param("expires") {
            None => None,
            Some(at) => {
                let at = time(&at).filter(|at| *at > Utc::now());
                Some(at.ok_or("expires must be a time to come: 2026-12-21T12:30:00Z")?)
            }
        };
        let set = text.is_some() || until.is_some();
        if person != 0 {
            if set {
                return Err("text and expires are for the signed-in user alone");
            }
            let now = state.now();
            let p = &mut state.people[person];
            p.status = status;
            p.changed = Some(now);
            let u = p.user.clone();
            let text = Some(u.about().status).filter(|text| !text.is_empty());
            let name = Some(&u.name).filter(|name| !name.is_empty());
            let args = json!([[
                u.id,
                u.username,
                status as u8,
                text,
                name,
                ["user"],
                null,
                null
            ]]);
            let event = "user-status";
            state.mock.stream("stream-notify-logged", event, args);
            return Ok(json!({}));
        }
        if set {
            state.put_status(status, text.as_deref(), until);
        } else {
            let now = state.now();
            let p = &mut state.people[0];
            (p.status, p.changed) = (status, Some(now));
            if let Some(record) = state.record.as_object_mut() {
                record.retain(|key, _| key != DEFAULT && !FIELDS.contains(&&**key));
            }
        }
        state.tell_status(&state.status_news());
        Ok(json!({}))
    }
}

impl State {
    /// The checks in the server's order.
    fn set_status(&mut self, sent: &Value) -> Result<(), Box<Reply>> {
        const METHOD: &str = "users.setStatus";
        const KNOWN: [&str; 6] = [
            "status",
            "message",
            "expiresAt",
            "userId",
            "username",
            "user",
        ];
        let misfits = |what: &str| Err(unfit("invalid-params", what));
        for (key, value) in sent.as_object().into_iter().flatten() {
            if !KNOWN.contains(&&**key) {
                return misfits("must NOT have additional properties");
            }
            let may_be_null = matches!(&**key, "message" | "expiresAt");
            if !value.is_string() && !(may_be_null && value.is_null()) {
                return misfits("must be string");
            }
        }
        let asked = sent["status"].as_str();
        let status = asked.and_then(Status::named);
        if asked.is_some() && status.is_none() {
            return misfits("must be equal to one of the allowed values");
        }
        let text = sent["message"].as_str();
        // The schema lets a null through, the method's own check does not.
        let null = sent.get("message").is_some_and(Value::is_null);
        if null || (text.is_none() && status.is_none()) {
            let error = "Match error: Failed Match.OneOf, Match.Maybe or Match.Optional validation";
            return Err(failure(400, error).into());
        }
        // `isUserFromParams`: one name of the user's own is enough, an empty one
        // is none. For somebody else it takes a permission that nobody has here.
        let me = &self.people[0].user;
        let names = [
            ("userId", &me.id),
            ("username", &me.username),
            ("user", &me.username),
        ];
        let named = names.map(|(key, mine)| {
            let who = sent[key].as_str().filter(|who| !who.is_empty());
            who.map(|who| *who == **mine)
        });
        if named.contains(&Some(false)) && !named.contains(&Some(true)) {
            return Err(failure(403, "unauthorized").into());
        }
        let says = text.is_some_and(|text| !text.is_empty());
        if says && !self.is_on("Accounts_AllowUserStatusMessageChange") {
            let text = "Change status is not allowed";
            return Err(no("error-not-allowed", text, METHOD));
        }
        let until = match sent["expiresAt"].as_str().filter(|at| !at.is_empty()) {
            None => None,
            Some(at) => {
                let bad = |text| no("error-invalid-date", text, METHOD);
                let at = time(at).ok_or_else(|| bad("Invalid expiresAt date string"))?;
                if at <= Utc::now() {
                    return Err(bad("expiresAt must be a future date"));
                }
                Some(at)
            }
        };
        let status = status.unwrap_or_else(|| self.chosen());
        if status == Status::Offline && !self.is_on("Accounts_AllowInvisibleStatusOption") {
            let text = "Invisible status is disabled";
            return Err(no("error-status-not-allowed", text, METHOD));
        }
        self.put_status(status, text, until);
        Ok(())
    }

    /// The status that the user set last, else the one that is shown.
    pub(super) fn chosen(&self) -> Status {
        let set = self.record[DEFAULT].as_str().and_then(Status::named);
        let shown = Some(self.people[0].status).filter(|status| *status != Status::Offline);
        set.or(shown).unwrap_or(Status::Online)
    }

    /// Without `text` the old one stays; without `until` no end does. Online
    /// without a text, or with an empty one, is no status that was set: the
    /// text and the end go, also an end that came with it.
    pub(super) fn put_status(
        &mut self,
        status: Status,
        text: Option<&str>,
        until: Option<DateTime<Utc>>,
    ) {
        let now = self.now();
        let me = &mut self.people[0];
        (me.status, me.changed) = (status, Some(now));
        let more = json!({DEFAULT: status.name(), "statusSource": "manual"});
        merge(&mut self.record, &more);
        if let Some(text) = text {
            self.record["statusText"] = json!(kept(text));
        }
        if status == Status::Online && text.is_none_or(str::is_empty) {
            self.record["statusText"] = json!("");
            if let Some(record) = self.record.as_object_mut() {
                record.retain(|key, _| !matches!(&**key, "statusSource" | "statusExpiresAt"));
            }
            return;
        }
        match until {
            Some(at) => self.record["statusExpiresAt"] = json!(iso(at)),
            None => {
                let record = self.record.as_object_mut();
                record.map(|record| record.remove("statusExpiresAt"));
            }
        }
    }

    /// What the sockets hear of the user's status as it is now: the arguments
    /// of `userData` and of `user-status`.
    pub(super) fn status_news(&self) -> [Value; 2] {
        let Person { user, status, .. } = &self.people[0];
        let (mut diff, mut unset) = (json!({"status": status.name()}), json!({}));
        let mut all = FIELDS.map(|key| self.record[key].clone());
        if let Some(at) = all[2].as_str().and_then(time) {
            all[2] = json!({"$date": at.timestamp_millis()});
        }
        for (key, value) in FIELDS.iter().zip(&all) {
            // An empty text is told as none here, and as it is below.
            if value.is_null() || value == "" {
                unset[key] = json!(1);
            } else {
                diff[key] = value.clone();
            }
        }
        let change = json!({"type": "updated", "id": user.id, "diff": diff, "unset": unset});
        let [text, source, until] = all;
        let name = Some(&user.name).filter(|name| !name.is_empty());
        let code = *status as u8;
        let args = json!([[
            user.id,
            user.username,
            code,
            text,
            name,
            ["user"],
            source,
            until
        ]]);
        [json!([change]), args]
    }

    fn tell_status(&self, [change, args]: &[Value; 2]) {
        self.tell("userData", change.clone());
        let args = args.clone();
        self.mock
            .stream("stream-notify-logged", "user-status", args);
    }

    /// What `p` says of themselves now.
    pub(super) fn status_text<'a>(&'a self, p: &Person) -> &'a str {
        if p.user.id == self.people[0].user.id {
            self.record["statusText"].as_str().unwrap_or_default()
        } else {
            p.user.about().status
        }
    }
}

/// `GET custom-user-status.list`.
fn custom(r: &Request) -> Reply {
    let (offset, count) = match page_of(r) {
        Ok(page) => page,
        Err(refusal) => return *refusal,
    };
    let (id, name) = (param(r, "_id"), param(r, "name"));
    let name = name.unwrap_or_default().to_lowercase();
    let all = CUSTOM.iter().filter(|(of, text, _)| {
        id.as_ref().is_none_or(|id| id == of) && text.to_lowercase().contains(&name)
    });
    let all: Vec<_> = all.collect();
    let one = |(id, name, status): &&(&str, &str, &str)| {
        json!({"_id": id, "name": name, "statusType": status,
               "_updatedAt": "2026-12-01T08:00:00.000Z"})
    };
    let page: Vec<_> = all.iter().skip(offset).take(count).map(one).collect();
    Reply::json(
        200,
        json!({"statuses": page, "count": page.len(), "offset": offset, "total": all.len(),
               "success": true}),
    )
}
