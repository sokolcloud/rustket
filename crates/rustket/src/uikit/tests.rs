#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use rocketchat::models::{ActionButton, ButtonContext, Message as RcMessage, UserRef};
use rocketchat::uikit::{InteractionResponse, ServerInteraction, decode_blocks};
use rocketchat::{RcDate, ServerUrl};
use rustket_core::uikit::{AppRef, Author, InteractionResult, Origin, OriginKind};
use rustket_core::{ServerId, Workspace};
use rustket_ui::widget::MenuEntry;
use serde_json::{Value, json};

use super::controller::ask::{self, Question};
use super::controller::{self, Ctx, Effect, Out};
use super::{
    ActionRequest, Local, Msg, SessionHook, Shared, SurfaceKey, Typed, UiKitMsg, buttons, commands,
};
use crate::error::Failure;
use crate::images::Images;
use crate::room::render::{RenderCtx, RenderMsg, RenderState};

const MENTION: &str =
    include_str!("../../../rocketchat/tests/fixtures/uikit/ephemeral_mention.json");
const ALICE: &str = include_str!("../../../rocketchat/tests/fixtures/uikit/alice_blocks.json");
const MODAL: &str =
    include_str!("../../../rocketchat/tests/fixtures/uikit/synthetic_modal_open.json");
const BAR: &str =
    include_str!("../../../rocketchat/tests/fixtures/uikit/synthetic_contextual_bar_open.json");
const ERRORS: &str =
    include_str!("../../../rocketchat/tests/fixtures/uikit/synthetic_errors_object.json");

struct Fx {
    ws: Workspace,
    local: Local,
    rest: Option<rocketchat::RestClient>,
    typed: Option<Instant>,
}

impl Fx {
    /// A workspace of `me` with the apps `app1` and `fake-app-id`, whose users
    /// `one` and `fake` are known already.
    fn new() -> Self {
        let mut fx = Self::strange();
        let store = fx.ws.uikit_mut();
        store.set_apps(apps());
        for (uid, app, username) in [
            ("one", true, "one.bot"),
            ("fake", true, "fake.bot"),
            ("alice", false, "alice"),
        ] {
            store.consent_mut().set_author(uid, author(app, username));
        }
        fx
    }

    /// The same with nothing known yet.
    fn strange() -> Self {
        let mut ws = Workspace::new();
        ws.apply_me(rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        ws.open_room("r1");
        Self {
            ws,
            local: Local::default(),
            rest: None,
            typed: None,
        }
    }

    fn press(&mut self, r: &ActionRequest) -> Out {
        self.ui(UiKitMsg::Change {
            req: r.clone(),
            emit: true,
            confirm: None,
        })
    }

    /// Clicks a button and gives the question, if one came.
    fn click(&mut self, r: &ActionRequest) -> Option<Question> {
        let out = self.press(r);
        asked(out)
    }

    fn reply(&mut self, q: Question, yes: bool) -> Out {
        let held = Box::new(q.held);
        controller::update(&mut self.ctx(), Msg::Ask(ask::Msg::Answer { held, yes }))
    }

    fn ctx(&mut self) -> Ctx<'_> {
        Ctx {
            ws: &mut self.ws,
            local: &mut self.local,
            rest: self.rest.clone(),
            active_rid: Some("r1"),
            typed: self.typed,
        }
    }

    fn ui(&mut self, msg: UiKitMsg) -> Out {
        controller::update(&mut self.ctx(), Msg::Ui { rid: None, msg })
    }

    /// Opens a view as the HTTP answer of a fresh trigger.
    fn answer(&mut self, origin: Origin, mut si: Value) -> Out {
        let t = self
            .ws
            .uikit_mut()
            .begin(Some("app1"), origin, Instant::now());
        si["triggerId"] = Value::String(t.clone());
        controller::update(
            &mut self.ctx(),
            Msg::Finished {
                trigger: t,
                result: InteractionResult::Response(InteractionResponse::Interaction(
                    ServerInteraction::from_value(si),
                )),
            },
        )
    }

    fn triggers(&self) -> usize {
        self.ws.uikit().triggers().len()
    }
}

fn message(id: &str, user: &str, blocks: Value) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "r1".into(),
        msg: "fallback".into(),
        ts: RcDate::from_millis(1_000),
        u: UserRef {
            id: user.into(),
            username: Some(user.into()),
            name: None,
        },
        blocks: Some(blocks),
        ..Default::default()
    }
}

fn apps() -> Vec<AppRef> {
    [("app1", "One", "one"), ("fake-app-id", "Fake", "fake")]
        .map(|(id, name, slug)| AppRef {
            id: id.into(),
            name: name.into(),
            slug: slug.into(),
        })
        .into()
}

/// `m` as edited `at` seconds later.
fn edited(mut m: RcMessage, at: i64) -> RcMessage {
    m.edited_at = RcDate::from_millis(1_000 + at * 1_000);
    m
}

fn author(app: bool, username: &str) -> Author {
    Author {
        app,
        username: username.into(),
    }
}

/// The question among the effects; there is never more than one.
fn asked(out: Out) -> Option<Question> {
    let mut all: Vec<_> = out
        .effects
        .into_iter()
        .filter_map(|e| match e {
            Effect::Ask(q) => Some(*q),
            _ => None,
        })
        .collect();
    assert!(all.len() <= 1);
    all.pop()
}

fn mention_message() -> RcMessage {
    let v: Value = serde_json::from_str(MENTION).unwrap();
    let mut m: RcMessage = serde_json::from_value(v["fields"]["args"][0].clone()).unwrap();
    m.rid = "r1".into();
    m
}

fn req(
    surface: SurfaceKey,
    app: Option<&str>,
    block: &str,
    action: &str,
    value: Option<Value>,
) -> ActionRequest {
    ActionRequest {
        surface,
        app_id: app.map(str::to_owned),
        block_id: block.into(),
        block: 0,
        action_id: action.into(),
        value,
        url: None,
        in_video_conf: false,
    }
}

fn msg_surface(mid: &str) -> SurfaceKey {
    SurfaceKey::Message {
        rid: "r1".into(),
        mid: mid.into(),
        tmid: None,
    }
}

fn json_of(i: &rocketchat::uikit::UserInteraction) -> Value {
    let mut v = serde_json::to_value(i).unwrap();
    v["triggerId"] = json!("T");
    v
}

#[test]
fn core_app_actions_need_a_server_ephemeral_from_rocket_cat() {
    let mut fx = Fx::new();
    let m = mention_message();
    let mid = m.id.clone();
    // Persisted copy (forged by a member): `mention-core` stays disabled.
    fx.ws.apply_message(m.clone());
    let r = req(
        msg_surface(&mid),
        Some("mention-core"),
        "vSxru3XTbnFh8HJrc",
        "dismiss",
        Some(json!("[]")),
    );
    assert!(controller::interaction(&mut fx.ws, &r, Instant::now()).is_none());
    // The same message as a server ephemeral: allowed, payload like the web.
    fx.ws.apply_ephemeral_message(m);
    let (app, i) = controller::interaction(&mut fx.ws, &r, Instant::now()).unwrap();
    assert_eq!(app, "mention-core");
    assert_eq!(
        json_of(&i),
        json!({"type": "blockAction", "actionId": "dismiss",
               "payload": {"blockId": "vSxru3XTbnFh8HJrc", "value": "[]"},
               "container": {"type": "message", "id": mid},
               "mid": mid, "rid": "r1", "triggerId": "T"})
    );
}

#[test]
fn message_change_emits_and_tracks_loading() {
    let mut fx = Fx::new();
    let blocks: Value = serde_json::from_str(ALICE).unwrap();
    fx.ws.apply_message(message("m1", "fake", blocks));
    let s = msg_surface("m1");
    let key = s.element_in("blk_actions", 0, "sel");
    fx.ws.uikit_mut().scratch_mut().open = Some(key.clone());
    let out = fx.ui(UiKitMsg::Change {
        req: req(
            s.clone(),
            Some("fake-app-id"),
            "blk_actions",
            "sel",
            Some(json!("a")),
        ),
        emit: true,
        confirm: None,
    });
    assert!(out.effects.is_empty());
    let sc = fx.ws.uikit().scratch();
    assert!(sc.open.is_none(), "choosing closes the select");
    assert_eq!(sc.values.get(&key), Some(&json!("a")));
    assert!(sc.is_loading(&key));
    assert_eq!(fx.ws.uikit().busy(), 1);
    // The answer settles the element.
    let trigger = sc.loading[&key].clone();
    controller::update(
        &mut fx.ctx(),
        Msg::Finished {
            trigger,
            result: InteractionResult::Failed("500".into()),
        },
    );
    assert!(!fx.ws.uikit().scratch().is_loading(&key));
    assert_eq!(fx.ws.uikit().busy(), 0);
}

#[test]
fn http_errors_and_timeouts_toast() {
    let mut fx = Fx::new();
    let t = fx.ws.uikit_mut().begin(
        Some("app1"),
        Origin::new(OriginKind::MessageBlock),
        Instant::now(),
    );
    let out = controller::update(
        &mut fx.ctx(),
        Msg::Finished {
            trigger: t,
            result: InteractionResult::Failed("Cannot read properties".into()),
        },
    );
    assert!(matches!(out.effects.as_slice(), [Effect::Toast(..)]));
    let t = fx.ws.uikit_mut().begin(
        Some("app1"),
        Origin::new(OriginKind::MessageBlock),
        Instant::now(),
    );
    let out = controller::update(
        &mut fx.ctx(),
        Msg::Finished {
            trigger: t,
            result: InteractionResult::Unauthorized,
        },
    );
    assert_eq!(out.effects, vec![Effect::Relogin]);
}

#[test]
fn url_buttons_open_and_emit() {
    let mut fx = Fx::new();
    let blocks: Value = serde_json::from_str(ALICE).unwrap();
    fx.ws.apply_message(message("m1", "fake", blocks));
    let mut r = req(
        msg_surface("m1"),
        Some("fake-app-id"),
        "blk_actions",
        "btn_url",
        None,
    );
    r.url = Some("https://rocket.chat".into());
    let out = fx.ui(UiKitMsg::Change {
        req: r,
        emit: true,
        confirm: None,
    });
    assert_eq!(
        out.effects,
        vec![Effect::OpenUrl("https://rocket.chat".into())]
    );
    assert_eq!(fx.triggers(), 1);
}

#[test]
fn confirmation_comes_first() {
    let mut fx = Fx::new();
    let blocks: Value = serde_json::from_str(ALICE).unwrap();
    let decoded = decode_blocks(&blocks);
    let confirm = decoded
        .iter()
        .flat_map(|b| b.inherited_elements())
        .find_map(|e| e.actionable().and_then(|a| a.confirm.clone()))
        .unwrap();
    fx.ws.apply_message(message("m1", "fake", blocks));
    let r = req(
        msg_surface("m1"),
        Some("fake-app-id"),
        "blk_actions",
        "btn_primary",
        Some(json!("v1")),
    );
    fx.ui(UiKitMsg::Change {
        req: r,
        emit: true,
        confirm: Some(Box::new(confirm)),
    });
    assert!(fx.ws.uikit().scratch().confirm.is_some());
    assert_eq!(fx.triggers(), 0, "nothing sent before the answer");
    fx.ui(UiKitMsg::Confirmed(false));
    assert!(fx.ws.uikit().scratch().confirm.is_none());
    assert_eq!(fx.triggers(), 0);
}

