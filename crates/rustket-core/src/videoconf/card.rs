//! What a host shows of a call and what it may do with it: the rules of the
//! `video_conf` message block (docs/teams-videoconf.md §7.7), of the address a
//! join gives (§7.8) and of the server's refusals (§7.3, §7.4). Pure functions
//! and plain data; the words are the host's.
//!
//! Anyone can forge a `videoconf` message and its blocks, so only the call id
//! is taken from it; everything shown comes from `video-conference.info`.

use rocketchat::ServerUrl;
use rocketchat::models::{
    Message, ProviderCapabilities, VideoConfKind, VideoConfStatus, VideoConference,
};
use rocketchat::rest::videoconf::{NO_PROVIDER_APP, provider_error};

use super::VerifyError;
use crate::teams::{CallButton, video_call_button};
use crate::workspace::Workspace;

/// Longest call id (in bytes) taken from a message.
pub const MAX_CALL_ID: usize = 64;
/// Joined members a [`CallCard`] names.
pub const FACES: usize = 3;

/// The call id of the first `video_conf` block of `msg`; `None` when that
/// block has none, an empty one or one longer than [`MAX_CALL_ID`].
pub fn call_id(msg: &Message) -> Option<&str> {
    call_id_among(msg, usize::MAX)
}

/// [`call_id`], looking at the first `blocks` entries of the message only (a
/// forged message can hold very many).
pub fn call_id_among(msg: &Message, blocks: usize) -> Option<&str> {
    msg.blocks
        .as_ref()?
        .as_array()?
        .iter()
        .take(blocks)
        .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("video_conf"))?
        .get("callId")?
        .as_str()
        .filter(|c| !c.is_empty() && c.len() <= MAX_CALL_ID)
}

/// The state of a call as its block shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    /// A direct call that rings.
    Calling,
    Ongoing,
    Ended {
        /// The call expired or was declined, whatever its kind: an ordinary
        /// call whose provider reports no end expires too.
        not_answered: bool,
        /// It was a direct call.
        direct: bool,
    },
}

pub fn call_state(v: &VideoConference) -> CallState {
    let not_answered = matches!(
        v.status,
        VideoConfStatus::Expired | VideoConfStatus::Declined
    );
    if v.is_ended() {
        return CallState::Ended {
            not_answered,
            direct: v.kind == VideoConfKind::Direct,
        };
    }
    if v.kind == VideoConfKind::Direct && v.status == VideoConfStatus::Calling {
        return CallState::Calling;
    }
    CallState::Ongoing
}

/// A member that joined a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFace {
    /// Never empty.
    pub username: String,
    /// The display name, or the username without one.
    pub name: String,
}

/// What a call's block shows, without the document's member list. The texts
/// are the server's, as long as it sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCard {
    /// The room the call belongs to.
    pub rid: String,
    pub state: CallState,
    /// User id of who started the call.
    pub creator: Option<String>,
    /// The first [`FACES`] of the members `joined` counts.
    pub faces: Vec<CallFace>,
    /// How many of the call's newest `rocketchat::bound::MAX_CALL_MEMBERS`
    /// members (the most that are read) joined. 0 also when the server names
    /// nobody (without the licence it records no joins itself, only the
    /// provider's app may name people).
    pub joined: usize,
}

impl CallCard {
    pub fn of(v: &VideoConference) -> Self {
        let face = |username: &str, name: Option<&str>| CallFace {
            username: username.to_owned(),
            name: name.unwrap_or(username).to_owned(),
        };
        Self {
            rid: v.rid.clone(),
            state: call_state(v),
            creator: v.creator_id().map(str::to_owned),
            faces: v
                .joined_users()
                .take(FACES)
                .map(|u| face(u.username.as_deref().unwrap_or_default(), u.name.as_deref()))
                .collect(),
            joined: v.joined_users().count(),
        }
    }
}

/// The button of an ended direct call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAgain {
    /// The user started the call.
    Again,
    /// Somebody else did.
    Back,
}

