//! What a started server holds. `demo` is the invented workspace of
//! `dev/seed-demo.sh`: pictures of it are public, so nothing real goes in.
//!
//! | Scene | What it is |
//! |---|---|
//! | `fixtures` | the mock's own defaults: alice's rooms; every login succeeds, with one and the same token, that of every server of these three |
//! | `empty` | the same without rooms |
//! | `wrong-password` | the same, the first login refused |
//! | `demo` | Maya Chen's workspace "Rustket Demo"; every login succeeds |
//! | `sign-in` | `demo` with the passwords below |
//! | `rooms` | `sign-in` with one room of every kind and mark, below |
//! | `many-rooms` | `sign-in` with 300 channels and 60 direct messages, below |
//! | `two-factor-app` | then a code of the app: `123456` or the backup code `ABCD-1234` |
//! | `two-factor-mail` | then a mailed code; the first login mails it |
//! | `two-factor-mail-old` | the mail is there already, valid 10 minutes from the first login |
//! | `two-factor-mail-expired` | the mail is there already, expired a minute before the first login |
//! | `two-factor-password` | then the password once more |
//! | `new-keys` | `sign-in` with encryption on; the user has no keys |
//! | `services` | `sign-in` with LDAP and the login services below |
//! | `services-modern` | the same with `Accounts_OAuth_Use_Modern_Flow` on, and one service more |
//! | `services-only` | `services` without the form |
//!
//! No login service and no page of a scene names an address outside 127.0.0.1.
//! For that the first three have the modern flow on as well: without it the app
//! itself knows the addresses of Google and GitHub. Their services open pages
//! that do not exist. The messages, rooms and profile of these three are
//! captured ones and do name others (`example.com`, `rocket.chat`,
//! `localhost:3000`): a test must not open a link of theirs.
//!
//! The rows of `rooms` (`rows.rs`). An id is `demo-` and the name, or what
//! stands here in brackets; times are UTC, of December 2026 unless said:
//!
//! | Name | Kind | Mark | Last message |
//! |---|---|---|---|
//! | engineering | channel | favourite, read | Sam, 21st 09:41 |
//! | design | channel | unread without a number | Inês, 21st 09:32 |
//! | releases | channel | 1 unread, mentions Maya | Leo, 21st 09:15 |
//! | announcements | channel, read-only | 1 unread, mentions everybody | Priya, 21st 09:05 |
//! | random | channel | notifications off, read | Tomás, 20th 11:50 |
//! | support | channel | notifications off, 2 unread, both mention Maya | Sam, 20th 10:00 |
//! | build-log | channel | 3 unread, but hides its unread state | Leo, 21st 08:00 |
//! | quiet-corner | channel | read | none; made on the 1st 08:00 |
//! | platform-team | private, encrypted | read | Tomás, 20th 15:20, a key nobody has |
//! | offsite | private | an invitation by Inês, which the server counts as 1 unread mention | none; made on the 1st 08:00 |
//! | Mobile (`demo-mobile`) | public team | read | Priya, 17th 14:00, the file roadmap.pdf |
//! | Board (`demo-board`) | private team | read | Maya, 16th 10:00 |
//! | Thread panel: one pane or two? (`demo-thread-panel`) | discussion in engineering | 2 unread threads | Inês, 21st 07:30 |
//! | Priya Raman (`demo-dm-priya`) | direct, online | 2 unread | Priya, 21st 11:20 |
//! | Leo Fischer (`demo-dm-leo`) | direct, busy | read | Leo, 19th 16:05 |
//! | Sam Okafor (`demo-dm-sam`) | direct, away | favourite, read | Sam, 18th 14:20, a picture |
//! | Tomás Novak (`demo-dm-tomas`) | direct, offline | read | Tomás, 3rd 15:45, a voice message |
//! | Leo Fischer, Priya Raman (`demo-dm-leo-priya`) | group direct | read | Leo joined, 30 November 2025 09:00 |
//!
//! `many-rooms` has the channels `room-001` to `room-300` (`demo-room-001` …)
//! and the direct messages `person-01` to `person-60` (`demo-dm-person-01` …),
//! all of them offline; the first is of 21 December 10:59, each a minute older
//! than the one before. Read, but for `room-080` with 1,234 unread. Special
//! characters are allowed in names: `room-010` and `room-020` are both shown as
//! "Release notes", `room-030` by 300 characters, `room-040` with U+202E in its
//! name, `room-050` by emoji alone, `room-060` in Cyrillic, `room-070` in Thai.
//!
//! What a server with rows of its own answers, that is every scene but
//! `fixtures` and `wrong-password` (`world.rs`). `/__mock/rooms`,
//! `/__mock/presence` and `/__mock/avatar` change it and tell the live sockets:
//!
//! | | |
//! |---|---|
//! | `rooms.get`, `subscriptions.get` | with `updatedSince` only rows whose `_updatedAt` is greater. A change is stamped with the real clock. The app asks from 30 seconds before the newest row it knows, so some rows come again |
//! | `remove` of `subscriptions.get` | the id of the **subscription** (`<rid>-sub`) of a room the user was removed from. In `rooms.get` such a room is only missing |
//! | `users.presence` with `ids` | those who are not offline; `full` false |
//! | with a `from` of less than 10 minutes ago | who changed since, the offline too, without the user; `full` false |
//! | with an older `from` or none | everybody who is not offline; `full` true |
//! | People | Maya is online. `demo` and the scenes on top of it: Priya online, Leo away. `rooms`: as above. The others are offline. In `empty` the user is `alice`; the people are there and can write into a room that a control added |
//! | `/api/v1/me`, the answer of a login | the user's status is the one of now |
//! | `chat.sendMessage` | the message as sent, with its mention when it begins with `@maya`; the rows do not change |
//! | `/avatar/<username>`, `/avatar/uid/<id>`, `/avatar/room/<rid>` | the server's SVG with one letter, a discussion's that of its parent. Leo has a PNG, Sam a 404 (but not in `empty`). Unlike the real server's they need no credentials |
//! | `rooms.history` | the room's last message and those of the controls, whatever part is asked for |
//!
//! What the sign-ins of Maya's workspace do, as Rocket.Chat 8.9.1 unless said
//! otherwise:
//!
//! | | |
//! |---|---|
//! | User name | any; the account is always Maya's |
//! | Password | `wrong` is refused, any other signs in (`demo`: `wrong` too), plain or as its SHA-256; it is checked before the code, and again with each code |
//! | Token | a new one for each login, good on its own server only; a logout revokes its own only. The token that `/__mock/start` gives comes from no login; it is good until a session made from its link signs out, or `revoke` or `force-logout` ends it: a test that needs it after that starts a new server |
//! | The code `123456` | the only right one; for a mail always that of the newest mail |
//! | A mailed code | valid 10 minutes (the server's default is an hour), works once |
//! | The answer that says a mail went out (`codeGenerated`) | names no expiry; the next refusal does (`codeExpires`) |
//! | An expired code | the first request that meets it is refused, `123456` too and uncounted, with the past expiry (more than five minutes after it: with a new mail), and deletes the code. The next login or code brings a new mail and is refused; then `123456` is right |
//! | The fifth wrong code of one mail | `totp-max-attempts` |
//! | The next code after it, or a login | the server mails a new code with its answer and refuses the code it was sent, `123456` too; then `123456` is right |
//! | `users.2fa.sendEmailCode` | always succeeds; a new mail, nothing counted yet. A login or a code after it names its expiry |
//! | After a sign-in with a mailed code | the mail of the scene is there again, as before the first login (a real server would mail a new one) |
//! | The backup code | works each time (a real one once), also without its dash, as the app sends it |
//! | The method `password` | a real server asks for it at protected calls only, never at a login; no method is listed as available |
//! | Encryption keys | the pair the app uploads is kept and given back, so a second sign-in finds keys: a server is good for one first sign-in. A second pair without `force` is refused |
//!
//! The login services (`services.rs`), in this order. Each page is headed
//! "Rustket Demo" and has the links named here in quotes:
//!
//! | Name, label | In `services` and `services-only` | In `services-modern` |
//! |---|---|---|
//! | `keycloak` "Company login" (custom OAuth) | `/oauth/authorize?…&state=…`: "Sign in" ends on `/_oauth/keycloak`, whose script opens the link with `type=oauth`; "Sign in by redirect" on a `302` with the same link; "Refuse" on a script that opens the link with `error=access_denied` | `/oauth/keycloak?loginClient=desktop`: "Sign in" goes by `/_oauth/keycloak` to `/home?loginCode=…`, whose script opens a token link |
//! | `saml` "Company SSO" | flagged `offerBrowserContinue`. `/_saml/authorize/demo-saml/<token>?loginClient=desktop`: "Sign in" ends on `/saml/<server's token>`, which signs the browser in to the web app and says "Welcome"; nothing comes back and every poll is refused | not flagged. The last page opens the link with `type=saml` and the server's token |
//! | `cas` "Library" | `/cas/login?service=<url>/_cas/<token>`: "Sign in" leads to `/_cas/<token>?ticket=…`, a page with nothing but `window.close()`; the next poll signs in | the same |
//! | `gitlab`, no label | as `keycloak` (`API_Gitlab_URL` is the server itself) | as `keycloak` |
//! | `departments`, a label of 60 letters | as `keycloak` | as `keycloak` |
//! | `unfinished` "Unfinished login", no client id | the app refuses to start it | the app starts it, `/oauth/unfinished` is a 404 |
//! | `hidden` "Hidden login" | `showButton` is false: never offered | the same |
//! | `popup` "Pop-up login", `loginStyle` `popup` | not there | the app opens the web app, as for "Sign in with browser" |
//!
//! The web app, `/home?loginClient=desktop`, in all three scenes:
//!
//! | | |
//! |---|---|
//! | "Sign in" | keeps a new session in `localStorage` and says "Welcome"; the script opens the token link and changes the address to `/home` 100 ms later |
//! | "Sign in with a pop-up" | `window.open` of `/oauth/popup`, which posts to its opener and closes; the opener then opens the token link and changes the address to `/home` at once. No session is kept, as in the real web app |
//! | "Sign in at another address" | opens a token link of `http://127.0.0.1:1`; no session is kept |
//! | With a session in `localStorage` | "Welcome" and the token link, without a tap, once the server says that the session is still good; one that was signed out is forgotten and the links are shown |
//! | Without `loginClient` | the same, but only a pop-up's or the other address's link is opened |
//! | `/oauth/popup`, opened by itself | a dead end: there is no opener to post to |
//! | The last pages of the modern OAuth and SAML logins | do not look at a stored session. By its source the real web app hands that one over there too (`useShareSessionWithOtherClients`), beside the login's own link; which comes first is not known, and the app ignores a token link while it waits for SAML |
//!
//! | What the server gave out | |
//! |---|---|
//! | Credentials of OAuth, SAML and CAS, a `loginCode` | good once; any other is refused as "No matching login attempt found", a poll before its time too |
//! | The token of a token link | that of the browser's session: a sign-out in the app ends both |
//! | `/__mock/answer` with `on=login` | holds and cuts these logins and polls too |
//! | `localStorage` | belongs to the address with its port: a new server has a browser that never signed in, also on the port of an earlier one, whose sessions it refuses |

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::avatars::Look;
use crate::login::{self, Factor, OldMail};
use crate::mock_rc::{MockRc, Reply, Request, TOKEN, UID, fixture};
use crate::rows::{
    self, INES, LEO, MAYA, Mention, PRIYA, Row, SAM, TOMAS, User, What, mention_before, merge,
    message,
};
use crate::services;
use crate::world::{Start, Status, World};