#[test]
fn modal_values_toggles_text_and_submit() {
    let mut fx = Fx::new();
    let out = fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)),
        serde_json::from_str(MODAL).unwrap(),
    );
    let surface = SurfaceKey::Modal("view-1".into());
    // The first single-line input gets the focus.
    assert_eq!(
        out.effects,
        vec![Effect::Focus(surface.element("question"))]
    );

    // Checkbox in an input block: stored as the whole array, nothing sent.
    fx.ui(UiKitMsg::Toggle {
        from: Arc::new(Shared {
            req: req(surface.clone(), None, "b_opts", "opts", None),
            emit: false,
            confirm: None,
        }),
        shown: Arc::default(),
        option: "anon".into(),
        whole: false,
    });
    // A toggle in an actions block emits only the toggled value.
    let before = fx.triggers();
    fx.ui(UiKitMsg::Toggle {
        from: Arc::new(Shared {
            req: req(surface.clone(), None, "b_act", "chk", None),
            emit: true,
            confirm: None,
        }),
        shown: Arc::new(vec!["x".into()]),
        option: "y".into(),
        whole: false,
    });
    assert_eq!(fx.triggers(), before + 1);

    // Typing stores the text; `on_character_entered` is debounced.
    let mut t = req(
        surface.clone(),
        None,
        "b_q",
        "question",
        Some(json!("Pizza?")),
    );
    fx.ui(UiKitMsg::Text {
        req: t.clone(),
        dispatch: false,
    });
    let before = fx.triggers();
    t.value = Some(json!("Pizza??"));
    fx.ui(UiKitMsg::Text {
        req: t.clone(),
        dispatch: true,
    });
    assert_eq!(fx.triggers(), before, "debounced");
    let key = surface.element("question");
    let stamp = fx.ws.uikit().scratch().current_stamp(&key).unwrap();
    controller::update(
        &mut fx.ctx(),
        Msg::Debounced {
            req: t.clone(),
            stamp: stamp - 1,
        },
    );
    assert_eq!(fx.triggers(), before, "a stale timer sends nothing");
    controller::update(&mut fx.ctx(), Msg::Debounced { req: t, stamp });
    assert_eq!(fx.triggers(), before + 1);

    // Dates are stored once valid.
    let d = req(surface.clone(), None, "b_d", "date", None);
    fx.ui(UiKitMsg::Typing {
        req: d.clone(),
        text: "2026-13-01".into(),
        emit: false,
        kind: Typed::Date,
    });
    fx.ui(UiKitMsg::Typing {
        req: d,
        text: "2026-11-30".into(),
        emit: false,
        kind: Typed::Date,
    });

    // A partial date or a cleared field holds no value (not the last one).
    let d = req(surface.clone(), None, "b_d", "date", None);
    let date = |fx: &Fx| fx.ws.uikit().modal().unwrap().state.get("date").cloned();
    fx.ui(UiKitMsg::Typing {
        req: d.clone(),
        text: "2026-11-3".into(),
        emit: false,
        kind: Typed::Date,
    });
    assert_eq!(date(&fx), Some(json!("")));
    fx.ui(UiKitMsg::Typing {
        req: d.clone(),
        text: String::new(),
        emit: false,
        kind: Typed::Date,
    });
    assert_eq!(date(&fx), Some(json!("")));
    fx.ui(UiKitMsg::Typing {
        req: d.clone(),
        text: "2026-11-30".into(),
        emit: false,
        kind: Typed::Date,
    });
    // An emitting time field sends a change once, not per invalid keystroke.
    let tm = req(surface.clone(), None, "b_t", "time", None);
    let before = fx.triggers();
    for text in ["1", "12", "12:3"] {
        fx.ui(UiKitMsg::Typing {
            req: tm.clone(),
            text: text.into(),
            emit: true,
            kind: Typed::Time,
        });
    }
    assert_eq!(fx.triggers(), before, "an empty field stays empty");
    assert!(
        fx.ws.uikit().modal().unwrap().state.get("time").is_none(),
        "nothing is stored for a field that never had a value"
    );
    fx.ui(UiKitMsg::Typing {
        req: tm.clone(),
        text: "12:30".into(),
        emit: true,
        kind: Typed::Time,
    });
    assert_eq!(fx.triggers(), before + 1);
    // Breaking a valid value clears it exactly once.
    for text in ["12:", "1"] {
        fx.ui(UiKitMsg::Typing {
            req: tm.clone(),
            text: text.into(),
            emit: true,
            kind: Typed::Time,
        });
    }
    assert_eq!(fx.triggers(), before + 2, "one clear for a valid value");
    fx.ui(UiKitMsg::Typing {
        req: tm,
        text: "12:30".into(),
        emit: true,
        kind: Typed::Time,
    });
    assert_eq!(fx.triggers(), before + 3);

    let state = fx.ws.uikit().modal().unwrap().state.to_state_json();
    assert_eq!(state["b_q"]["question"], json!("Pizza??"));
    assert_eq!(state["b_t"]["time"], json!("12:30"));
    assert_eq!(state["b_opts"]["opts"], json!(["anon"]));
    assert_eq!(state["b_act"]["chk"], json!(["x", "y"]));
    assert_eq!(state["b_d"]["date"], json!("2026-11-30"));

    // Submit (the store call the controller makes, to learn the trigger);
    // a second submit while it runs sends nothing.
    let (_, submit) = fx
        .ws
        .uikit_mut()
        .view_submit(
            rustket_core::uikit::ViewTarget::Modal,
            "view-1",
            Instant::now(),
        )
        .unwrap();
    let trigger = submit.trigger_id().to_owned();
    assert!(fx.ws.uikit().modal().unwrap().submitting);
    let before = fx.triggers();
    fx.ui(UiKitMsg::Submit(surface.clone()));
    assert_eq!(fx.triggers(), before, "second submit blocked");
    // The app answers the submit with validation errors: the view stays open,
    // can be submitted again, and the errored input gets the focus.
    let mut errors: Value = serde_json::from_str(ERRORS).unwrap();
    errors["triggerId"] = json!(trigger);
    let out = controller::update(
        &mut fx.ctx(),
        Msg::Finished {
            trigger,
            result: InteractionResult::Response(InteractionResponse::Interaction(
                ServerInteraction::from_value(errors),
            )),
        },
    );
    assert_eq!(
        out.effects,
        vec![Effect::Focus(surface.element("question"))]
    );
    let m = fx.ws.uikit().modal().expect("still open");
    assert!(!m.submitting);
    assert_eq!(
        m.errors.get("question").map(String::as_str),
        Some("Question is required")
    );
}

#[test]
fn closing_a_modal_sends_view_closed_and_forgets_its_widgets() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)),
        serde_json::from_str(MODAL).unwrap(),
    );
    let surface = SurfaceKey::Modal("view-1".into());
    fx.ws.uikit_mut().scratch_mut().open = Some(surface.element("x"));
    let before = fx.triggers();
    fx.ui(UiKitMsg::Close {
        surface,
        cleared: true,
    });
    assert!(fx.ws.uikit().modal().is_none());
    assert!(fx.ws.uikit().scratch().open.is_none());
    assert_eq!(fx.triggers(), before + 1, "viewClosed sent");
}

#[test]
fn contextual_bars_go_to_the_origin_or_active_room() {
    let mut fx = Fx::new();
    let out = fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r1")),
        serde_json::from_str(BAR).unwrap(),
    );
    assert_eq!(
        out.effects,
        vec![Effect::ShowBar {
            rid: "r1".into(),
            view_id: "bar-1".into()
        }]
    );
    // Without a room (user menu) it is placed in the active room.
    let mut bar: Value = serde_json::from_str(BAR).unwrap();
    bar["view"]["id"] = json!("bar-2");
    let out = fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::UserDropdownAction)),
        bar,
    );
    assert!(out.effects.contains(&Effect::ShowBar {
        rid: "r1".into(),
        view_id: "bar-2".into()
    }));
    assert_eq!(
        fx.ws.uikit().bar("bar-2").unwrap().rid.as_deref(),
        Some("r1")
    );
    // The X closes it locally and hides the panel.
    let out = fx.ui(UiKitMsg::Close {
        surface: SurfaceKey::Bar("bar-2".into()),
        cleared: true,
    });
    assert!(out.effects.contains(&Effect::HideBar {
        rid: "r1".into(),
        view_id: "bar-2".into()
    }));
}

#[test]
fn tabs_are_selected_locally_and_emitted() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r1")),
        serde_json::from_str(BAR).unwrap(),
    );
    let s = SurfaceKey::Bar("bar-1".into());
    let before = fx.triggers();
    fx.ui(UiKitMsg::Change {
        req: req(s.clone(), None, "tabs", "t2", None),
        emit: true,
        confirm: None,
    });
    assert_eq!(fx.triggers(), before + 1);
    assert_eq!(
        fx.ws
            .uikit()
            .scratch()
            .tabs
            .get(&format!("{}#tabstabs", s.prefix())),
        Some(&"t2".to_owned())
    );
}

#[test]
fn people_select_keeps_labels_of_chosen_suggestions() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)),
        serde_json::from_str(MODAL).unwrap(),
    );
    let s = SurfaceKey::Modal("view-1".into());
    let key = s.element("who");
    fx.ws
        .uikit_mut()
        .scratch_mut()
        .texts
        .insert(key.clone(), "bo".into());
    controller::update(
        &mut fx.ctx(),
        Msg::Suggestions {
            key: key.clone(),
            term: "bo".into(),
            result: Ok(vec![super::Suggestion {
                value: "bob".into(),
                label: "Bob Builder".into(),
                detail: Some("(bob)".into()),
                avatar: None,
            }]),
        },
    );
    assert_eq!(fx.ws.uikit().scratch().open.as_deref(), Some(key.as_str()));
    fx.ui(UiKitMsg::Change {
        req: req(s, None, "b_who", "who", Some(json!(["bob"]))),
        emit: false,
        confirm: None,
    });
    let sc = fx.ws.uikit().scratch();
    assert_eq!(
        sc.labels.get(&format!("{key}|bob")).map(String::as_str),
        Some("Bob Builder")
    );
    assert!(sc.open.is_none());
    let state = fx.ws.uikit().modal().unwrap().state.to_state_json();
    assert_eq!(state["b_who"]["who"], json!(["bob"]));
    // A failed autocomplete keeps the old list.
    let one = || {
        vec![super::Suggestion {
            value: "carol".into(),
            label: "Carol".into(),
            detail: None,
            avatar: None,
        }]
    };
    fx.ws
        .uikit_mut()
        .scratch_mut()
        .texts
        .insert(key.clone(), "ca".into());
    controller::update(
        &mut fx.ctx(),
        Msg::Suggestions {
            key: key.clone(),
            term: "ca".into(),
            result: Ok(one()),
        },
    );
    controller::update(
        &mut fx.ctx(),
        Msg::Suggestions {
            key: key.clone(),
            term: "ca".into(),
            result: Err(Failure::from(rocketchat::Error::Protocol("x".into()))),
        },
    );
    assert_eq!(fx.ws.uikit().scratch().suggestions.get(&key), Some(&one()));
}

#[test]
fn stale_suggestions_are_ignored() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)),
        serde_json::from_str(MODAL).unwrap(),
    );
    let key = SurfaceKey::Modal("view-1".into()).element("who");
    let list = |v: &str| {
        Ok(vec![super::Suggestion {
            value: v.into(),
            label: v.into(),
            detail: None,
            avatar: None,
        }])
    };
    fx.ws
        .uikit_mut()
        .scratch_mut()
        .texts
        .insert(key.clone(), "bobby".into());
    // The answer for an older query arrives after the field changed.
    controller::update(
        &mut fx.ctx(),
        Msg::Suggestions {
            key: key.clone(),
            term: "bob".into(),
            result: list("bob"),
        },
    );
    assert!(!fx.ws.uikit().scratch().suggestions.contains_key(&key));
    assert!(fx.ws.uikit().scratch().open.is_none());
    // Another popover stays open when the right answer arrives.
    fx.ws.uikit_mut().scratch_mut().open = Some("other".into());
    controller::update(
        &mut fx.ctx(),
        Msg::Suggestions {
            key: key.clone(),
            term: "bobby".into(),
            result: list("bobby"),
        },
    );
    let sc = fx.ws.uikit().scratch();
    assert!(sc.suggestions.contains_key(&key));
    assert_eq!(sc.open.as_deref(), Some("other"));
}

#[test]
fn debounce_timers_do_not_cancel_each_other() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)),
        serde_json::from_str(MODAL).unwrap(),
    );
    let surface = SurfaceKey::Modal("view-1".into());
    let a = req(surface.clone(), None, "b_q", "question", Some(json!("A")));
    let b = req(surface.clone(), None, "b_x", "other", Some(json!("B")));
    fx.ui(UiKitMsg::Text {
        req: a.clone(),
        dispatch: true,
    });
    let sa = fx
        .ws
        .uikit()
        .scratch()
        .current_stamp(&surface.element("question"))
        .unwrap();
    fx.ui(UiKitMsg::Text {
        req: b,
        dispatch: true,
    });
    // An `actions/changed` refresh starts its own timer as well.
    controller::session(
        &mut fx.ctx(),
        SessionHook::Apps(Box::new(
            rocketchat::models::AppsStreamEvent::ActionsChanged,
        )),
    );
    let before = fx.triggers();
    controller::update(&mut fx.ctx(), Msg::Debounced { req: a, stamp: sa });
    assert_eq!(fx.triggers(), before + 1, "A's value is still sent");
}

#[test]
fn closing_a_room_drops_its_bars() {
    let mut fx = Fx::new();
    fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r1")),
        serde_json::from_str(BAR).unwrap(),
    );
    let s = SurfaceKey::Bar("bar-1".into());
    fx.ws
        .uikit_mut()
        .scratch_mut()
        .texts
        .insert(s.element("x"), "typed".into());
    controller::room_closed(&mut fx.ws, "r1");
    assert!(fx.ws.uikit().bar("bar-1").is_none());
    assert!(fx.ws.uikit().scratch().texts.is_empty());
}

#[test]
fn commands_run_at_app_level() {
    let mut fx = Fx::new();
    // Without a session the request fails at once; the result still settles
    // the trigger without any room view.
    let out = fx.ui(commands::request(
        "r1",
        None,
        "poll".into(),
        "x".into(),
        "/poll x".into(),
        Some("app1".into()),
    ));
    assert!(out.effects.is_empty());
    assert_eq!(fx.ws.uikit().busy(), 1);
}

fn button(ctx: ButtonContext, action: &str) -> ActionButton {
    ActionButton {
        app_id: "app1".into(),
        action_id: action.into(),
        context: ctx,
        label_i18n: format!("label-{action}"),
        ..Default::default()
    }
}

fn labels<M>(v: &[MenuEntry<M>]) -> Vec<String> {
    v.iter()
        .filter_map(|e| match e {
            MenuEntry::Item(i) => Some(i.label.clone()),
            MenuEntry::Header(h) => Some(format!("# {h}")),
            MenuEntry::Separator => None,
        })
        .collect()
}