/// The button of `card` in room `rid`: only for a direct call that ended, in a
/// room whose "Video call" button is enabled.
pub fn call_again(ws: &Workspace, rid: &str, card: &CallCard) -> Option<CallAgain> {
    if !matches!(card.state, CallState::Ended { direct: true, .. })
        || video_call_button(ws, rid) != CallButton::Enabled
    {
        return None;
    }
    let me = ws.user_id().unwrap_or_default();
    Some(if card.creator.as_deref() == Some(me) {
        CallAgain::Again
    } else {
        CallAgain::Back
    })
}

/// The URL `join` gave, if Rustket may open it: absolute `https`, or `http`
/// when the server itself is plain `http`. An empty URL (embedded provider)
/// becomes the server's `/conference/<callId>` page.
pub fn call_url(server: &ServerUrl, call_id: &str, url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        let mut u = url::Url::parse(&server.join("conference")).ok()?;
        u.path_segments_mut().ok()?.push(call_id);
        return Some(u.to_string());
    }
    let parsed = url::Url::parse(url).ok()?;
    let server_http = server.as_str().starts_with("http:");
    match parsed.scheme() {
        "https" => Some(parsed.to_string()),
        "http" if server_http => Some(parsed.to_string()),
        _ => None,
    }
}

/// The server's answer for a call it does not have or does not show.
const INVALID_PARAMS: &str = "invalid-params";

/// The server says that it does not have the call or does not show it to the
/// user: [`INVALID_PARAMS`], or the 404 its next major is to answer instead.
/// Any other answer says nothing about the call: the server gives whatever
/// went wrong inside it as a 400.
pub fn unknown_call(e: &rocketchat::Error) -> bool {
    matches!(e, rocketchat::Error::Api { status, .. } if *status == 404
        || *status < 500 && e.api_error_code().map(str::trim) == Some(INVALID_PARAMS))
}

/// What a failed `video-conference.info` says about the call: a refusal makes
/// an incoming signal count as forged, anything else is asked again.
pub fn verify_error(e: &rocketchat::Error) -> VerifyError {
    if unknown_call(e) {
        VerifyError::Refused
    } else {
        VerifyError::Transient
    }
}

/// Why a server with video calls can make none (§7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallsProblem {
    /// No call app is installed.
    NoApp,
    /// The installed ones are not usable: none chosen, not configured.
    NotConfigured,
}

impl CallsProblem {
    /// The problem a provider error code names; an unknown code is
    /// [`Self::NotConfigured`].
    pub fn of(code: &str) -> Self {
        if code == NO_PROVIDER_APP {
            Self::NoApp
        } else {
            Self::NotConfigured
        }
    }
}