/// Fills a server; `None` for a scene without rows of its own.
type Setup = fn(&MockRc) -> Option<World>;

const SCENES: [(&str, Setup); 16] = [
    ("fixtures", |m| {
        fixtures(m);
        None
    }),
    ("demo", |m| Some(demo(m))),
    ("empty", |m| Some(empty(m))),
    ("wrong-password", |m| {
        wrong_password(m);
        None
    }),
    ("sign-in", |m| sign_in(m, Factor::None)),
    ("rooms", |m| {
        let statuses = vec![
            (PRIYA, Status::Online),
            (LEO, Status::Busy),
            (SAM, Status::Away),
        ];
        let world = workspace(m, rows::rooms(), statuses, vec![], false);
        with_form(m, &world, Factor::None);
        Some(world)
    }),
    ("many-rooms", |m| {
        let people = (1..=60).map(rows::person).collect();
        let world = workspace(m, rows::many_rooms(), vec![], people, true);
        with_form(m, &world, Factor::None);
        Some(world)
    }),
    ("two-factor-app", |m| sign_in(m, Factor::App)),
    ("two-factor-mail", |m| {
        sign_in(m, Factor::Mail(OldMail::None))
    }),
    ("two-factor-mail-old", |m| {
        sign_in(m, Factor::Mail(OldMail::Valid))
    }),
    ("two-factor-mail-expired", |m| {
        sign_in(m, Factor::Mail(OldMail::Expired))
    }),
    ("two-factor-password", |m| sign_in(m, Factor::Password)),
    ("new-keys", new_keys),
    ("services", |m| with_services(m, false)),
    ("services-modern", |m| with_services(m, true)),
    ("services-only", |m| {
        let world = with_services(m, false);
        m.set_setting("Accounts_ShowFormLogin", json!(false));
        world
    }),
];