#[test]
fn app_buttons_in_menus() {
    let mut fx = Fx::new();
    let mut ai = button(ButtonContext::RoomAction, "ai");
    ai.category = Some("ai".into());
    fx.ws.uikit_mut().set_buttons(vec![
        button(ButtonContext::RoomAction, "room"),
        ai,
        button(ButtonContext::MessageAction, "msg"),
        button(ButtonContext::MessageBoxAction, "box"),
        button(ButtonContext::UserDropdownAction, "user"),
    ]);
    let mut r = rocketchat::models::Room {
        id: "r1".into(),
        ..Default::default()
    };
    fx.ws.apply_room(rustket_core::Change::Inserted, r.clone());
    let ws = &fx.ws;
    assert_eq!(
        labels(&buttons::room_entries(ws, "r1", |m| m)),
        ["# Apps", "label-room", "# AI actions", "label-ai"]
    );
    let m = message("m1", "alice", json!([]));
    assert_eq!(
        labels(&buttons::message_entries(
            ws,
            &m,
            "message",
            |m| m,
            UiKitMsg::Popover(None)
        )),
        ["# Apps", "label-msg"]
    );
    // Not in pinned / search lists.
    assert!(buttons::message_entries(ws, &m, "pinned", |m| m, UiKitMsg::Popover(None)).is_empty());
    let mut enc = m.clone();
    enc.t = Some("e2e".into());
    let e = buttons::message_entries(ws, &enc, "message", |m| m, UiKitMsg::Popover(None));
    assert!(
        matches!(e.last(), Some(MenuEntry::Item(i)) if i.disabled),
        "E2E: Unavailable"
    );
    let composer = buttons::composer_entries(ws, "r1", Some("t1"), "draft", |m| m);
    assert_eq!(labels(&composer), ["label-box"]);
    // The text is in the entry only where the room takes readable text.
    let text_for = |ws: &Workspace, rid: &str| {
        let mut entries = buttons::composer_entries(ws, rid, None, "draft", |m| m);
        match entries.pop() {
            Some(MenuEntry::Item(i)) => match i.on_select {
                UiKitMsg::Button { message, .. } => message,
                m => panic!("{m:?}"),
            },
            _ => panic!("item expected"),
        }
    };
    let mut other = fx.ws.clone();
    assert_eq!(text_for(&other, "r1").as_deref(), Some("draft"));
    assert_eq!(text_for(&other, "unknown"), None);
    other.apply_subscription(
        rustket_core::Change::Inserted,
        rocketchat::models::Subscription {
            rid: "r1".into(),
            ..Default::default()
        },
    );
    for encrypted in [true, false] {
        r.encrypted = Some(encrypted);
        other.apply_room(rustket_core::Change::Updated, r.clone());
        assert_eq!(text_for(&other, "r1"), None, "{encrypted}");
    }
    assert_eq!(buttons::user_menu(ws).len(), 1);

    // The composer button sends the composer text and the thread.
    let Some(MenuEntry::Item(item)) = composer.into_iter().next() else {
        panic!("item expected");
    };
    let UiKitMsg::Button {
        button,
        rid,
        tmid,
        mid,
        message,
    } = item.on_select
    else {
        panic!("button expected");
    };
    let (_, i) = fx.ws.uikit_mut().action_button(
        &button,
        rid.as_deref(),
        tmid.as_deref(),
        mid.as_deref(),
        message.as_deref(),
        Instant::now(),
    );
    assert_eq!(
        json_of(&i),
        json!({"type": "actionButton", "actionId": "box", "rid": "r1", "tmid": "t1",
               "payload": {"context": "messageBoxAction", "message": "draft"}, "triggerId": "T"})
    );
}

#[test]
fn appended_sections_drop_a_leading_separator() {
    let mut entries: Vec<MenuEntry<u8>> = Vec::new();
    let apps = vec![MenuEntry::Separator, MenuEntry::Header("Apps".into())];
    buttons::append(&mut entries, &apps);
    assert!(matches!(entries.first(), Some(MenuEntry::Header(_))));
}

#[test]
fn failed_slash_commands_leave_a_local_message() {
    let mut fx = Fx::new();
    let t = fx
        .ws
        .uikit_mut()
        .slash_command_trigger(Some("app1"), "r1", None, Instant::now());
    assert_eq!(fx.ws.uikit().busy(), 1);
    let ran = commands::Ran {
        trigger: t,
        command: "poll".into(),
        rid: "r1".into(),
        tmid: None,
        typed: "/poll".into(),
        result: Err(Failure::from(rocketchat::Error::Protocol("boom".into()))),
    };
    commands::finished(&mut fx.ws, &ran);
    assert_eq!(fx.ws.uikit().busy(), 0);
    let tl = fx.ws.timeline("r1").unwrap();
    let m = tl.messages().last().unwrap();
    assert_eq!(m.u.username.as_deref(), Some("rocket.cat"));
    assert!(m.msg.contains("/poll"), "{}", m.msg);
}

#[test]
fn apps_stream_and_banner_hooks() {
    let mut fx = Fx::new();
    let ev = rocketchat::models::AppsStreamEvent::ActionsChanged;
    assert!(fx.ws.uikit().scratch().current_stamp("#buttons").is_none());
    controller::session(&mut fx.ctx(), SessionHook::Apps(Box::new(ev)));
    assert!(
        fx.ws.uikit().scratch().current_stamp("#buttons").is_some(),
        "buttons refetch is debounced"
    );
    let out = controller::session(
        &mut fx.ctx(),
        SessionHook::Apps(Box::new(rocketchat::models::AppsStreamEvent::Removed(
            "app1".into(),
        ))),
    );
    assert_eq!(
        out.effects,
        vec![Effect::AppsChanged {
            commands: false,
            admin: true
        }]
    );
    // Without a session nothing is fetched.
    let out = controller::session(&mut fx.ctx(), SessionHook::Banners);
    assert!(out.effects.is_empty());
}

#[test]
fn session_dispatcher_routes_uikit_events() {
    use crate::session::{Followup, apply_event};
    use rocketchat::session::SessionEvent;
    let mut ws = Workspace::new();
    let si = ServerInteraction::from_value(serde_json::from_str(MODAL).unwrap());
    assert_eq!(
        apply_event(&mut ws, &SessionEvent::UiInteraction(Box::new(si.clone()))),
        Followup::UiKit(SessionHook::Interaction(Box::new(si)))
    );
    assert_eq!(
        apply_event(
            &mut ws,
            &SessionEvent::BannerChanged {
                banner_id: "b".into()
            }
        ),
        Followup::UiKit(SessionHook::Banners)
    );
    let apps = SessionEvent::Unknown {
        collection: "stream-apps".into(),
        event_name: "apps".into(),
        args: json!([["actions/changed", []]]),
    };
    assert!(matches!(
        apply_event(&mut ws, &apps),
        Followup::UiKit(SessionHook::Apps(_))
    ));
    let other = SessionEvent::Unknown {
        collection: "stream-x".into(),
        event_name: "y".into(),
        args: json!([]),
    };
    assert_eq!(apply_event(&mut ws, &other), Followup::None);
}

#[test]
fn pushes_without_a_known_trigger_are_ignored() {
    let mut fx = Fx::new();
    let mut si: Value = serde_json::from_str(MODAL).unwrap();
    si["triggerId"] = json!("someone-elses");
    let out = controller::session(
        &mut fx.ctx(),
        SessionHook::Interaction(Box::new(ServerInteraction::from_value(si))),
    );
    assert!(out.effects.is_empty());
    assert!(fx.ws.uikit().modal().is_none());
}

/// A bar answering an action of a room whose view has closed since opens in
/// the room shown; with no room shown it is dropped with a notice.
#[test]
fn bar_for_a_closed_room_opens_in_the_active_room() {
    let mut fx = Fx::new();
    let out = fx.answer(
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r0")),
        serde_json::from_str(BAR).unwrap(),
    );
    assert!(out.effects.contains(&Effect::ShowBar {
        rid: "r1".into(),
        view_id: "bar-1".into()
    }));
    assert_eq!(
        fx.ws.uikit().bar("bar-1").unwrap().rid.as_deref(),
        Some("r1")
    );

    let mut fx = Fx::new();
    let t = fx.ws.uikit_mut().begin(
        Some("app1"),
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r0")),
        Instant::now(),
    );
    let mut si: Value = serde_json::from_str(BAR).unwrap();
    si["triggerId"] = Value::String(t.clone());
    let mut ctx = Ctx {
        ws: &mut fx.ws,
        local: &mut fx.local,
        rest: None,
        active_rid: None,
        typed: None,
    };
    let out = controller::update(
        &mut ctx,
        Msg::Finished {
            trigger: t,
            result: InteractionResult::Response(InteractionResponse::Interaction(
                ServerInteraction::from_value(si),
            )),
        },
    );
    assert!(out.effects.iter().any(|e| matches!(e, Effect::Toast(..))));
    assert!(fx.ws.uikit().bar("bar-1").is_none());
}

/// A pending `on_character_entered` timer of a modal replaced by another
/// instance with the same view id sends nothing into the new instance.
#[test]
fn debounce_does_not_survive_modal_replacement() {
    let mut fx = Fx::new();
    let origin = || Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction));
    fx.answer(origin(), serde_json::from_str(MODAL).unwrap());
    let surface = SurfaceKey::Modal("view-1".into());
    let a = req(surface.clone(), None, "b_q", "question", Some(json!("old")));
    fx.ui(UiKitMsg::Text {
        req: a.clone(),
        dispatch: true,
    });
    let stamp = fx
        .ws
        .uikit()
        .scratch()
        .current_stamp(&surface.element("question"))
        .unwrap();
    fx.answer(origin(), serde_json::from_str(MODAL).unwrap());
    let before = fx.triggers();
    controller::update(&mut fx.ctx(), Msg::Debounced { req: a, stamp });
    assert_eq!(fx.triggers(), before, "stale text not sent");
}

/// The same for a contextual bar reopened in place (same id, same room): its
/// pending timer and typed texts belong to the old instance.
#[test]
fn debounce_does_not_survive_bar_replacement() {
    let mut fx = Fx::new();
    let origin =
        || Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r1"));
    fx.answer(origin(), serde_json::from_str(BAR).unwrap());
    let surface = SurfaceKey::Bar("bar-1".into());
    let a = req(surface.clone(), None, "b_q", "question", Some(json!("old")));
    fx.ui(UiKitMsg::Text {
        req: a.clone(),
        dispatch: true,
    });
    let key = surface.element("question");
    let stamp = fx.ws.uikit().scratch().current_stamp(&key).unwrap();
    fx.answer(origin(), serde_json::from_str(BAR).unwrap());
    assert!(fx.ws.uikit().bar("bar-1").is_some());
    assert!(!fx.ws.uikit().scratch().texts.contains_key(&key));
    let before = fx.triggers();
    controller::update(&mut fx.ctx(), Msg::Debounced { req: a, stamp });
    assert_eq!(fx.triggers(), before, "stale text not sent");
}

/// Date/time text is marked as an error only when it cannot become valid.
#[test]
fn partial_date_and_time_are_not_errors() {
    use super::elements::typed_plausible;
    for t in [
        "",
        "2",
        "2026-",
        "2026-1",
        "2026-04-3",
        "2026-04-30",
        "2026-02-0",
    ] {
        assert!(typed_plausible(t, Typed::Date), "{t}");
    }
    for t in ["2026-13", "2026-02-3", "2026-04-31", "x", "2026-04-300"] {
        assert!(!typed_plausible(t, Typed::Date), "{t}");
    }
    for t in ["1", "2", "12:", "12:3", "23:59"] {
        assert!(typed_plausible(t, Typed::Time), "{t}");
    }
    for t in ["25", "12:6", "9:30", "12:300"] {
        assert!(!typed_plausible(t, Typed::Time), "{t}");
    }
}

// --- rendered blocks ---------------------------------------------------------------

thread_local! {
    static SENT: RefCell<Vec<(String, Value)>> = const { RefCell::new(Vec::new()) };
}

/// Notes an interaction the controller sends.
pub(super) fn record(app: &str, i: &rocketchat::uikit::UserInteraction) {
    SENT.with(|s| s.borrow_mut().push((app.to_owned(), json_of(i))));
}

