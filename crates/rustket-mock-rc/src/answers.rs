//! `POST /__mock/answer`: how a server answers the requests of the sign-in,
//! of the room list and of the pictures from now on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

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
}

#[derive(Clone, Copy, Default)]
pub enum How {
    #[default]
    Ok,
    Hold,
    Cut,
    NotFound,
}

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

    pub fn set(&self, on: On, how: How) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let kind = all.entry(on).or_default();
        kind.how = how;
        if let How::Ok = how {
            std::mem::take(&mut kind.gate).open();
        }
    }

    fn take(&self, on: On) -> Take {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match all.get(&on) {
            None | Some(Kind { how: How::Ok, .. }) => Take::Route,
            Some(Kind {
                how: How::Hold,
                gate,
            }) => Take::Hold(gate.clone()),
            Some(Kind { how: How::Cut, .. }) => Take::Instead(Reply::cut()),
            Some(Kind {
                how: How::NotFound, ..
            }) => Take::Instead(Reply::not_found()),
        }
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
            _ => return None,
        })
    }
}