pub fn names() -> impl Iterator<Item = &'static str> {
    SCENES.iter().map(|(name, _)| *name)
}

/// A new server with the scene `name`; `None` when there is no such scene.
pub fn start(name: &str) -> Option<(MockRc, Option<World>)> {
    let (_, setup) = SCENES.iter().find(|(n, _)| *n == name)?;
    let mock = MockRc::start();
    let world = setup(&mock);
    Some((mock, world))
}

/// The mock's defaults, with every address of its login services on the mock.
fn fixtures(mock: &MockRc) {
    let mut answer: Value =
        serde_json::from_str(&fixture("settings_oauth.json")).unwrap_or_default();
    let services = answer["services"].as_array_mut().into_iter().flatten();
    for value in services.flat_map(|s| s.as_object_mut().into_iter().flatten()) {
        if let Some(url) = value.1.as_str().and_then(|v| url::Url::parse(v).ok())
            && matches!(url.scheme(), "http" | "https")
        {
            *value.1 = json!(format!("{}{}", mock.url(), url.path()));
        }
    }
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, answer));
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
}

/// Signed in, no rooms.
fn empty(mock: &MockRc) -> World {
    fixtures(mock);
    let start = Start {
        me: rows::user(UID, "alice", "Alice"),
        record: serde_json::from_str(&fixture("me.json")).unwrap_or_default(),
        others: vec![LEO, PRIYA, TOMAS, INES, SAM],
        rows: vec![],
        statuses: vec![],
        looks: vec![],
        special_names: false,
    };
    let world = World::install(mock, start);
    let state = world.clone();
    mock.route_fn("POST", "/api/v1/login", move |_| accept(TOKEN, &state));
    world
}