/// Interactions sent since the last call.
fn sent() -> Vec<(String, Value)> {
    SENT.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

type Screen =
    iced_runtime::user_interface::UserInterface<'static, RenderMsg, iced::Theme, iced::Renderer>;

/// Messages with blocks as the room shows them.
struct Shown {
    fx: Fx,
    server_id: ServerId,
    server: ServerUrl,
    images: Images,
    state: RenderState,
    /// Addresses the clicks opened.
    opened: Vec<String>,
    /// Height of the window.
    height: f32,
}

impl Shown {
    fn new() -> Self {
        rust_i18n::set_locale("en");
        sent();
        Self {
            fx: Fx::new(),
            server_id: ServerId("s".into()),
            server: ServerUrl::parse("https://chat.example.com").unwrap(),
            images: Images::new(None),
            state: RenderState::new(),
            opened: Vec::new(),
            height: 4000.0,
        }
    }

    fn element(&mut self, blocks: &Value) -> iced::Element<'static, RenderMsg> {
        let m = message("m1", "one", blocks.clone());
        self.fx.ws.apply_message(m.clone());
        let rc = RenderCtx {
            server_id: &self.server_id,
            server: &self.server,
            workspace: &self.fx.ws,
            images: &self.images,
            state: &self.state,
            clock_24h: true,
            use_real_names: false,
            interactive: true,
        };
        crate::room::render::message_body_with(&m, &rc)
    }

    /// Widgets built for `blocks`, those of closed popovers too.
    fn widgets(&mut self, blocks: &Value) -> usize {
        fn count(t: &iced::advanced::widget::Tree) -> usize {
            1 + t.children.iter().map(count).sum::<usize>()
        }
        let el = self.element(blocks);
        count(&iced::advanced::widget::Tree::new(el.as_widget()))
    }

    fn screen(&mut self, blocks: &Value) -> (Screen, iced::Renderer) {
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(14.0),
        ));
        let ui = Screen::build(
            self.element(blocks),
            iced::Size::new(600.0, self.height),
            iced_runtime::user_interface::Cache::default(),
            &mut renderer,
        );
        (ui, renderer)
    }

    /// The plain texts on the screen with their places, an open popover's
    /// last.
    fn texts(&mut self, blocks: &Value) -> Vec<(String, iced::Rectangle)> {
        use iced::advanced::widget::{Id, Operation};
        struct Texts(Vec<(String, iced::Rectangle)>);
        impl Operation for Texts {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn text(&mut self, _id: Option<&Id>, bounds: iced::Rectangle, text: &str) {
                self.0.push((text.to_owned(), bounds));
            }
        }
        let (mut ui, renderer) = self.screen(blocks);
        let mut t = Texts(Vec::new());
        ui.operate(&renderer, &mut t);
        t.0
    }

    fn labels(&mut self, blocks: &Value) -> Vec<String> {
        self.texts(blocks).into_iter().map(|(t, _)| t).collect()
    }

    /// What "select all, copy" gives (the `mrkdwn` texts).
    fn copied(&mut self, blocks: &Value) -> String {
        use rustket_ui::widget::selectable::{Copied, SelectAll};
        let (mut ui, renderer) = self.screen(blocks);
        ui.operate(&renderer, &mut SelectAll);
        let mut c = Copied::default();
        ui.operate(&renderer, &mut c);
        c.texts.concat()
    }

    /// Presses the last widget that shows `label`, hands what it publishes
    /// to the controller and returns the interactions this sends.
    fn click(&mut self, blocks: &Value, label: &str) -> Vec<(String, Value)> {
        let (_, at) = self
            .texts(blocks)
            .into_iter()
            .rfind(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("{label} is not shown"));
        let cursor = iced::mouse::Cursor::Available(at.center());
        let (mut ui, mut renderer) = self.screen(blocks);
        let mut msgs = Vec::new();
        let left = iced::mouse::Button::Left;
        for e in [
            iced::mouse::Event::ButtonPressed(left),
            iced::mouse::Event::ButtonReleased(left),
        ] {
            let _ = ui.update(
                &[iced::Event::Mouse(e)],
                cursor,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut msgs,
            );
        }
        for m in msgs {
            match m {
                RenderMsg::UiKit(m) => {
                    let out = self.fx.ui(*m);
                    self.opened.extend(out.effects.into_iter().map(|e| match e {
                        Effect::OpenUrl(u) => u,
                        other => panic!("{other:?}"),
                    }));
                }
                RenderMsg::OpenUrl(u) => self.opened.push(u.to_string()),
                _ => {}
            }
        }
        // The answer came: the element takes input again.
        self.fx.ws.uikit_mut().scratch_mut().loading.clear();
        sent()
    }

    fn open(&mut self, key: &str) {
        self.fx.ws.uikit_mut().scratch_mut().open =
            Some(msg_surface("m1").element_in("blk", 0, key));
    }

    fn stored(&self, action: &str) -> Option<Value> {
        let key = msg_surface("m1").element_in("blk", 0, action);
        self.fx.ws.uikit().scratch().values.get(&key).cloned()
    }
}

fn options(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            json!({"text": {"type": "plain_text", "text": format!("Option {i}")},
                   "value": format!("v{i}")})
        })
        .collect()
}

/// An actions block of app `app1` with these elements.
fn actions(elements: Value) -> Value {
    json!([{"type": "actions", "appId": "app1", "blockId": "blk", "elements": elements}])
}

/// A closed list costs its trigger, however many options it has; an open one
/// shows them.
#[test]
fn a_closed_select_builds_no_options() {
    let mut s = Shown::new();
    for (kind, key) in [
        ("static_select", "el"),
        ("multi_static_select", "el#multi"),
        ("overflow", "el"),
    ] {
        let of = |n: usize| {
            actions(
                json!([{"type": kind, "actionId": "el", "options": options(n),
                "initialValue": "v0"}]),
            )
        };
        s.fx.ws.uikit_mut().scratch_mut().open = None;
        let closed = s.widgets(&of(900));
        assert_eq!(closed, s.widgets(&of(1)), "{kind}");
        s.open(key);
        let open = s.widgets(&of(900));
        assert!(open > closed + 900, "{kind}: {open}");
    }
    for (kind, key) in [("datepicker", "el#cal"), ("time_picker", "el#time")] {
        let blocks = actions(json!([{"type": kind, "actionId": "el"}]));
        s.fx.ws.uikit_mut().scratch_mut().open = None;
        let closed = s.widgets(&blocks);
        s.open(key);
        let open = s.widgets(&blocks);
        assert!(open > closed + 30, "{kind}: {closed} closed, {open} open");
    }
}

/// The options of one element share its request and its confirmation.
#[test]
fn options_share_one_request() {
    use super::elements::overflow_entries;
    use super::render::{Ctx as Slot, Env};
    let mut s = Shown::new();
    let blocks = actions(
        json!([{"type": "overflow", "actionId": "el", "options": options(500),
        "confirm": {"text": "Really?"}}]),
    );
    s.widgets(&blocks);
    let m = message("m1", "alice", blocks.clone());
    let rc = RenderCtx {
        server_id: &s.server_id,
        server: &s.server,
        workspace: &s.fx.ws,
        images: &s.images,
        state: &s.state,
        clock_24h: true,
        use_real_names: false,
        interactive: true,
    };
    let env = Env::message(&m, msg_surface("m1"), &rc, usize::MAX);
    let el = decode_blocks(&blocks)[0].inherited_elements().remove(0);
    let rocketchat::uikit::Element::Overflow { a, options } = &el else {
        panic!("{el:?}");
    };
    let entries = overflow_entries(&env, a, options, Slot::Action);
    let shared: Vec<&Arc<Shared>> = entries
        .iter()
        .filter_map(|e| match e {
            MenuEntry::Item(i) => match &i.on_select {
                UiKitMsg::Pick { from, .. } => Some(from),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(shared.len(), 500);
    assert!(shared.iter().all(|x| Arc::ptr_eq(x, shared[0])));
    assert!(shared[0].confirm.is_some());
}

/// What each element sends when it is used: the bytes the web sends.
#[test]
fn payloads_are_unchanged() {
    let mut s = Shown::new();
    let list = json!([
        {"text": "One", "value": "1"}, {"text": "Two", "value": "2"}, {"text": "Three", "value": "3"}
    ]);
    let expected = |action: &str, value: Option<Value>| {
        let mut payload = json!({"blockId": "blk"});
        if let Some(v) = value {
            payload["value"] = v;
        }
        vec![(
            "app1".to_owned(),
            json!({"type": "blockAction", "actionId": action, "payload": payload,
                   "container": {"type": "message", "id": "m1"},
                   "mid": "m1", "rid": "r1", "triggerId": "T"}),
        )]
    };
    let el = |kind: &str, more: Value| {
        let mut e = json!({"type": kind, "actionId": "el", "options": list});
        for (k, v) in more.as_object().unwrap() {
            e[k] = v.clone();
        }
        actions(json!([e]))
    };
    let ids = json!([{"value": "3"}, {"value": "1"}]);

    let b = el("static_select", json!({}));
    s.open("el");
    assert_eq!(s.click(&b, "Two"), expected("el", Some(json!("2"))));
    assert_eq!(s.stored("el"), Some(json!("2")));
    assert!(s.fx.ws.uikit().scratch().open.is_none(), "choosing closes");

    let mut s = Shown::new();
    let b = el("multi_static_select", json!({"initialOptions": ids}));
    s.open("el#multi");
    let all = Some(json!(["3", "1", "2"]));
    assert_eq!(s.click(&b, "Two"), expected("el", all.clone()));
    assert_eq!(s.stored("el"), all);
    assert_eq!(
        s.click(&b, "Three"),
        expected("el", Some(json!(["1", "2"])))
    );
    assert!(s.fx.ws.uikit().scratch().open.is_some(), "stays open");

    for kind in ["checkbox", "toggle_switch"] {
        let mut s = Shown::new();
        let b = el(kind, json!({"initialOptions": ids}));
        assert_eq!(
            s.click(&b, "Two"),
            expected("el", Some(json!("2"))),
            "{kind}"
        );
        assert_eq!(s.stored("el"), Some(json!(["3", "1", "2"])), "{kind}");
        assert_eq!(
            s.click(&b, "One"),
            expected("el", Some(json!("1"))),
            "{kind}"
        );
        assert_eq!(s.stored("el"), Some(json!(["3", "2"])), "{kind}");
    }

    let mut s = Shown::new();
    let b = el("radio_button", json!({"initialValue": "1"}));
    assert_eq!(s.click(&b, "Three"), expected("el", Some(json!("3"))));

    let mut s = Shown::new();
    let b = el("linear_scale", json!({"minValue": 1, "maxValue": 5}));
    assert_eq!(s.click(&b, "4"), expected("el", Some(json!("4"))));

    let mut s = Shown::new();
    let b = el("datepicker", json!({"initialDate": "2026-11-08"}));
    s.open("el#cal");
    assert_eq!(s.click(&b, "23"), expected("el", Some(json!("2026-11-23"))));

    let mut s = Shown::new();
    let b = el("time_picker", json!({"initialTime": "08:30"}));
    s.open("el#time");
    assert_eq!(s.click(&b, ":45"), expected("el", Some(json!("08:45"))));

    let mut s = Shown::new();
    let b = el("overflow", json!({}));
    s.open("el");
    assert_eq!(s.click(&b, "One"), expected("el", Some(json!("1"))));
    let b = el(
        "overflow",
        json!({"options": [{"text": "Site", "value": "s", "url": "https://example.com/a"}]}),
    );
    s.open("el");
    assert_eq!(s.click(&b, "Site"), expected("el", Some(json!("s"))));
    assert_eq!(s.opened, ["https://example.com/a"]);

    let mut s = Shown::new();
    let b = el("button", json!({"text": "Go", "value": "x"}));
    assert_eq!(s.click(&b, "Go"), expected("el", Some(json!("x"))));
    let b = el(
        "button",
        json!({"text": "Go", "value": "x", "url": "https://example.com"}),
    );
    assert!(s.opened.is_empty());
    assert_eq!(s.click(&b, "Go"), expected("el", None));
    assert_eq!(s.opened, ["https://example.com"]);

    // A confirmation comes first and does not change what is sent; what is
    // refused was not chosen.
    for (kind, open, value, stored) in [
        ("static_select", Some("el"), json!("2"), json!("2")),
        (
            "multi_static_select",
            Some("el#multi"),
            json!(["2"]),
            json!(["2"]),
        ),
        ("checkbox", None, json!("2"), json!(["2"])),
        ("toggle_switch", None, json!("2"), json!(["2"])),
        ("radio_button", None, json!("2"), json!("2")),
    ] {
        let mut s = Shown::new();
        let b = el(kind, json!({"confirm": {"text": "Really?"}}));
        for (label, yes) in [("One", false), ("Two", true)] {
            if let Some(key) = open {
                s.open(key);
            }
            assert_eq!(s.click(&b, label), [], "{kind}");
            assert!(s.fx.ws.uikit().scratch().confirm.is_some(), "{kind}");
            assert_eq!(s.stored("el"), None, "{kind}");
            s.fx.ui(UiKitMsg::Confirmed(yes));
            assert_eq!(s.stored("el"), yes.then(|| stored.clone()), "{kind}");
        }
        assert_eq!(sent(), expected("el", Some(value)), "{kind}");
    }
}

/// Elements of different blocks do not share a selection, an open list or a
/// text because their action ids are the same.
#[test]
fn blocks_keep_their_own_selection() {
    for ids in [["t1", "t2"], ["", ""]] {
        let row = |id: &str, name: &str| {
            json!({"type": "section", "appId": "app1", "blockId": id,
                "text": name, "accessory": {"type": "multi_static_select", "actionId": "assign",
                    "options": [{"text": format!("{name} A"), "value": format!("{name}-a")}]}})
        };
        let blocks = json!([row(ids[0], "First"), row(ids[1], "Second")]);
        let mut s = Shown::new();
        for (i, name) in ["First", "Second"].iter().enumerate() {
            let key = msg_surface("m1").element_in(ids[i], i, "assign#multi");
            s.fx.ws.uikit_mut().scratch_mut().open = Some(key);
            let label = format!("{name} A");
            let labels = s.labels(&blocks);
            assert!(labels.contains(&label), "{labels:?}");
            let other = if i == 0 { "Second A" } else { "First A" };
            let shown = labels.iter().filter(|l| *l == other).count();
            assert_eq!(shown, i, "only in the trigger that chose it");
            let out = s.click(&blocks, &label);
            assert_eq!(out.len(), 1, "{label}");
            assert_eq!(out[0].1["payload"]["value"], json!([format!("{name}-a")]));
        }
    }
    // Twins that nothing tells apart open one list at a time.
    let mut s = Shown::new();
    let twin = json!({"type": "static_select", "actionId": "el", "options": options(100)});
    s.open("el");
    let one = s.widgets(&actions(json!([twin])));
    let five = s.widgets(&actions(Value::Array(vec![twin; 5])));
    assert!(five < one + 100, "{one} and {five}");
}

/// The selection is computed from what is stored at the click, not from what
/// the row showed when it was built.
#[test]
fn toggling_twice_restores_the_selection() {
    for (whole, emitted) in [(true, json!(["a"])), (false, json!("b"))] {
        let mut s = Shown::new();
        s.fx.ws.apply_message(message("m1", "one", json!([])));
        let toggle = UiKitMsg::Toggle {
            from: Arc::new(Shared {
                req: req(msg_surface("m1"), Some("app1"), "blk", "el", None),
                emit: true,
                confirm: None,
            }),
            shown: Arc::new(vec!["a".into()]),
            option: "b".into(),
            whole,
        };
        s.fx.ui(toggle.clone());
        assert_eq!(s.stored("el"), Some(json!(["a", "b"])));
        s.fx.ui(toggle);
        assert_eq!(s.stored("el"), Some(json!(["a"])));
        let values: Vec<Value> = sent()
            .into_iter()
            .map(|(_, i)| i["payload"]["value"].clone())
            .collect();
        assert_eq!(values[1], emitted);
    }
}

fn count(s: &str, c: char) -> usize {
    s.chars().filter(|x| *x == c).count()
}

/// All texts of a message's blocks come out of one budget, what is left out
/// is behind "Show more", and each click shows a step of it.
#[test]
fn block_texts_share_one_budget() {
    use crate::room::render::fold::{EXPAND_REST, EXPAND_STEP, ROW_FOLDED_CHARS};
    for kind in ["plain_text", "mrkdwn"] {
        let mut s = Shown::new();
        let text = json!({"type": kind, "text": "x".repeat(3_000)});
        let blocks: Value = (0..40)
            .map(|_| json!({"type": "section", "text": text, "fields": [text]}))
            .collect();
        let shown = |s: &mut Shown| match kind {
            "mrkdwn" => count(&s.copied(&blocks), 'x'),
            _ => s.labels(&blocks).iter().map(|l| count(l, 'x')).sum(),
        };
        let folded = shown(&mut s);
        assert!(
            folded > 15_000 && folded <= ROW_FOLDED_CHARS,
            "{kind}: {folded}"
        );
        let more = |s: &mut Shown| s.labels(&blocks).iter().any(|l| l == "Show more");
        assert!(more(&mut s), "{kind}");
        s.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_REST));
        let once = shown(&mut s);
        assert!(
            once > folded && once <= ROW_FOLDED_CHARS + EXPAND_STEP,
            "{kind}: {once}"
        );
        for _ in 0..4 {
            s.state
                .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_REST));
        }
        assert_eq!(shown(&mut s), 240_000, "{kind}");
        assert!(!more(&mut s), "{kind}");
    }
}