/// What to keep of a `video-conference.capabilities` result
/// ([`set_capabilities`]): the answer, or the provider error code. `None` for
/// any other failure, which says nothing about the provider.
///
/// [`set_capabilities`]: super::VideoConfStore::set_capabilities
pub fn capabilities_to_keep(
    r: Result<&ProviderCapabilities, &rocketchat::Error>,
) -> Option<Result<ProviderCapabilities, String>> {
    match r {
        Ok(c) => Some(Ok(c.clone())),
        Err(e) => provider_error(e).map(|code| Err(code.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::test_util::{me, room, sub, user_ref};
    use crate::workspace::Change;
    use rocketchat::models::{Permission, RoomType, VideoConfUser};
    use serde_json::json;

    fn api(status: u16, code: &str) -> rocketchat::Error {
        rocketchat::Error::Api {
            status,
            error: Some(code.into()),
            error_type: None,
            message: None,
            details: None,
        }
    }

    #[test]
    fn call_id_from_blocks() {
        let m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "t": "videoconf",
            "blocks": [{"type": "section"}, {"type": "video_conf", "callId": "c1", "blockId": "c1"}]
        }))
        .unwrap();
        assert_eq!(call_id(&m), Some("c1"));
        let m: Message = serde_json::from_value(json!({"_id": "m", "rid": "r"})).unwrap();
        assert_eq!(call_id(&m), None);
    }

    #[test]
    fn call_id_is_bounded() {
        let with = |blocks: serde_json::Value| -> Message {
            serde_json::from_value(json!({"_id": "m", "rid": "r", "blocks": blocks})).unwrap()
        };
        let call = |id: &str| json!({"type": "video_conf", "callId": id});
        let longest = "x".repeat(MAX_CALL_ID);
        assert_eq!(
            call_id(&with(json!([call(&longest)]))),
            Some(longest.as_str())
        );
        assert_eq!(call_id(&with(json!([call(&format!("{longest}x"))]))), None);
        assert_eq!(call_id(&with(json!([call("")]))), None);
        // The first block decides, a usable one behind it does not count.
        assert_eq!(call_id(&with(json!([call(""), call("c1")]))), None);
        assert_eq!(
            call_id(&with(json!([{"type": "video_conf"}, call("c1")]))),
            None
        );
        assert_eq!(call_id(&with(json!({"0": call("c1")}))), None);

        let mut blocks = vec![json!({"type": "section"}); 16];
        blocks.push(call("c1"));
        let m = with(json!(blocks));
        assert_eq!(call_id_among(&m, 16), None);
        assert_eq!(call_id_among(&m, 17), Some("c1"));
        assert_eq!(call_id_among(&m, 0), None);
        assert_eq!(call_id(&m), Some("c1"));
    }

    #[test]
    fn states() {
        let mut v = VideoConference {
            kind: VideoConfKind::Direct,
            ..Default::default()
        };
        assert_eq!(call_state(&v), CallState::Calling);
        v.status = VideoConfStatus::Started;
        assert_eq!(call_state(&v), CallState::Ongoing);
        v.status = VideoConfStatus::Declined;
        v.ended_at = rocketchat::RcDate::from_millis(1);
        assert_eq!(
            call_state(&v),
            CallState::Ended {
                not_answered: true,
                direct: true
            }
        );
    }

    /// Only a direct call rings; an ordinary one that expired is
    /// `not_answered` too.
    #[test]
    fn states_of_an_ordinary_call() {
        let mut v = VideoConference::default();
        assert_eq!(v.status, VideoConfStatus::Calling);
        assert_eq!(call_state(&v), CallState::Ongoing);
        v.ended_at = rocketchat::RcDate::from_millis(1);
        for (status, not_answered) in [
            (VideoConfStatus::Ended, false),
            (VideoConfStatus::Expired, true),
            (VideoConfStatus::Declined, true),
        ] {
            v.status = status;
            assert_eq!(
                call_state(&v),
                CallState::Ended {
                    not_answered,
                    direct: false
                }
            );
        }
    }

    #[test]
    fn card_names_the_first_joined() {
        let user =
            |username: Option<&str>, name: Option<&str>, joined: Option<bool>| VideoConfUser {
                username: username.map(str::to_owned),
                name: name.map(str::to_owned),
                joined,
                ..Default::default()
            };
        let mut v = VideoConference {
            rid: "R".into(),
            created_by: Some(user_ref("u1", "alice")),
            users: vec![
                user(Some("carol"), Some("Carol"), Some(false)),
                user(None, Some("Nobody"), Some(true)),
                user(Some(""), Some("Empty"), Some(true)),
                user(Some("alice"), Some("Alice A"), Some(true)),
                // Absent `joined` means joined.
                user(Some("bob"), None, None),
                user(Some("dave"), Some("Dave"), Some(true)),
                user(Some("erin"), Some("Erin"), Some(true)),
                user(Some("frank"), Some("Frank"), Some(true)),
            ],
            ..Default::default()
        };
        let face = |username: &str, name: &str| CallFace {
            username: username.into(),
            name: name.into(),
        };
        assert_eq!(
            CallCard::of(&v),
            CallCard {
                rid: "R".into(),
                state: CallState::Ongoing,
                creator: Some("u1".into()),
                faces: vec![
                    face("alice", "Alice A"),
                    face("bob", "bob"),
                    face("dave", "Dave")
                ],
                joined: 5,
            }
        );
        v.users.truncate(3);
        v.created_by = None;
        let card = CallCard::of(&v);
        assert_eq!((card.faces.len(), card.joined), (0, 0));
        assert_eq!(card.creator, None);
    }

    #[test]
    fn again_or_back() {
        let mut ws = Workspace::new();
        ws.apply_me(me("me", "me"));
        ws.apply_room(Change::Inserted, room("D", "bob", RoomType::Direct));
        ws.apply_subscription(Change::Inserted, sub("D", "bob", RoomType::Direct));
        let mut card = CallCard {
            rid: "D".into(),
            state: CallState::Ended {
                not_answered: false,
                direct: true,
            },
            creator: Some("me".into()),
            faces: Vec::new(),
            joined: 0,
        };
        assert_eq!(call_again(&ws, "D", &card), None, "no `call-management`");
        ws.apply_permission(
            Change::Inserted,
            Permission {
                id: "call-management".into(),
                roles: vec!["user".into()],
                ..Default::default()
            },
        );
        assert_eq!(call_again(&ws, "D", &card), Some(CallAgain::Again));
        assert_eq!(call_again(&ws, "nope", &card), None);
        card.creator = Some("bob".into());
        assert_eq!(call_again(&ws, "D", &card), Some(CallAgain::Back));
        card.creator = None;
        assert_eq!(call_again(&ws, "D", &card), Some(CallAgain::Back));
        for state in [
            CallState::Calling,
            CallState::Ongoing,
            CallState::Ended {
                not_answered: true,
                direct: false,
            },
        ] {
            card.state = state;
            assert_eq!(call_again(&ws, "D", &card), None, "{state:?}");
        }
    }

    /// The server answers a failure inside it with 400 as well.
    #[test]
    fn only_definite_refusals_dismiss_a_call() {
        for e in [api(400, "invalid-params"), api(404, "Resource not found")] {
            assert_eq!(verify_error(&e), VerifyError::Refused, "{e:?}");
        }
        for e in [
            api(400, "connection pool closed"),
            api(400, "error-invalid-room"),
            api(403, "unauthorized"),
            api(429, "error-too-many-requests"),
            api(500, "invalid-params"),
            // A proxy's own page.
            rocketchat::Error::Status {
                status: 404,
                body: String::new(),
            },
            rocketchat::Error::RateLimited {
                retry_after: None,
                message: None,
            },
        ] {
            assert_eq!(verify_error(&e), VerifyError::Transient, "{e:?}");
        }
    }

    #[test]
    fn only_safe_call_urls_open() {
        let https = ServerUrl::parse("https://chat.example.org").unwrap();
        let http = ServerUrl::parse("http://localhost:3000").unwrap();
        assert_eq!(
            call_url(
                &https,
                "c1",
                "https://meet.example/x#config.startWithVideoMuted=true"
            )
            .as_deref(),
            Some("https://meet.example/x#config.startWithVideoMuted=true")
        );
        assert_eq!(call_url(&https, "c1", "http://meet.example/x"), None);
        assert_eq!(call_url(&https, "c1", "javascript:alert(1)"), None);
        assert_eq!(call_url(&https, "c1", "meet.example/x"), None);
        assert!(call_url(&http, "c1", "http://meet.local/x").is_some());
        assert_eq!(
            call_url(&https, "c 1", "").as_deref(),
            Some("https://chat.example.org/conference/c%201")
        );
    }

    /// What comes out is in canonical form.
    #[test]
    fn call_urls_come_out_escaped() {
        let https = ServerUrl::parse("https://chat.example.org").unwrap();
        assert_eq!(
            call_url(
                &https,
                "c1",
                " https://meet.example/x#userInfo.displayName=\"A B\"\n"
            )
            .as_deref(),
            Some("https://meet.example/x#userInfo.displayName=%22A%20B%22")
        );
    }

    #[test]
    fn problems_and_what_is_kept() {
        assert_eq!(
            CallsProblem::of("no-videoconf-provider-app"),
            CallsProblem::NoApp
        );
        for code in [
            "no-active-video-conf-provider",
            "video-conf-provider-not-configured",
            "video-conf-provider-unavailable",
        ] {
            assert_eq!(CallsProblem::of(code), CallsProblem::NotConfigured);
            assert_eq!(
                capabilities_to_keep(Err(&api(400, code))),
                Some(Err(code.to_owned()))
            );
        }
        let caps = ProviderCapabilities {
            provider_name: "jitsi".into(),
            ..Default::default()
        };
        assert_eq!(capabilities_to_keep(Ok(&caps)), Some(Ok(caps.clone())));
        for e in [
            api(400, "apps-engine-not-loaded"),
            api(404, "not-found"),
            rocketchat::Error::RateLimited {
                retry_after: None,
                message: None,
            },
        ] {
            assert_eq!(capabilities_to_keep(Err(&e)), None, "{e:?}");
        }
    }
}