/// The first sign-in is refused, the next ones succeed.
fn wrong_password(mock: &MockRc) {
    fixtures(mock);
    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
}

/// [`demo`], whose login refuses the wrong password and asks for `factor`.
fn sign_in(mock: &MockRc, factor: Factor) -> Option<World> {
    let world = demo(mock);
    with_form(mock, &world, factor);
    Some(world)
}

fn with_form(mock: &MockRc, world: &World, factor: Factor) {
    let (server, state) = (mock.clone(), world.clone());
    login::install(mock, "maya", factor, None, move || {
        accept(&server.new_token(), &state)
    });
}

/// [`sign_in`] with LDAP and the login services.
fn with_services(mock: &MockRc, modern: bool) -> Option<World> {
    let world = demo(mock);
    let browser = Some(services::install(mock, modern));
    let (server, state) = (mock.clone(), world.clone());
    login::install(mock, "maya", Factor::None, browser, move || {
        accept(&server.new_token(), &state)
    });
    Some(world)
}

/// [`sign_in`] on a server with encryption, for a user without keys.
fn new_keys(mock: &MockRc) -> Option<World> {
    let world = sign_in(mock, Factor::None);
    mock.set_setting("E2E_Enable", json!(true));
    let ok = json!({"success": true});
    // `public_key` and `private_key`, as uploaded.
    let keys = Arc::new(Mutex::new(ok.clone()));
    let held = keys.clone();
    mock.route_fn("GET", "/api/v1/e2e.fetchMyKeys", move |_| {
        let keys = held.lock().unwrap_or_else(PoisonError::into_inner);
        Reply::json(200, keys.clone())
    });
    let done = ok.clone();
    mock.route_fn(
        "POST",
        "/api/v1/e2e.setUserPublicAndPrivateKeys",
        move |r| {
            let sent = r.json();
            let mut keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
            if keys["private_key"].is_string() && sent["force"] != true {
                let error = "Keys already set [error-keys-already-set]";
                let details = json!({"method": "e2e.setUserPublicAndPrivateKeys"});
                let body = json!({"success": false, "error": error,
                              "errorType": "error-keys-already-set", "details": details});
                return Reply::json(400, body);
            }
            for name in ["public_key", "private_key"] {
                keys[name] = sent[name].clone();
            }
            Reply::json(200, done.clone())
        },
    );
    let path = "/api/v1/e2e.requestSubscriptionKeys";
    mock.route("POST", path, Reply::json(200, ok));
    world
}