/// Widgets without a text are charged as well.
#[test]
fn empty_parts_are_charged() {
    let of = |block: Value| Value::Array(vec![block; 50]);
    let empty = json!({"type": "mrkdwn", "text": ""});
    let check =
        json!({"type": "checkbox", "actionId": "c", "options": vec![json!({"value": "v"}); 90]});
    let scale = json!({"type": "linear_scale", "actionId": "s", "minValue": 0, "maxValue": 100});
    let icon = json!({"type": "icon", "icon": "info"});
    for block in [
        json!({"type": "section", "fields": vec![empty.clone(); 25]}),
        json!({"type": "context", "elements": vec![empty.clone(); 25]}),
        json!({"type": "context", "elements": vec![json!({"type": "image", "imageUrl": "x"}); 25]}),
        json!({"type": "preview", "title": vec![empty.clone(); 25], "description": vec![empty; 25]}),
        json!({"type": "actions", "elements": vec![check; 5]}),
        json!({"type": "actions", "elements": vec![scale; 5]}),
        json!({"type": "info_card", "rows": vec![json!({"elements": vec![icon; 25]}); 25]}),
    ] {
        let kind = block["type"].clone();
        let n = Shown::new().widgets(&of(block));
        assert!(n < 8_000, "{kind}: {n} widgets");
    }
}

/// An element whose label does not fit is not shown with a part of it; a list
/// shows the options before the one that does not fit.
#[test]
fn elements_are_whole_or_hidden() {
    let mut s = Shown::new();
    let button = |text: String| json!({"type": "button", "actionId": "b", "text": text});
    let blocks = actions(json!([
        button("First".into()),
        button(format!("Keep my account. {}", "z".repeat(20_000))),
        button("Last".into())
    ]));
    let labels = s.labels(&blocks);
    assert!(labels.iter().any(|l| l == "First"), "{labels:?}");
    assert!(!labels.iter().any(|l| l.starts_with("Keep")), "{labels:?}");
    assert!(!labels.iter().any(|l| l == "Last"), "{labels:?}");
    assert!(labels.iter().any(|l| l == "Show more"), "{labels:?}");

    let blocks = actions(json!([{"type": "checkbox", "actionId": "c", "options": options(900)}]));
    let labels = s.labels(&blocks);
    let shown = labels.iter().filter(|l| l.starts_with("Option")).count();
    assert!((200..=400).contains(&shown), "{shown}");
    assert!(labels.iter().any(|l| l == "Show more"), "{labels:?}");
}

/// Messages of ordinary apps, large ones too, are shown whole.
#[test]
fn ordinary_app_messages_are_whole() {
    let whole = |blocks: &Value, last: &str| {
        let mut s = Shown::new();
        let shown = s.labels(blocks).concat() + &s.copied(blocks);
        assert!(shown.contains(last), "{last} is missing");
        assert!(!s.labels(blocks).iter().any(|l| l == "Show more"), "{last}");
    };
    // A poll of 20 options, each with a button and the names of its voters.
    let names = "Alexandra Konstantinopolskaya, ".repeat(10);
    let mut poll = vec![json!({"type": "section", "text": {"type": "mrkdwn",
        "text": "*Where do we go?*"}})];
    for i in 0..20 {
        poll.push(
            json!({"type": "section", "appId": "app1", "blockId": format!("o{i}"),
            "text": {"type": "mrkdwn", "text": format!("*{i}.* A place with quite a long name")},
            "accessory": {"type": "button", "actionId": "vote", "value": format!("{i}"),
                "text": {"type": "plain_text", "text": format!("Vote {i}")}}}),
        );
        poll.push(json!({"type": "context", "elements": [
            {"type": "mrkdwn", "text": format!("{names} voter {i}")}]}));
    }
    whole(&Value::Array(poll), "voter 19");
    // A form with a select of 300 members, 50 blocks of report rows.
    whole(
        &actions(
            json!([{"type": "static_select", "actionId": "who", "options": options(300)},
            {"type": "button", "actionId": "ok", "text": "Assign"}]),
        ),
        "Assign",
    );
    let rows: Value = (0..50)
        .map(|i| {
            json!({"type": "section", "fields": [
                {"type": "mrkdwn", "text": format!("*Service {i}*\nup since yesterday")},
                {"type": "mrkdwn", "text": format!("latency row {i}")}]})
        })
        .collect();
    whole(&rows, "row 49");
}

/// An element with an id too long to keep is drawn and does nothing.
#[test]
fn an_inert_element_sends_nothing() {
    let id = "i".repeat(rocketchat::uikit::blocks::MAX_ID_BYTES + 1);
    let mut s = Shown::new();
    let b = actions(json!([
        {"type": "button", "actionId": id, "text": "Go"},
        {"type": "button", "actionId": id, "text": "Open", "url": "https://example.com"},
        {"type": "checkbox", "actionId": id, "options": options(1)}
    ]));
    for label in ["Go", "Open", "Option 0"] {
        assert_eq!(s.click(&b, label), [], "{label}");
    }
    assert!(s.fx.ws.uikit().scratch().values.is_empty());
}

/// Whatever a label says, the host is named beside it.
#[test]
fn every_link_control_names_its_host() {
    use super::elements::icon_button_tip;
    use super::link;
    let url = "https://www.bank.example@evil.example/www.bank.example";
    let l = link(url).unwrap();
    assert_eq!((&*l.url, l.host.as_str()), (url, "evil.example"));
    assert!(link("javascript:alert(1)").is_none());
    assert_eq!(
        link("mailto:bob@evil.example").unwrap().host,
        "bob@evil.example"
    );
    // The end of a long name says whose it is.
    let deep = format!("https://{}evil.example/", "www.bank.example.".repeat(10));
    let host = link(&deep).unwrap().host;
    assert!(
        host.starts_with('…') && host.ends_with(".evil.example"),
        "{host}"
    );
    assert_eq!(host.chars().count(), 100);

    let tip = |label: &str, url: Option<&str>| {
        let mut e = json!({"type": "icon_button", "icon": {"icon": "info"}, "label": label});
        if let Some(u) = url {
            e["url"] = json!(u);
        }
        icon_button_tip(&rocketchat::uikit::Element::from_value(&e))
    };
    assert_eq!(tip("Info", None), "Info");
    assert_eq!(tip("", Some(url)), "evil.example");
    assert_eq!(
        tip("bank.example", Some(url)),
        "bank.example (evil.example)"
    );

    let mut s = Shown::new();
    let menu = actions(json!([{"type": "overflow", "actionId": "el", "options": [
        {"text": "bank.example", "value": "1", "url": url},
        {"text": "Rename", "value": "2"}]}]));
    s.open("el");
    let labels = s.labels(&menu);
    assert_eq!(labels.iter().filter(|l| *l == "evil.example").count(), 1);
    let preview = json!([{"type": "preview", "externalUrl": url,
        "title": ["bank.example"], "description": ["text"]}]);
    let labels = s.labels(&preview);
    assert!(labels.iter().any(|l| l == "evil.example"), "{labels:?}");
    // However the title is made, the host stands right under or beside it.
    for title in [
        format!("bank.example{}", "\n".repeat(300)),
        format!("{}bank.example", "\n ".repeat(300)),
        "bank.example ".repeat(1_000),
        "W".repeat(5_000),
    ] {
        let texts = s.texts(&json!([{"type": "preview", "externalUrl": url, "title": [title]}]));
        let (_, host) = texts.iter().find(|(t, _)| t == "evil.example").unwrap();
        assert!(host.y < 400.0, "{host:?}");
    }
    // Without an address there is nothing to name.
    let plain = json!([{"type": "preview", "title": ["bank.example"], "description": []}]);
    assert_eq!(s.labels(&plain), ["bank.example"]);
}

/// The host under a menu's link takes no room from its label.
#[test]
fn a_menu_link_keeps_its_label() {
    let mut s = Shown::new();
    let label = "Open the ticket in Confluence";
    let menu = |more: Value| {
        let mut o = json!({"text": label, "value": "1"});
        if let Some(u) = more.as_str() {
            o["url"] = json!(u);
        }
        actions(json!([{"type": "overflow", "actionId": "el", "options": [o]}]))
    };
    s.open("el");
    let mut place = |more: Value| {
        let texts = s.texts(&menu(more));
        texts.into_iter().rfind(|(t, _)| t == label).unwrap().1
    };
    let plain = place(Value::Null);
    let link = place(json!("https://confluence.company-name.example.com/x"));
    // The icon and its gap are all a link takes.
    assert!(link.width + 32.0 >= plain.width, "{link:?} {plain:?}");
}

/// Pictures from other hosts cost what a picture costs, each address once.
#[test]
fn block_pictures_are_charged() {
    use crate::room::render::fold::{PICTURE_COST, ROW_FOLDED_CHARS};
    let picture = |u: String| json!({"type": "image", "imageUrl": u, "altText": "p"});
    let context = |url: &dyn Fn(usize) -> String| -> Value {
        (0..50)
            .map(|i| {
                let all: Vec<Value> = (0..5).map(|k| picture(url(5 * i + k))).collect();
                json!({"type": "context", "elements": all})
            })
            .collect()
    };
    let foreign = |i: usize| format!("https://pics.example.org/{i}.png");
    let section =
        |i: usize| json!({"type": "section", "text": "t", "accessory": picture(foreign(i))});
    let preview = |i: usize| {
        json!({"type": "preview", "title": ["t"], "externalUrl": "https://example.org",
            "thumb": {"url": foreign(2 * i)},
            "preview": {"url": foreign(2 * i + 1), "dimensions": {"width": 1, "height": 1}}})
    };
    for blocks in [
        context(&foreign),
        (0..50).map(|i| picture(foreign(i))).collect(),
        (0..50).map(section).collect(),
        (0..50).map(preview).collect(),
    ] {
        let mut s = Shown::new();
        assert!(s.labels(&blocks).iter().any(|l| l == "Show more"));
        let asked = s.images.queued();
        assert!(
            asked > 20 && asked <= ROW_FOLDED_CHARS / PICTURE_COST,
            "{asked}"
        );
    }
    // One icon in every row, and the server's own avatars, stay whole.
    for (blocks, n) in [
        (context(&|_| foreign(0)), 1),
        (context(&|i| format!("/avatar/user{i}")), 250),
    ] {
        let mut s = Shown::new();
        assert!(!s.labels(&blocks).iter().any(|l| l == "Show more"));
        assert_eq!(s.images.queued(), n);
    }
}

/// What the reader types is not taken from the message's budget.
#[test]
fn typed_text_does_not_hide_its_field() {
    let mut s = Shown::new();
    let of = |initial: &str| {
        json!([{"type": "input", "blockId": "blk", "label": "Reason",
            "element": {"type": "plain_text_input", "actionId": "el", "initialValue": initial}},
            {"type": "section", "text": "after"}])
    };
    let after = |s: &mut Shown, b: &Value| s.labels(b).iter().any(|l| l == "after");
    let long = "x".repeat(20_000);
    assert!(!after(&mut s, &of(&long)), "the message's own text counts");
    let key = msg_surface("m1").element_in("blk", 0, "el");
    s.fx.ws
        .uikit_mut()
        .scratch_mut()
        .texts
        .insert(key, long.clone());
    assert!(after(&mut s, &of("")));
}

