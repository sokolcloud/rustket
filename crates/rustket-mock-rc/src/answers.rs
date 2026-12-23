//! `POST /__mock/answer`: how a server answers the requests of the sign-in,
//! of the room list, of an open room and of the pictures from now on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::json;

use crate::login;
use crate::mock_rc::{Gate, MockRc, Reply, Request, Take};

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
    pub fn install(mock: &MockRc) -> Self {
        let answers = Self::default();
        let all = answers.clone();
        mock.intercept(move |r| match On::of(r) {
            Some(on) => all.take(on),
            None => Take::Route,
        });
        answers
    }

    /// Refused: the client takes a 404 that is not the API's for a server
    /// without the endpoint and asks an older method instead.
    pub fn set(&self, on: On, how: How) -> Result<(), &'static str> {
        if (on, how) == (On::History, How::NotFound) {
            return Err("how must not be not-found for history");
        }
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = all.entry(on).or_default();
        kind.how = how;
        if let How::Ok = how {
            std::mem::take(&mut kind.gate).open();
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
            How::Cut => Reply::cut(),
            How::NotFound => Reply::not_found(),
            How::Error => {
                let error = "Internal server error";
                Reply::json(500, json!({"success": false, "error": error}))
            }
            How::Limit => {
                kind.how = How::Ok;
                std::mem::take(&mut kind.gate).open();
                Reply::rate_limited(LIMIT_MS)
            }
        })
    }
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
            _ => return None,
        })
    }
}