/// Maya, in the shape of the fixtures.
fn maya(mock: &MockRc) -> Value {
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap_or_default();
    me["_id"] = json!(MAYA.id);
    me["username"] = json!(MAYA.username);
    me["name"] = json!(MAYA.name);
    me["email"] = json!("maya@demo.rustket.local");
    me["emails"] = json!([{"address": "maya@demo.rustket.local", "verified": true}]);
    me["avatarUrl"] = json!(format!("{}/avatar/maya", mock.url()));
    me
}

/// The answer of a login that succeeds.
fn accept(token: &str, world: &World) -> Reply {
    let me = world.me();
    let mut login: Value = serde_json::from_str(&fixture("login_success.json")).unwrap_or_default();
    login["data"]["userId"] = me["_id"].clone();
    login["data"]["authToken"] = json!(token);
    login["data"]["me"] = me;
    Reply::json(200, login)
}

fn demo(mock: &MockRc) -> World {
    let statuses = vec![(PRIYA, Status::Online), (LEO, Status::Away)];
    workspace(mock, rows::demo(), statuses, vec![], false)
}

/// Maya's workspace with these rows, the statuses of those who are not
/// offline and `more` people.
fn workspace(
    mock: &MockRc,
    rows: Vec<Row>,
    statuses: Vec<(User, Status)>,
    more: Vec<User>,
    special_names: bool,
) -> World {
    mock.set_user(&MAYA.id);
    // The one that every server knows.
    mock.drop_token(TOKEN);
    let server = mock.clone();
    mock.route_fn("POST", "/api/v1/logout", move |r| {
        server.drop_token(r.header("x-auth-token").unwrap_or_default());
        let message = "You've been logged out!";
        Reply::json(
            200,
            json!({"status": "success", "data": {"message": message}}),
        )
    });
    // Encryption is off, as on the dev server: the encrypted room is shown as
    // one, and no error about keys the mock does not have. Said, not left out:
    // the core takes a missing `E2E_Enable` as settings not loaded yet.
    for (id, value) in [
        ("E2E_Enable", json!(false)),
        ("Site_Name", json!("Rustket Demo")),
        ("Site_Url", json!(mock.url())),
        ("UI_Use_Real_Name", json!(true)),
        (
            "UI_Allow_room_names_with_special_chars",
            json!(special_names),
        ),
    ] {
        mock.set_setting(id, value);
    }

    let mut others = vec![LEO, PRIYA, TOMAS, INES, SAM];
    others.extend(more);
    let start = Start {
        me: MAYA,
        record: maya(mock),
        others,
        rows,
        statuses,
        looks: vec![(LEO, Look::Png), (SAM, Look::NotFound)],
        special_names,
    };
    let world = World::install(mock, start);
    let (server, state) = (mock.clone(), world.clone());
    mock.route_fn("POST", "/api/v1/login", move |_| {
        accept(&server.new_token(), &state)
    });

    // The defaults would answer another workspace's messages and sign-in
    // buttons.
    let none = json!({"result": {"updated": [], "deleted": []}, "success": true});
    mock.route("GET", "/api/v1/chat.syncMessages", Reply::json(200, none));
    // A second apart: the app orders messages of one time by their random ids.
    let count = AtomicU32::new(0);
    mock.route_fn("POST", "/api/v1/chat.sendMessage", move |r: &Request| {
        let n = count.fetch_add(1, Ordering::Relaxed);
        let at = format!("2026-12-21T10:{:02}:{:02}.000Z", n / 60 % 60, n % 60);
        let sent = &r.json()["message"];
        let text = sent["msg"].as_str().unwrap_or_default();
        let rid = sent["rid"].as_str().unwrap_or_default();
        let mut m = message("", rid, &MAYA, &at, &What::Text(text));
        if let Some(rest) = text.strip_prefix("@maya")
            && !rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            mention_before(&mut m, Mention::Me, &MAYA, rest);
        }
        merge(&mut m, sent);
        Reply::json(200, json!({"message": m, "success": true}))
    });
    let none = json!({"services": [], "success": true});
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, none));
    world
}