/// A view pass asks for the pictures of every message on the screen and does
/// not read the blocks again for it; new blocks are read.
#[test]
fn row_keys_do_not_read_the_blocks_again() {
    use super::cache::READS;
    let mut s = Shown::new();
    let picture = "https://pics.example.org/a.png";
    let list = json!({"type": "static_select", "actionId": "el", "options": options(1_000)});
    let mut all: Vec<RcMessage> = (0..6)
        .map(|i| {
            let blocks = json!([{"type": "actions", "elements": vec![list.clone(); 4]},
                {"type": "image", "imageUrl": picture}]);
            message(&format!("m{i}"), "alice", blocks)
        })
        .collect();
    let keys = |s: &Shown, all: &[RcMessage]| -> Vec<u64> {
        all.iter()
            .map(|m| super::row_key(&s.fx.ws, &s.images, &s.server, m))
            .collect()
    };
    // One that failed is asked for again by the rows when it is due.
    let missing = keys(&s, &all);
    let gone = || Err(rocketchat::Error::Timeout("x").into());
    s.images.finish(&s.server_id, 0, picture.into(), gone());
    let failed = keys(&s, &all);
    s.images.retry_failed(&s.server_id);
    let first = keys(&s, &all);
    assert!(missing[0] != failed[0] && failed[0] != first[0]);
    let reads = READS.with(std::cell::Cell::get);
    for _ in 0..3 {
        assert_eq!(keys(&s, &all), first);
    }
    assert_eq!(READS.with(std::cell::Cell::get), reads);
    // The picture arrives: every row is built again.
    let loaded = crate::images::Loaded {
        handle: iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
        width: 1,
        height: 1,
    };
    assert!(s.images.finish(
        &s.server_id,
        s.images.generation(&s.server_id),
        picture.into(),
        Ok(crate::images::Fetched::Image(loaded)),
    ));
    let loaded = keys(&s, &all);
    assert!(loaded.iter().zip(&first).all(|(a, b)| a != b));
    // An edit without the picture.
    all[0].blocks = Some(json!([{"type": "divider"}]));
    assert_ne!(keys(&s, &all[..1]), loaded[..1]);
    assert_eq!(READS.with(std::cell::Cell::get), reads + 1);
    // A page of messages with long addresses.
    let page: Vec<RcMessage> = (0..60)
        .map(|m| {
            let picture = |i: usize| {
                json!({"type": "image", "altText": "p",
                "imageUrl": format!("/{m}/{i}/{}", "a".repeat(1_000))})
            };
            let blocks = (0..4)
                .map(|b| {
                    json!({"type": "context",
                    "elements": (0..25).map(|i| picture(25 * b + i)).collect::<Vec<_>>()})
                })
                .collect();
            message(&format!("long{m}"), "alice", blocks)
        })
        .collect();
    let first = keys(&s, &page);
    let reads = READS.with(std::cell::Cell::get);
    assert_eq!(keys(&s, &page), first);
    assert_eq!(READS.with(std::cell::Cell::get), reads);
    // A room of an app, scrolled back past the decoded blocks that are kept.
    let far: Vec<RcMessage> = (0..700)
        .map(|m| {
            let blocks = json!([{"type": "image", "altText": "p", "imageUrl": picture}]);
            message(&format!("far{m}"), "alice", blocks)
        })
        .collect();
    let first = keys(&s, &far);
    let reads = READS.with(std::cell::Cell::get);
    assert_eq!(keys(&s, &far), first);
    assert_eq!(READS.with(std::cell::Cell::get), reads);
}

/// The address of a picture has the limit of a link, a relative one too.
#[test]
fn picture_addresses_have_a_limit() {
    use super::render::resolve_image_url;
    use crate::room::render::MAX_URL_LEN;
    let server = ServerUrl::parse("https://chat.example.com").unwrap();
    for start in ["/", "https://pics.example.org/"] {
        let of = |len: usize| format!("{start}{}", "a".repeat(len - start.len()));
        assert!(resolve_image_url(&server, &of(MAX_URL_LEN)).is_some());
        assert!(resolve_image_url(&server, &of(MAX_URL_LEN + 1)).is_none());
    }
}

/// A link where the budget ends is not drawn as its source, and a long text
/// says that there is more.
#[test]
fn a_link_at_the_cut_stays_a_link() {
    let url = "https://jira.example.com/browse/projects/exports/issues/ABC-1234?tab=history";
    for source in [format!("[ABC-1234]({url})"), format!("<{url}|ABC-1234>")] {
        for before in (16_250..=16_350).step_by(10) {
            let text = "x ".repeat(before / 2) + &source;
            let blocks = json!([{"type": "section", "text": {"type": "mrkdwn", "text": text}}]);
            let mut s = Shown::new();
            let shown = s.copied(&blocks);
            assert!(!shown.contains("jira"), "{source} after {before}");
        }
    }
    let end = "The last line";
    let text = format!("{}{end}", "word ".repeat(6_000));
    let blocks = json!([{"type": "section", "text": {"type": "mrkdwn", "text": text}}]);
    let mut s = Shown::new();
    let more = |s: &mut Shown| s.labels(&blocks).iter().any(|l| l == "Show more");
    assert!(more(&mut s));
    s.state.handle(&RenderMsg::ShowMore(
        "m1".into(),
        crate::room::render::fold::EXPAND_REST,
    ));
    assert!(s.copied(&blocks).contains(end));
    assert!(!more(&mut s));
}

/// A text whose addresses alone end it early, although what it shows is
/// short: the rest and what comes after it are behind "Show more".
#[test]
fn a_text_ended_by_its_addresses_says_so() {
    let link = |i: usize| format!("[link{i}.](https://a.example/{i}/{})\n", "a".repeat(1_000));
    let text: String = (0..40).map(link).collect();
    let blocks = json!([{"type": "section", "text": {"type": "mrkdwn", "text": text}},
        {"type": "section", "text": "after"}]);
    let mut s = Shown::new();
    let has = |s: &mut Shown, label: &str| s.labels(&blocks).iter().any(|l| l == label);
    let links = |s: &mut Shown| {
        let c = s.copied(&blocks);
        (0..40).filter(|i| c.contains(&format!("link{i}."))).count()
    };
    let folded = links(&mut s);
    assert!(folded > 10 && folded < 40, "{folded}");
    assert!(has(&mut s, "Show more") && !has(&mut s, "after"));
    s.state.handle(&RenderMsg::ShowMore(
        "m1".into(),
        crate::room::render::fold::EXPAND_REST,
    ));
    assert_eq!(links(&mut s), 40);
    assert!(!has(&mut s, "Show more") && has(&mut s, "after"));
}

/// A long menu scrolls: every option keeps its height and the menu fits the
/// window.
#[test]
fn a_long_menu_keeps_its_options() {
    let mut s = Shown::new();
    s.height = 700.0;
    let links: Vec<Value> = (0..40)
        .map(|i| {
            json!({"text": format!("Open {i}"), "value": "v",
            "url": format!("https://h{i}.example/")})
        })
        .collect();
    let blocks = actions(json!([{"type": "overflow", "actionId": "el", "options": links}]));
    s.open("el");
    let texts = s.texts(&blocks);
    for i in 0..40 {
        for label in [format!("Open {i}"), format!("h{i}.example")] {
            let (_, at) = texts.iter().find(|(t, _)| *t == label).unwrap();
            assert!(at.height > 10.0, "{label}: {at:?}");
        }
    }
}

/// A list shorter than the app's says so, whatever the filter finds.
#[test]
fn a_shortened_list_says_so() {
    let max = rocketchat::uikit::blocks::MAX_OPTIONS;
    let note = format!("Only the first {max} options are shown");
    for (kind, key) in [
        ("static_select", "el"),
        ("multi_static_select", "el#multi"),
        ("overflow", "el"),
        ("checkbox", ""),
    ] {
        for (n, cut) in [(2, false), (max + 1, true)] {
            let blocks = actions(json!([{"type": kind, "actionId": "el", "options": options(n)}]));
            let mut s = Shown::new();
            for _ in 0..2 {
                s.state.handle(&RenderMsg::ShowMore(
                    "m1".into(),
                    crate::room::render::fold::EXPAND_REST,
                ));
            }
            s.open(key);
            // In a list that opens the note stands above the options.
            if cut && !key.is_empty() {
                s.height = 700.0;
                let texts = s.texts(&blocks);
                let (_, at) = texts.iter().find(|(t, _)| *t == note).unwrap();
                assert!(at.height > 10.0 && at.y < 300.0, "{kind}: {at:?}");
                let (_, option) = texts.iter().rfind(|(t, _)| t == "Option 0").unwrap();
                assert!(at.y < option.y, "{kind}: {at:?} {option:?}");
            }
            s.fx.ws.uikit_mut().scratch_mut().filter = "no such".into();
            assert_eq!(s.labels(&blocks).contains(&note), cut, "{kind}");
        }
    }
}

// --- whose app gets a click ----------------------------------------------------------

/// Button `go` of `app` with `value` in message `mid`.
fn go(mid: &str, app: &str, value: &str) -> ActionRequest {
    req(msg_surface(mid), Some(app), "blk", "go", Some(json!(value)))
}

