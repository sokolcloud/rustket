//! The control server: a [`MockRc`] whose routes under `/__mock/` start the
//! other servers and act on them. Every answer is JSON, a refused call
//! `{"error": "…"}`.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::answers::{Answers, How, On};
use crate::mock_rc::{MockRc, Reply, Request};
use crate::push::Push;
use crate::scenes;
use crate::world::World;

#[derive(Clone)]
struct Server {
    mock: MockRc,
    answers: Answers,
    push: Push,
    /// `None`: a scene without rows of its own.
    world: Option<World>,
}

type List = fn(&World) -> Value;
type Change = fn(&World, &Request) -> Result<Value, &'static str>;

/// The servers started so far; a server's id is its place, counted from 1.
type Servers = Arc<Mutex<Vec<Server>>>;

pub fn start() -> MockRc {
    let control = MockRc::start();
    // A probe of the control server finds no Rocket.Chat.
    control.route(
        "GET",
        "/api/info",
        Reply::raw(404, "text/plain", "Not Found"),
    );

    let servers = Servers::default();
    let all = servers.clone();
    control.route_fn("POST", "/__mock/start", move |r| {
        let scene = r.query_param("scene").unwrap_or_default();
        let Some((mock, world)) = scenes::start(&scene) else {
            let names: Vec<_> = scenes::names().collect();
            let error = format!("unknown scene {scene:?}");
            return Reply::json(400, json!({"error": error, "scenes": names}));
        };
        let (url, user, token) = (mock.url(), mock.user(), token(&mock, world.as_ref()));
        let answers = Answers::install(&mock, world.clone());
        let push = Push::install(&mock);
        let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(Server {
            mock,
            answers,
            push,
            world,
        });
        let id = all.len();
        Reply::json(
            200,
            json!({"id": id, "url": url, "user": user, "token": token}),
        )
    });

    on_server(&control, &servers, "GET", "requests", |s, _| {
        let requests = s.mock.requests();
        let rows = requests
            .iter()
            .map(|r| json!({"method": r.method, "path": r.path, "query": without_text(r)}));
        Ok(rows.collect())
    });
    on_server(&control, &servers, "GET", "sockets", |s, _| {
        let spans = s.mock.ddp_spans();
        let live = spans.iter().filter(|(_, end)| end.is_none()).count();
        Ok(json!({"opened": spans.len(), "live": live}))
    });
    on_server(&control, &servers, "POST", "kill", |s, _| {
        s.mock.kill();
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "refuse", |s, r| {
        let on = match r.query_param("on").as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => return Err("on must be true or false"),
        };
        s.mock.refuse(on);
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "revoke", |s, _| {
        s.mock.accept_token(false);
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "force-logout", |s, _| {
        // In this order: the client that is told finds its token refused.
        s.mock.accept_token(false);
        // No session's id, as the server sends it when it ends them all.
        let event = format!("{}/force_logout", s.mock.user());
        s.mock.stream("stream-notify-user", &event, json!([null]));
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "answer", |s, r| {
        let param = |name| r.query_param(name).unwrap_or_default();
        let on = On::named(&param("on")).ok_or(
            "on must be options, login, code, mail, me, rooms, avatars, history, read, sync, \
             info, message, thread, threads, send, change, react, edit, delete, pin, star, \
             unread, follow, people, roles, member, role, mute, remove, ignore, block, \
             create, hide, report, file, media, confirm, fetch-keys, save-keys, reset-keys, \
             room-keys, suggest, find, directory, name, join, new-room, favorite, leave, \
             notify, status, statuses, search, provider, pinned, starred, mentioned, \
             room-files, discussions, team-rooms, invite, invite-link, room-settings, \
             archive, delete-room, reset-room-key, profile, avatar, policy or delete-account",
        )?;
        let how = How::named(&param("how")).ok_or(
            "how must be ok, hold, cut, not-found, error or limit, for a write, people and roles \
             lost or refused too",
        )?;
        let rid = r.query_param("rid").filter(|rid| !rid.is_empty());
        let after = match r.query_param("after") {
            None => 0,
            Some(n) => n.parse().map_err(|_| "after must be a whole number")?,
        };
        s.answers.set(on, rid, (how, after))?;
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "port", |s, r| {
        match r.query_param("open").as_deref() {
            Some("0") => s.mock.shut(),
            Some("1") => s.mock.reopen(),
            _ => return Err("open must be 0 or 1"),
        }
        Ok(json!({}))
    });
    on_server(&control, &servers, "POST", "setting", |s, r| {
        let key = r.query_param("key").unwrap_or_default();
        let value = r.query_param("value").unwrap_or_default();
        let number = value.parse::<u32>().ok();
        let value = match key.as_str() {
            "Message_MaxAllowedSize" => {
                let number = number.filter(|n| *n > 0);
                json!(number.ok_or("value must be a whole number from 1")?)
            }
            "Message_AllowEditing_BlockEditInMinutes"
            | "Message_AllowDeleting_BlockDeleteInMinutes" => {
                json!(number.ok_or("value must be a whole number from 0")?)
            }
            "Message_AllowEditing"
            | "Message_AllowDeleting"
            | "Message_AllowPinning"
            | "Message_AllowStarring"
            | "Message_ShowDeletedStatus"
            | "Threads_enabled"
            | "Favorite_Rooms"
            | "Accounts_AllowInvisibleStatusOption"
            | "Accounts_AllowUserStatusMessageChange"
            | "Accounts_AllowUserProfileChange"
            | "Accounts_AllowUsernameChange"
            | "Accounts_AllowRealNameChange"
            | "Accounts_AllowEmailChange"
            | "Accounts_AllowPasswordChange"
            | "Accounts_AllowUserAvatarChange"
            | "Accounts_AllowDeleteOwnAccount"
            | "Accounts_Password_Policy_Enabled"
            | "Accounts_Password_Policy_ForbidRepeatingCharacters"
            | "Accounts_Password_Policy_AtLeastOneLowercase"
            | "Accounts_Password_Policy_AtLeastOneUppercase"
            | "Accounts_Password_Policy_AtLeastOneNumber"
            | "Accounts_Password_Policy_AtLeastOneSpecialCharacter"
            | "FileUpload_Enabled"
            | "FileUpload_Enabled_Direct"
            | "E2E_Enable"
            | "E2E_Allow_Unencrypted_Messages"
            | "E2E_Enable_Encrypt_Files" => {
                let on = value.parse::<bool>();
                json!(on.map_err(|_| "value must be true or false")?)
            }
            "FileUpload_MaxFileSize"
            | "Accounts_Password_Policy_MinLength"
            | "Accounts_Password_Policy_MaxLength"
            | "Accounts_Password_Policy_ForbidRepeatingCharactersCount" => {
                let number = value.parse::<i64>().ok().filter(|n| *n >= -1);
                json!(number.ok_or("value must be a whole number from -1")?)
            }
            "FileUpload_MediaTypeWhiteList" | "FileUpload_MediaTypeBlackList" => json!(value),
            "FileUpload_Storage_Type" => {
                let grid = match value.as_str() {
                    "FileSystem" => false,
                    "GridFS" => true,
                    _ => return Err("value must be FileSystem or GridFS"),
                };
                let world = s.world.as_ref();
                let world = world.ok_or("this scene has no rows of its own")?;
                world.set_storage(grid);
                // No public setting: the app hears nothing.
                return Ok(json!({}));
            }
            "Accounts_Password_History_Enabled" => {
                let on = value.parse::<bool>();
                let on = on.map_err(|_| "value must be true or false")?;
                let world = s.world.as_ref();
                let world = world.ok_or("this scene has no rows of its own")?;
                world.set_history(on);
                // No public setting either.
                return Ok(json!({}));
            }
            "Search.Provider" => {
                if !matches!(value.as_str(), "defaultProvider" | "chatpalProvider") {
                    return Err("value must be defaultProvider or chatpalProvider");
                }
                json!(value)
            }
            "Search.defaultProvider.GlobalSearchEnabled" | "Message_AlwaysSearchRegExp" => {
                let on = value.parse::<bool>();
                let on = on.map_err(|_| "value must be true or false")?;
                let world = s.world.as_ref();
                let world = world.ok_or("this scene has no rows of its own")?;
                world.set_search(&key, on);
                // No public settings either.
                return Ok(json!({}));
            }
            _ => return Err("key must be a setting that --help names"),
        };
        s.mock.set_setting(&key, value.clone());
        let args = json!(["updated", {"_id": key, "value": value}]);
        s.mock
            .stream("stream-notify-all", "public-settings-changed", args);
        Ok(json!({}))
    });
    on_server(&control, &servers, "GET", "pushTokens", |s, _| {
        Ok(s.push.tokens())
    });
    on_server(&control, &servers, "POST", "pushServer", |s, r| {
        s.push.set_server(r)
    });
    let lists: [(&str, List); 12] = [
        ("reads", World::reads),
        ("sent", World::sent),
        ("changes", World::changes),
        ("members", World::members),
        ("reports", World::reports),
        ("uploads", World::uploads),
        ("downloads", World::downloads),
        ("plain", World::plain),
        ("joins", World::joins),
        ("made", World::made_rooms),
        ("writes", World::writes),
        ("searches", World::searches),
    ];
    for (name, list) in lists {
        on_server(&control, &servers, "GET", name, move |s, _| {
            let world = s.world.as_ref();
            Ok(list(world.ok_or("this scene has no rows of its own")?))
        });
    }
    let changes: [(&str, Change); 11] = [
        ("echo", World::set_echo),
        ("rooms", World::change_room),
        ("presence", World::change_presence),
        ("avatar", World::change_avatar),
        ("own", World::change_own),
        ("push", World::push),
        ("preference", World::set_preference),
        ("version", World::set_version),
        ("keys", World::change_keys),
        ("roomKey", World::change_room_key),
        ("factor", World::set_factor),
    ];
    for (name, change) in changes {
        on_server(&control, &servers, "POST", name, move |s, r| {
            let world = s.world.as_ref();
            change(world.ok_or("this scene has no rows of its own")?, r)
        });
    }
    control
}

/// The token for a session without a sign-in.
fn token(mock: &MockRc, world: Option<&World>) -> String {
    world.map_or_else(|| mock.new_token(), World::new_token)
}

/// Routes `/__mock/<name>?id=…` to `f` with the server of that id: 404 for an
/// id that names none, 400 for what `f` refuses.
fn on_server(
    control: &MockRc,
    servers: &Servers,
    method: &str,
    name: &str,
    f: impl Fn(&Server, &Request) -> Result<Value, &'static str> + Send + Sync + 'static,
) {
    let servers = servers.clone();
    control.route_fn(method, &format!("/__mock/{name}"), move |r| {
        let server = r
            .query_param("id")
            .and_then(|id| id.parse::<usize>().ok()?.checked_sub(1))
            .and_then(|i| {
                let all = servers.lock().unwrap_or_else(PoisonError::into_inner);
                all.get(i).cloned()
            });
        let Some(server) = server else {
            return Reply::json(404, json!({"error": "no server has this id"}));
        };
        match f(&server, r) {
            Ok(answer) => Reply::json(200, answer),
            Err(error) => Reply::json(400, json!({"error": error})),
        }
    });
}

/// The query of a request as it came, but for the text of a search.
fn without_text(r: &Request) -> String {
    if r.path != "/api/v1/chat.search" {
        return r.query.clone();
    }
    let all = r.query.split('&');
    let all = all.filter(|pair| !pair.starts_with("searchText="));
    all.collect::<Vec<_>>().join("&")
}
