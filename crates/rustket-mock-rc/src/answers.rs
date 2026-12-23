//! `POST /__mock/answer`: how a server answers the requests of the sign-in,
//! of the room list, of an open room, of a send and of the pictures from now
//! on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::json;

use crate::login;
use crate::mock_rc::{Gate, MockRc, Reply, Request, Take};
use crate::world::World;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum On {
    /// The three requests of the login options, asked for signed out.
    Options,
    Login,
    Code,
    Mail,
    Me,
    /// `rooms.get` and `subscriptions.get`, the first load's and later ones.
    Rooms,
    Avatars,
    History,
    Read,
    Sync,
    Info,
    Message,
    /// `chat.sendMessage`.
    Send,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum How {
    #[default]
    Ok,
    Hold,
    Cut,
    NotFound,
    /// The server failed.
    Error,
    /// Too many requests, once; then `Ok`.
    Limit,
    /// The server did what was asked, and the answer breaks off.
    Lost,
    /// The server says no.
    Refused,
}

/// How long the server asks for after too many requests.
const LIMIT_MS: i64 = 2_000;

/// How one kind of request is answered, and the gate its held ones wait for.
#[derive(Default)]
struct Kind {
    how: How,
    gate: Gate,
}

#[derive(Clone, Default)]
pub struct Answers(Arc<Mutex<HashMap<On, Kind>>>);

impl Answers {
    /// `world` lists every send, also one that its route never sees.
    pub fn install(mock: &MockRc, world: Option<World>) -> Self {
        let answers = Self::default();
        let all = answers.clone();
        mock.intercept(move |r| {
            let Some(on) = On::of(r) else {
                return Take::Route;
            };
            if let (On::Send, Some(world)) = (on, &world) {
                world.send_came(r);
            }
            all.take(on)
        });
        answers
    }

    /// Without `not-found` for a page and a send: the client takes a 404 that
    /// is not the API's for a server without the endpoint and asks an older
    /// method for the page instead; no server that the app knows is without
    /// the send.
    pub fn set(&self, on: On, how: How) -> Result<(), &'static str> {
        if matches!(on, On::History | On::Send) && how == How::NotFound {
            return Err("how must not be not-found for history or send");
        }
        if on != On::Send && matches!(how, How::Lost | How::Refused) {
            return Err("how must be lost or refused for send only");
        }
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = all.entry(on).or_default();
        kind.how = how;
        match how {
            How::Ok => std::mem::take(&mut kind.gate).open(),
            // A held send is in the room already: its answer breaks off.
            How::Cut | How::Lost if on == On::Send => std::mem::take(&mut kind.gate).cut(),
            _ => {}
        }
        Ok(())
    }

    fn take(&self, on: On) -> Take {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(kind) = all.get_mut(&on) else {
            return Take::Route;
        };
        Take::Instead(match kind.how {
            How::Ok => return Take::Route,
            How::Hold => return Take::Hold(kind.gate.clone()),
            How::Lost => return Take::Lose,
            How::Cut => Reply::cut(),
            How::Refused => failure(400, "error-not-allowed"),
            How::NotFound => Reply::not_found(),
            How::Error => failure(500, "Internal server error"),
            How::Limit => {
                kind.how = How::Ok;
                std::mem::take(&mut kind.gate).open();
                Reply::rate_limited(LIMIT_MS)
            }
        })
    }
}

/// The API's failure without a code.
pub fn failure(status: u16, error: &str) -> Reply {
    Reply::json(status, json!({"success": false, "error": error}))
}

impl On {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "options" => Self::Options,
            "login" => Self::Login,
            "code" => Self::Code,
            "mail" => Self::Mail,
            "me" => Self::Me,
            "rooms" => Self::Rooms,
            "avatars" => Self::Avatars,
            "history" => Self::History,
            "read" => Self::Read,
            "sync" => Self::Sync,
            "info" => Self::Info,
            "message" => Self::Message,
            "send" => Self::Send,
            _ => return None,
        })
    }

    fn of(r: &Request) -> Option<Self> {
        Some(match (r.method.as_str(), r.path.as_str()) {
            // A session reads the settings too, with its token.
            ("GET", "/api/info" | "/api/v1/settings.public" | "/api/v1/settings.oauth")
                if r.header("x-auth-token").is_none() =>
            {
                Self::Options
            }
            ("POST", "/api/v1/login") if login::has_code(r) => Self::Code,
            ("POST", "/api/v1/login") => Self::Login,
            ("POST", "/api/v1/users.2fa.sendEmailCode") => Self::Mail,
            ("GET", "/api/v1/me") => Self::Me,
            ("GET", "/api/v1/rooms.get" | "/api/v1/subscriptions.get") => Self::Rooms,
            ("GET", "/api/v1/rooms.history") => Self::History,
            ("POST", "/api/v1/subscriptions.read") => Self::Read,
            ("GET", "/api/v1/chat.syncMessages") => Self::Sync,
            ("GET", "/api/v1/rooms.info") => Self::Info,
            ("GET", "/api/v1/chat.getMessage") => Self::Message,
            ("POST", "/api/v1/chat.sendMessage") => Self::Send,
            ("GET", path) if path.starts_with("/avatar/") => Self::Avatars,
            _ => return None,
        })
    }
}

impl How {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "ok" => Self::Ok,
            "hold" => Self::Hold,
            "cut" => Self::Cut,
            "not-found" => Self::NotFound,
            "error" => Self::Error,
            "limit" => Self::Limit,
            "lost" => Self::Lost,
            "refused" => Self::Refused,
            _ => return None,
        })
    }
}