/// `mention-core` buttons act with the reader's rights: they pass for people
/// mentioned in the reader's own message, else the question names them.
#[test]
fn a_mention_button_asks_unless_it_is_mine() {
    let bob = r#"[{"_id":"SLiu9igvh94B9T9Xu","username":"bob"}]"#;
    let mention = |action: &str, value: &str| {
        let m = mention_message();
        req(
            msg_surface(&m.id),
            Some("mention-core"),
            "vSxru3XTbnFh8HJrc",
            action,
            Some(json!(value)),
        )
    };
    let with = |uid: &str, mentions: bool| {
        let mut fx = Fx::new();
        sent();
        let eph = mention_message();
        let mut mine = message("vSxru3XTbnFh8HJrc", uid, json!([]));
        mine.mentions = eph.mentions.clone().filter(|_| mentions);
        fx.ws.apply_message(mine);
        fx.ws.apply_ephemeral_message(eph);
        fx
    };
    for action in ["add-users", "share-message"] {
        let mut fx = with("me", true);
        assert_eq!(fx.click(&mention(action, bob)), None, "{action}");
        assert_eq!(sent().len(), 1, "{action}");
        // Not my message, or nobody mentioned in it.
        for mut fx in [with("alice", true), with("me", false), {
            let mut fx = with("me", true);
            fx.ws.apply_message_deleted("r1", "vSxru3XTbnFh8HJrc");
            fx
        }] {
            let q = fx.click(&mention(action, bob)).unwrap();
            assert!(q.why.contains("“@bob”"), "{}", q.why);
            assert!(sent().is_empty(), "{action}");
        }
        // Somebody else beside the one mentioned; a name on another's id.
        for (list, name) in [
            (
                r#"[{"_id":"SLiu9igvh94B9T9Xu","username":"bob"},{"_id":"M","username":"mallory"}]"#,
                "mallory",
            ),
            (r#"[{"_id":"M","username":"bob"}]"#, "bob"),
            (
                r#"[{"_id":"SLiu9igvh94B9T9Xu","username":"mallory"}]"#,
                "mallory",
            ),
        ] {
            let q = with("me", true).click(&mention(action, list)).unwrap();
            assert!(q.why.contains(name), "{}", q.why);
            assert_eq!(
                q.why.contains("“M”"),
                action == "share-message" && list.contains("\"M\"")
            );
        }
    }
    // Among many, those who are not mentioned are named.
    let entry = |i: usize| json!({"_id": format!("U{i}"), "username": format!("friend{i}")});
    let mut many: Vec<Value> = (0..7).map(entry).collect();
    let mut fx = with("me", true);
    let mut mine = message("vSxru3XTbnFh8HJrc", "me", json!([]));
    mine.mentions = serde_json::from_value(json!(many)).unwrap();
    fx.ws.apply_message(mine);
    assert_eq!(
        fx.click(&mention("add-users", &json!(many).to_string())),
        None
    );
    sent();
    many.push(json!({"_id": "M", "username": "mallory"}));
    let q = fx
        .click(&mention("add-users", &json!(many).to_string()))
        .unwrap();
    assert!(
        q.why.contains("“@mallory”") && q.why.contains("\n+3"),
        "{}",
        q.why
    );
    // What cannot be read asks too; "do nothing" never does.
    for value in ["", "[]", "{}", r#"[{"username":"bob"}]"#] {
        assert!(
            with("me", true)
                .click(&mention("add-users", value))
                .is_some()
        );
    }
    assert!(with("me", true).click(&mention("other", bob)).is_some());
    assert_eq!(with("alice", false).click(&mention("dismiss", bob)), None);
    assert_eq!(sent().len(), 1);
}

/// A person's message with an app's button: one question for the button, the
/// click goes out after the yes and not after a no.
#[test]
fn a_forged_button_asks_once() {
    let mut fx = Fx::new();
    sent();
    fx.ws.apply_message(message("m1", "alice", json!([])));
    let r = go("m1", "app1", "x");
    let q = fx.click(&r).unwrap();
    assert_eq!(q.app, "“One” @one.bot");
    assert!(q.why.contains("“@alice”"), "{}", q.why);
    assert_eq!(
        q.sent,
        [("actionId", "go"), ("blockId", "blk"), ("value", "x")].map(|(k, v)| (k, v.to_owned()))
    );
    let key = r.key();
    assert!(sent().is_empty());
    assert!(!fx.ws.uikit().scratch().values.contains_key(&key));
    // A no: nothing sent, nothing chosen, and the next click asks again.
    fx.reply(q, false);
    assert!(sent().is_empty());
    assert!(!fx.ws.uikit().scratch().values.contains_key(&key));
    let q = fx.click(&r).unwrap();
    fx.reply(q, true);
    let out = sent();
    assert_eq!((out.len(), out[0].0.as_str()), (1, "app1"));
    assert_eq!(out[0].1["payload"], json!({"blockId": "blk", "value": "x"}));
    assert_eq!(fx.ws.uikit().scratch().values.get(&key), Some(&json!("x")));
    assert_eq!(fx.click(&r), None);
    assert_eq!(sent().len(), 1);
    // The same action elsewhere, or of another app, is another button.
    fx.ws.apply_message(message("m2", "alice", json!([])));
    assert!(fx.click(&go("m2", "app1", "x")).is_some());
    assert!(fx.click(&go("m1", "fake-app-id", "x")).is_some());
    assert!(fx.click(&go("m1", "no-such-app", "x")).is_some());
    assert!(sent().is_empty());
}

/// The app itself wrote the message: no question, whatever the button. The
/// user of one app does not speak for another.
#[test]
fn an_apps_own_message_never_asks() {
    let mut fx = Fx::new();
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    for i in 0..100 {
        assert_eq!(fx.click(&go("m1", "app1", &i.to_string())), None);
    }
    assert_eq!(sent().len(), 100);
    let q = fx.click(&go("m1", "fake-app-id", "x")).unwrap();
    assert!(q.why.contains("“@one.bot”"), "{}", q.why);
    assert!(sent().is_empty());
}

/// A yes counts for the action, the value and the address it was given to.
#[test]
fn an_edited_button_asks_again() {
    let mut fx = Fx::new();
    sent();
    fx.ws.apply_message(message("m1", "alice", json!([])));
    let r = go("m1", "app1", "x");
    let q = fx.click(&r).unwrap();
    // Edited while the question is up: what it showed is what goes out.
    fx.ws
        .apply_message(message("m1", "alice", json!([{"type": "divider"}])));
    fx.reply(q, true);
    assert_eq!(sent()[0].1["payload"]["value"], "x");
    let changed = [
        ActionRequest {
            value: Some(json!("y")),
            ..r.clone()
        },
        ActionRequest {
            action_id: "other".into(),
            ..r.clone()
        },
        ActionRequest {
            block_id: "other".into(),
            ..r.clone()
        },
        ActionRequest {
            url: Some("https://example.com/".into()),
            ..r.clone()
        },
    ];
    for c in changed {
        let q = fx.click(&c).unwrap();
        let url = String::from("https://example.com/");
        assert_eq!(
            q.opens,
            c.url.is_some().then(|| ("example.com".to_owned(), url))
        );
    }
    assert!(sent().is_empty());
    assert_eq!(fx.click(&r), None);
}

/// A yes to a button is about the message as the person saw it: an edited
/// message asks again. A field that is typed into keeps its answer.
#[test]
fn a_yes_is_about_the_message_as_it_was() {
    let mut fx = Fx::new();
    sent();
    let write = |fx: &mut Fx, text: &str, at: i64| {
        let mut m = message("m1", "alice", json!([]));
        m.msg = text.into();
        fx.ws.apply_message(if at == 0 { m } else { edited(m, at) });
    };
    write(&mut fx, "Lunch?", 0);
    let r = go("m1", "app1", "x");
    let q = fx.click(&r).unwrap();
    assert_eq!(q.changed, None);
    fx.reply(q, true);
    assert_eq!(fx.click(&r), None);
    assert_eq!(sent().len(), 2);
    write(&mut fx, "Another\nquestion?", 1);
    let mut q = fx.click(&r).unwrap();
    assert_eq!(q.changed, None, "edited before the click");
    assert!(!q.refresh(&fx.ws));
    // Edited under the question: it shows the text, and the yes is about it.
    write(&mut fx, "A third\nquestion?", 2);
    assert!(q.refresh(&fx.ws));
    assert_eq!(q.changed.as_deref(), Some("A third question?"));
    assert!(!q.refresh(&fx.ws));
    fx.reply(q, true);
    assert_eq!(sent().len(), 1);
    assert_eq!(fx.click(&r), None);
    assert_eq!(sent().len(), 1);

    let typed = |fx: &mut Fx, text: &str| {
        let mut r = go("m1", "app1", text);
        r.action_id = "field".into();
        let msg = UiKitMsg::Text {
            req: r,
            dispatch: true,
        };
        asked(fx.ui(msg))
    };
    let q = typed(&mut fx, "s").unwrap();
    fx.reply(q, true);
    write(&mut fx, "Edited at each letter", 3);
    assert_eq!(typed(&mut fx, "se"), None);
    assert_eq!(sent().len(), 2);
}

/// An edit while the click waits for its author is told in the question.
#[tokio::test]
async fn an_edit_during_the_lookup_is_told() {
    let (rest, _seen) = lookups(Some("")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    fx.ws.apply_message(message("m1", "one", json!([])));
    assert!(fx.press(&go("m1", "app1", "x")).effects.is_empty());
    fx.ws
        .apply_message(edited(message("m1", "one", json!([])), 1));
    let m = Msg::Ask(ask::Msg::Found(Box::new(ask::Found {
        uid: "one".into(),
        author: None,
    })));
    let q = asked(controller::update(&mut fx.ctx(), m)).unwrap();
    assert_eq!(q.changed.as_deref(), Some("fallback"));
}

/// `bot`, an alias or a name are the sender's to write; only the user record
/// counts.
#[test]
fn a_bot_mark_in_the_message_proves_nothing() {
    let mut fx = Fx::new();
    let mut m = serde_json::to_value(message("m1", "alice", json!([]))).unwrap();
    m["bot"] = json!({"i": "app1"});
    m["alias"] = json!("One");
    m["appId"] = json!("app1");
    m["u"] = json!({"_id": "alice", "username": "one.bot", "name": "One", "type": "app"});
    fx.ws.apply_message(serde_json::from_value(m).unwrap());
    let q = fx.click(&go("m1", "app1", "x")).unwrap();
    assert!(q.why.contains("“@alice”"), "{}", q.why);
}

/// Offline, or with an answer about somebody else, the click asks and the
/// next one looks again.
#[test]
fn an_unknown_author_asks() {
    let mut fx = Fx::strange();
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let r = go("m1", "app1", "x");
    let unknown = crate::i18n::t!("uikit.ask_author_unknown").into_owned();
    let q = fx.click(&r).unwrap();
    assert_eq!(q.why, unknown);
    assert!(q.app.contains("“app1”"), "{}", q.app);
    // `users.info` finds a username as well as an id.
    let user = |id: &str| rocketchat::models::User {
        id: id.into(),
        username: Some("one.bot".into()),
        kind: Some("app".into()),
        ..Default::default()
    };
    assert_eq!(Author::of("one", &user("other")), None);
    assert_eq!(
        Author::of("one", &user("one")),
        Some(author(true, "one.bot"))
    );
    // An app's user, but the list of apps is not there.
    let store = fx.ws.uikit_mut();
    store
        .consent_mut()
        .set_author("one", author(true, "one.bot"));
    assert_eq!(fx.click(&r).unwrap().why, unknown);
    fx.ws.uikit_mut().set_apps(apps());
    assert_eq!(fx.click(&r), None);
    assert_eq!(sent().len(), 1);
}

/// A server for `users.info` and `apps/installed` and the paths it was asked
/// for; `silent`: it takes requests whose path has this in it and never
/// answers.
async fn lookups(
    silent: Option<&'static str>,
) -> (rocketchat::RestClient, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut head = Vec::new();
            let mut chunk = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut chunk).await {
                    Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
            log.lock().unwrap().push(path.clone());
            if silent.is_some_and(|s| path.contains(s)) {
                open.push(sock);
                continue;
            }
            let body = if path.contains("users.info") {
                let uid = path.rsplit('=').next().unwrap();
                json!({"success": true, "user": {"_id": uid, "type": "app",
                       "username": format!("{uid}.bot")}})
            } else {
                json!({"success": true, "apps": [
                    {"id": "app1", "name": "One", "nameSlug": "one"}]})
            }
            .to_string();
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(answer.as_bytes()).await;
        }
    });
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let rest = rocketchat::RestClient::new(url, &tls).unwrap();
    rest.set_credentials(Some(rocketchat::Credentials::new("me", "tok")));
    (rest, seen)
}

/// A room full of an app's messages asks the server for nothing; the first
/// click asks for the author and the apps, further ones for nothing.
#[tokio::test]
async fn an_author_is_looked_up_once() {
    let (rest, seen) = lookups(None).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    sent();
    let mut s = Shown::new();
    for i in 0..100 {
        let b = actions(json!([{"type": "button", "actionId": "go", "text": "Go"}]));
        let m = message(&format!("m{i}"), "one", b.clone());
        s.widgets(&b);
        fx.ws.apply_message(m);
    }
    assert!(seen.lock().unwrap().is_empty());
    let click = |fx: &mut Fx, mid: &str| {
        fx.ui(UiKitMsg::Change {
            req: go(mid, "app1", "x"),
            emit: true,
            confirm: None,
        })
    };
    let first = click(&mut fx, "m1");
    let second = click(&mut fx, "m2");
    // The same one again: it is held once.
    let again = click(&mut fx, "m1");
    assert!(sent().is_empty());
    for mid in ["m1", "m2"] {
        let key = go(mid, "app1", "x").key();
        assert!(fx.ws.uikit().scratch().is_loading(&key), "{mid}");
    }
    let mut msgs = Vec::new();
    for out in [first, second, again] {
        assert!(out.effects.is_empty());
        msgs.extend(crate::login_mock::run(out.task).await.unwrap());
    }
    // The author and the apps.
    assert_eq!(msgs.len(), 2);
    for m in msgs {
        assert!(controller::update(&mut fx.ctx(), m).effects.is_empty());
    }
    let mids: Vec<_> = sent().into_iter().map(|(_, i)| i["mid"].clone()).collect();
    assert_eq!(mids, ["m1", "m2"]);
    assert_eq!(fx.click(&go("m3", "app1", "x")), None);
    assert_eq!(sent().len(), 1);
    let mut paths = seen.lock().unwrap().clone();
    paths.sort();
    assert_eq!(
        paths,
        ["/api/apps/installed", "/api/v1/users.info?userId=one"]
    );
}

/// The next message of a task's stream.
async fn next<S>(stream: &mut S) -> Option<Msg>
where
    S: iced::futures::Stream<Item = iced_runtime::Action<Msg>> + Unpin,
{
    use iced::futures::StreamExt;
    loop {
        if let iced_runtime::Action::Output(m) = stream.next().await? {
            return Some(m);
        }
    }
}

/// The first message of `task`.
async fn first(task: iced::Task<Msg>) -> Msg {
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    next(&mut stream).await.unwrap()
}

/// A click that waits for the list of apps waits no longer than one that
/// waits for its author.
#[tokio::test(start_paused = true)]
async fn a_wait_for_the_list_ends_in_the_question() {
    let (rest, _seen) = lookups(Some("")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    fx.ws
        .uikit_mut()
        .consent_mut()
        .set_author("one", author(true, "one.bot"));
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let out = fx.press(&go("m1", "app1", "x"));
    assert!(out.effects.is_empty());
    let start = tokio::time::Instant::now();
    let m = first(out.task).await;
    assert!(matches!(m, Msg::Ask(ask::Msg::Late { .. })));
    assert!(start.elapsed() <= ask::LOOK_TIMEOUT * 2);
    assert!(asked(controller::update(&mut fx.ctx(), m)).is_some());
    assert!(sent().is_empty());
}

/// The list of apps may come before the author's record: the click then
/// waits on for the record.
#[tokio::test]
async fn the_list_may_come_before_the_author() {
    let (rest, _seen) = lookups(None).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let r = go("m1", "app1", "x");
    assert!(fx.press(&r).effects.is_empty());
    let m = Msg::Ask(ask::Msg::Apps(Some(apps())));
    assert!(controller::update(&mut fx.ctx(), m).effects.is_empty());
    assert!(fx.ws.uikit().scratch().is_loading(&r.key()));
    assert!(sent().is_empty());
    let m = Msg::Ask(ask::Msg::Found(Box::new(ask::Found {
        uid: "one".into(),
        author: Some(author(true, "one.bot")),
    })));
    assert!(controller::update(&mut fx.ctx(), m).effects.is_empty());
    assert_eq!(sent().len(), 1);
}

/// An element whose lookup lost its answer is free at the next event.
#[test]
fn a_lost_lookup_frees_its_element() {
    let mut fx = Fx::new();
    let r = go("m1", "app1", "x");
    let old = Instant::now().checked_sub(std::time::Duration::from_secs(7));
    let store = fx.ws.uikit_mut();
    let held = rustket_core::uikit::Held::new(r.clone(), None, false);
    store.consent_mut().wait("bob", held, old.unwrap());
    let mark = rustket_core::uikit::author_mark("bob");
    store.scratch_mut().loading.insert(r.key(), mark);
    let _ = controller::update(&mut fx.ctx(), Msg::Banners(Ok(Vec::new())));
    assert!(!fx.ws.uikit().scratch().is_loading(&r.key()));
    assert_eq!(fx.ws.uikit().consent().looking_since("bob"), None);
}

/// Only so many clicks wait at one time; the person is told of one more.
#[tokio::test]
async fn a_click_too_many_says_so() {
    let (rest, _seen) = lookups(Some("")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    let mut told = Vec::new();
    for i in 0..9 {
        let mid = format!("m{i}");
        fx.ws.apply_message(message(&mid, "one", json!([])));
        let r = go(&mid, "app1", "x");
        let out = fx.press(&r);
        let waits = fx.ws.uikit().scratch().is_loading(&r.key());
        assert_eq!(waits, out.effects.is_empty(), "{i}");
        told.extend(out.effects);
    }
    let [Effect::Toast(_, title, _)] = &told[..] else {
        panic!("{} effects", told.len());
    };
    assert_eq!(*title, crate::i18n::t!("uikit.ask_not_shown"));
}

/// A list of apps that takes long holds the click no longer than an author
/// does, is asked for once, and counts when it comes.
#[tokio::test]
async fn a_slow_list_of_apps_asks_once() {
    let (rest, seen) = lookups(Some("installed")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let click = |fx: &mut Fx, value: &str| fx.press(&go("m1", "app1", value));
    let read = || {
        let paths = seen.lock().unwrap();
        paths.iter().filter(|p| p.contains("installed")).count()
    };
    let mut out = click(&mut fx, "1");
    // The author comes, the list does not: the click is still held.
    let mut tasks =
        iced_runtime::task::into_stream(std::mem::replace(&mut out.task, iced::Task::none()))
            .unwrap();
    let m = next(&mut tasks).await.unwrap();
    let limit = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while read() == 0 {
        assert!(tokio::time::Instant::now() < limit, "the list is not read");
        let turn = std::time::Duration::from_millis(5);
        let _ = tokio::time::timeout(turn, next(&mut tasks)).await;
    }
    assert!(matches!(&m, Msg::Ask(ask::Msg::Found(f)) if f.author.is_some()));
    let out = controller::update(&mut fx.ctx(), m);
    assert!(out.effects.is_empty());
    assert!(
        fx.ws
            .uikit()
            .scratch()
            .is_loading(&go("m1", "app1", "1").key())
    );
    let late = |fx: &Fx| {
        let since = fx.ws.uikit().consent().looking_since("one").unwrap();
        let uid = String::from("one");
        Msg::Ask(ask::Msg::Late { uid, since })
    };
    // A timer of an earlier wait ends nothing.
    let old = Instant::now().checked_sub(std::time::Duration::from_millis(1));
    if let Some(since) = old.filter(|t| fx.ws.uikit().consent().looking_since("one") != Some(*t)) {
        let uid = String::from("one");
        let m = Msg::Ask(ask::Msg::Late { uid, since });
        assert!(controller::update(&mut fx.ctx(), m).effects.is_empty());
    }
    let m = late(&fx);
    let q = asked(controller::update(&mut fx.ctx(), m)).unwrap();
    assert_eq!(q.why, crate::i18n::t!("uikit.ask_author_unknown"));
    assert_eq!(q.app, "an app not known here: “app1”");
    fx.reply(q, false);
    // Another click while the list is still being read waits for it and does
    // not read it again: only its own time runs out.
    let out = click(&mut fx, "2");
    assert!(out.effects.is_empty());
    let m = first(out.task).await;
    assert!(matches!(m, Msg::Ask(ask::Msg::Late { .. })));
    assert!(sent().is_empty());
    let m = Msg::Ask(ask::Msg::Apps(Some(apps())));
    assert!(controller::update(&mut fx.ctx(), m).effects.is_empty());
    assert_eq!(sent().len(), 1);
    for v in ["3", "4"] {
        assert!(click(&mut fx, v).effects.is_empty());
    }
    assert_eq!(sent().len(), 2);
    let paths = seen.lock().unwrap().clone();
    let of = |s: &str| paths.iter().filter(|p| p.contains(s)).count();
    assert!(of("installed") == 1 && of("users.info") == 1, "{paths:?}");
}

/// The list is read at sign-in without the limit a click has.
#[tokio::test(start_paused = true)]
async fn the_list_of_apps_is_waited_for() {
    let (rest, _seen) = lookups(Some("")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    let out = controller::update(
        &mut fx.ctx(),
        Msg::Languages(Ok(vec![rocketchat::models::AppLanguages::default()])),
    );
    let start = tokio::time::Instant::now();
    let m = first(out.task).await;
    assert!(matches!(m, Msg::Ask(ask::Msg::Apps(None))));
    assert!(start.elapsed() > ask::LOOK_TIMEOUT * 3);
}

/// The user of an app under an older name: one yes counts for the user and
/// the app, until the name is a listed app's.
#[test]
fn an_app_user_with_an_old_name_asks_once() {
    let mut fx = Fx::new();
    let store = fx.ws.uikit_mut();
    store
        .consent_mut()
        .set_author("old", author(true, "older.bot"));
    sent();
    for i in 0..40 {
        fx.ws
            .apply_message(message(&format!("m{i}"), "old", json!([])));
    }
    let q = fx.click(&go("m0", "app1", "x")).unwrap();
    assert_eq!(q.why, crate::i18n::t!("uikit.ask_author_unknown"));
    assert_eq!(q.covers.as_deref(), Some("“@older.bot”"));
    fx.reply(q, false);
    let q = fx.click(&go("m0", "app1", "x")).unwrap();
    fx.reply(q, true);
    for i in 1..40 {
        assert_eq!(fx.click(&go(&format!("m{i}"), "app1", "y")), None);
    }
    assert_eq!(sent().len(), 40);
    // An edit does not end it: the question said how far the yes goes.
    fx.ws
        .apply_message(edited(message("m1", "old", json!([])), 1));
    assert_eq!(fx.click(&go("m1", "app1", "y")), None);
    assert_eq!(sent().len(), 1);
    // Not for another app, nor for another user.
    assert!(fx.click(&go("m1", "fake-app-id", "x")).is_some());
    fx.ws.apply_message(message("a", "alice", json!([])));
    let q = fx.click(&go("a", "app1", "x")).unwrap();
    assert_eq!(q.covers, None);
    // Not while the list is old.
    let ev = rocketchat::models::AppsStreamEvent::Updated("app1".into());
    fx.ws.uikit_mut().apply_apps_event(&ev);
    assert!(fx.click(&go("m2", "app1", "z")).is_some());
    fx.ws.uikit_mut().set_apps(apps());
    assert_eq!(fx.click(&go("m2", "app1", "z")), None);
    // An app that takes the name ends it.
    let mut list = apps();
    list.push(AppRef {
        id: "new".into(),
        name: "New".into(),
        slug: "older".into(),
    });
    fx.ws.uikit_mut().set_apps(list);
    let q = fx.click(&go("m3", "app1", "z")).unwrap();
    assert!(q.why.contains("“@older.bot”"), "{}", q.why);
}

/// The question shows all that a block sends, each thing by its name, on one
/// line, and says how much it leaves out.
#[test]
fn the_question_shows_what_is_sent() {
    let mut fx = Fx::new();
    fx.ws.apply_message(message("m1", "alice", json!([])));
    let mut ask = |block: &str, value: Value| {
        let r = req(msg_surface("m1"), Some("app1"), block, "go", Some(value));
        let q = fx.click(&r).unwrap();
        assert_eq!(q.sent[0], ("actionId", "go".to_owned()));
        q.sent[1..].to_vec()
    };
    let s = |k: &'static str, v: &str| (k, v.to_owned());
    assert_eq!(ask("invoice-1", json!("")), [s("blockId", "invoice-1")]);
    assert_eq!(ask("invoice-2", json!("")), [s("blockId", "invoice-2")]);
    assert_eq!(ask("", json!(["a", "b"])), [s("value", r#"["a","b"]"#)]);
    let gap = format!("one{}\n\u{2028}two", " ".repeat(5000));
    assert_eq!(ask("", json!(gap)), [s("value", "one two")]);
    let v = "я".repeat(1000);
    assert_eq!(ask("", json!(v)), [s("value", &v)]);
    let long = format!("{v}{}", "b".repeat(234));
    assert_eq!(ask("", json!(long)), [s("value", &format!("{v}\n+234"))]);
}

/// A server that does not answer holds the click for a while, then it asks.
#[tokio::test(start_paused = true)]
async fn a_slow_lookup_ends_in_the_question() {
    let (rest, _seen) = lookups(Some("")).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let r = go("m1", "app1", "x");
    let out = fx.ui(UiKitMsg::Change {
        req: r.clone(),
        emit: true,
        confirm: None,
    });
    let start = tokio::time::Instant::now();
    let m = first(out.task).await;
    assert!(
        start.elapsed() <= ask::LOOK_TIMEOUT * 2,
        "{:?}",
        start.elapsed()
    );
    let q = asked(controller::update(&mut fx.ctx(), m)).unwrap();
    assert!(!fx.ws.uikit().scratch().is_loading(&r.key()));
    assert!(sent().is_empty());
    fx.reply(q, true);
    assert_eq!(sent().len(), 1);
}

/// An app that came after the list was read is found by a new look.
#[tokio::test]
async fn a_new_app_is_looked_up() {
    let (rest, _) = lookups(None).await;
    let mut fx = Fx::strange();
    fx.rest = Some(rest);
    let store = fx.ws.uikit_mut();
    store.set_apps(Vec::new());
    store
        .consent_mut()
        .set_author("one", author(true, "one.bot"));
    sent();
    fx.ws.apply_message(message("m1", "one", json!([])));
    let out = fx.press(&go("m1", "app1", "x"));
    assert!(out.effects.is_empty() && sent().is_empty(), "held");
    let mut tasks = iced_runtime::task::into_stream(out.task).unwrap();
    let list = loop {
        match next(&mut tasks).await.expect("the list is read") {
            Msg::Ask(ask::Msg::Late { .. }) => {}
            m => break m,
        }
    };
    let out = controller::update(&mut fx.ctx(), list);
    assert_eq!(asked(out), None);
    assert_eq!(sent().len(), 1);
}

/// Text typed into a field of a person's message: one answer for the field.
#[test]
fn a_typed_field_asks_once() {
    for yes in [true, false] {
        let mut fx = Fx::new();
        sent();
        fx.ws.apply_message(message("m1", "alice", json!([])));
        let typed = |fx: &mut Fx, text: &str| {
            asked(fx.ui(UiKitMsg::Text {
                req: go("m1", "app1", text),
                dispatch: true,
            }))
        };
        let q = typed(&mut fx, "s").unwrap();
        assert!(q.held.typed);
        assert!(sent().is_empty());
        fx.reply(q, yes);
        assert_eq!(sent().len(), usize::from(yes));
        assert_eq!(typed(&mut fx, "se"), None);
        assert_eq!(sent().len(), usize::from(yes));
        // Emptied, the field forgets a no, and asks at the next text.
        assert_eq!(typed(&mut fx, ""), None);
        assert_eq!(typed(&mut fx, "n").is_some(), !yes);
    }
}

/// A button's tooltip names the app that gets the click, by the name of its
/// user too, which no other app has.
#[test]
fn a_button_names_its_app() {
    rust_i18n::set_locale("en");
    let mut fx = Fx::new();
    fx.ws.apply_message(message("m1", "alice", json!([])));
    let label = |id: &str| ask::app_label(&fx.ws, id);
    assert_eq!(label("app1"), "“One” @one.bot");
    assert_eq!(label("mention-core"), "Rocket.Chat (“mention-core”)");
    assert_eq!(label("nobody"), "an app not known here: “nobody”");

    let s = Shown::new();
    let rc = RenderCtx {
        server_id: &s.server_id,
        server: &s.server,
        workspace: &fx.ws,
        images: &s.images,
        state: &s.state,
        clock_24h: true,
        use_real_names: false,
        interactive: true,
    };
    let tip = |app: Option<&str>, host: &str| {
        let blocks = json!([{"type": "actions", "blockId": "blk", "elements": [
            {"type": "button", "actionId": "go", "text": "Go", "appId": app}]}]);
        let m = message("m1", "alice", blocks.clone());
        let env = super::render::Env::message(&m, msg_surface("m1"), &rc, usize::MAX);
        let el = decode_blocks(&blocks)[0].inherited_elements().remove(0);
        let a = el.actionable().unwrap();
        super::elements::with_app(&env, a, super::render::Ctx::Action, host.into())
    };
    assert_eq!(tip(Some("app1"), ""), "Goes to “One” @one.bot");
    assert_eq!(
        tip(Some("app1"), "example.com"),
        "example.com\nGoes to “One” @one.bot"
    );
    // A button that sends nothing goes nowhere.
    for app in [None, Some("mention-core")] {
        assert_eq!(tip(app, ""), "");
    }
}

/// Only a view that answers the person takes the focus, and only while
/// nothing was typed since the click; it is shown all the same.
#[test]
fn an_announcement_takes_no_focus() {
    let open = |typed: Option<Instant>| {
        let mut fx = Fx::new();
        fx.typed = typed;
        let origin = Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction));
        let out = fx.answer(origin, serde_json::from_str(MODAL).unwrap());
        assert!(fx.ws.uikit().modal().is_some());
        (fx, out.effects)
    };
    let before = Instant::now();
    let focus = Effect::Focus(SurfaceKey::Modal("view-1".into()).element("question"));
    assert_eq!(open(Some(before)).1, std::slice::from_ref(&focus));
    let later = Instant::now() + std::time::Duration::from_secs(3600);
    let (mut fx, effects) = open(Some(later));
    assert!(effects.is_empty());
    // The key that pressed the button is told about the same time.
    let ms = |n| before + std::time::Duration::from_millis(n);
    assert!(controller::may_focus(Some(before), Some(ms(100))));
    assert!(!controller::may_focus(Some(before), Some(ms(101))));
    // The errors of a submit follow the same rule.
    for (typed, wanted) in [(later, vec![]), (before, vec![focus])] {
        fx.typed = Some(typed);
        let (_, i) = fx
            .ws
            .uikit_mut()
            .view_submit(
                rustket_core::uikit::ViewTarget::Modal,
                "view-1",
                Instant::now(),
            )
            .unwrap();
        let trigger = i.trigger_id().to_owned();
        let mut si: Value = serde_json::from_str(ERRORS).unwrap();
        si["triggerId"] = json!(trigger);
        let result = InteractionResult::Response(InteractionResponse::Interaction(
            ServerInteraction::from_value(si),
        ));
        let out = controller::update(&mut fx.ctx(), Msg::Finished { trigger, result });
        assert_eq!(out.effects, wanted);
    }

    // The same view as an announcement, with nothing typed at all.
    let mut fx = Fx::new();
    let view = serde_json::from_str::<Value>(MODAL).unwrap()["view"].clone();
    let banner: rocketchat::models::Banner = serde_json::from_value(json!({
        "_id": "a1", "platform": ["web"], "surface": "modal", "active": true, "view": view
    }))
    .unwrap();
    let out = controller::update(&mut fx.ctx(), Msg::Banners(Ok(vec![banner])));
    assert_eq!(fx.ws.uikit().modal().unwrap().id(), "view-1");
    assert!(out.effects.is_empty(), "{:?}", out.effects);
}
