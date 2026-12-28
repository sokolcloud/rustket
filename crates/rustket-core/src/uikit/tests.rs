#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use rocketchat::models::{
    ActionButton, AppStatus, AppsStreamEvent, Banner, ButtonContext, Message,
};
use rocketchat::uikit::{InteractionResponse, ServerInteraction, UserInteraction};
use serde_json::{Value, json};

use super::*;
use crate::test_util::{fixture, msg};

fn si(name: &str, trigger: &str) -> ServerInteraction {
    let mut v = fixture(&format!("uikit/{name}.json"));
    v["triggerId"] = json!(trigger);
    ServerInteraction::from_value(v)
}

fn resp(name: &str, trigger: &str) -> InteractionResult {
    InteractionResult::Response(InteractionResponse::Interaction(si(name, trigger)))
}

fn cat_message() -> Message {
    let mut m = msg("1794088390781", "r1", 1000, "rocket.cat");
    m.blocks = Some(json!([]));
    m
}

/// A store with the modal `view-1` of `app1` open (opened by a slash command).
fn with_modal(now: Instant) -> UiKitStore {
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    let ch = s.apply(si("synthetic_modal_open", &t), now);
    s.finish_command(&t, now);
    assert_eq!(ch, vec![UiKitChange::ModalOpened("view-1".into())]);
    s
}

fn submit(s: &mut UiKitStore, now: Instant) -> String {
    let (app, i) = s.view_submit(ViewTarget::Modal, "view-1", now).unwrap();
    assert_eq!(app, "app1");
    i.trigger_id().to_owned()
}

#[test]
fn close_decision_table() {
    use HttpOutcome::*;
    let k = OriginKind::ViewSubmit;
    for keep in [
        "errors",
        "modal.update",
        "contextual_bar.update",
        "modal.open",
    ] {
        for o in [Timeout, Failed, Empty, Body] {
            assert!(!close_decision(k, Some(keep), o), "{keep} {o:?}");
        }
    }
    assert!(close_decision(k, Some("modal.close"), Empty));
    assert!(close_decision(k, Some("contextual_bar.open"), Failed));
    assert!(close_decision(k, None, Body));
    assert!(close_decision(k, None, Timeout));
    assert!(!close_decision(k, None, Empty));
    assert!(!close_decision(k, None, Failed));
    assert!(!close_decision(OriginKind::ViewClosed, None, Body));
    assert!(!close_decision(OriginKind::ViewBlock, None, Body));
}

#[test]
fn modal_open_initial_state_and_submit_payload() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let m = s.modal().unwrap();
    assert_eq!(m.app_id, "app1");
    assert_eq!(
        m.state.to_state_json(),
        json!({"b_q": {"question": "Lunch?"}})
    );
    s.view_state_mut(ViewTarget::Modal, "view-1")
        .unwrap()
        .toggle("opts", Some("b_opts"), "anon");
    let (_, i) = s.view_submit(ViewTarget::Modal, "view-1", now).unwrap();
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(
        v["payload"]["view"]["state"],
        json!({"b_q": {"question": "Lunch?"}, "b_opts": {"opts": ["anon"]}})
    );
    assert_eq!(v["payload"]["view"]["customField"]["kept"], true);
    // Double submit is blocked while the first is in flight.
    assert!(s.view_submit(ViewTarget::Modal, "view-1", now).is_none());
    assert_eq!(s.busy(), 1);
}

#[test]
fn submit_answered_with_errors_keeps_the_modal() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = submit(&mut s, now);
    let ch = s.finish(&t, resp("synthetic_errors_object", &t), now);
    assert_eq!(
        ch,
        vec![UiKitChange::ErrorsSet(ViewTarget::Modal, "view-1".into())]
    );
    let m = s.modal().unwrap();
    assert_eq!(m.errors["question"], "Question is required");
    assert!(!m.submitting);
    assert_eq!(s.busy(), 0);
    // A second submit is possible again; an update clears the errors and
    // keeps the values, adding the initial values of new fields.
    s.view_state_mut(ViewTarget::Modal, "view-1").unwrap().set(
        "question",
        Some("b_q"),
        json!("Dinner?"),
    );
    let t2 = submit(&mut s, now);
    let ch = s.finish(&t2, resp("synthetic_modal_update", &t2), now);
    assert_eq!(ch, vec![UiKitChange::ModalUpdated("view-1".into())]);
    let m = s.modal().unwrap();
    assert!(m.errors.is_empty());
    assert_eq!(m.view.view.title.text, "Create poll (2)");
    assert_eq!(m.state.get("question"), Some(&json!("Dinner?")));
    assert_eq!(m.state.get("choice3"), Some(&json!("Pizza")));
}

#[test]
fn submit_closes_on_ack_but_not_on_empty_or_error() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = submit(&mut s, now);
    let ch = s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Empty),
        now,
    );
    assert!(ch.is_empty());
    assert!(s.modal().is_some_and(|m| !m.submitting));

    let t = submit(&mut s, now);
    let ch = s.finish(&t, InteractionResult::Failed("500".into()), now);
    assert_eq!(
        ch,
        vec![UiKitChange::Toast(UiKitToast::AppError("500".into()))]
    );
    assert!(s.modal().is_some());

    let t = submit(&mut s, now);
    let ch = s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Ack),
        now,
    );
    assert_eq!(ch, vec![UiKitChange::ModalClosed("view-1".into())]);
    assert!(s.modal().is_none());
}

#[test]
fn submit_timeout_closes_and_toasts() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = submit(&mut s, now);
    let ch = s.finish(&t, InteractionResult::Timeout, now + Duration::from_secs(5));
    assert_eq!(
        ch,
        vec![
            UiKitChange::Toast(UiKitToast::Timeout),
            UiKitChange::ModalClosed("view-1".into())
        ]
    );
}

#[test]
fn pushed_update_decides_before_the_http_answer() {
    // RN rule: a submit handled by pushing modal.update and answering
    // {success:true} keeps the updated modal open.
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = submit(&mut s, now);
    let ch = s.apply(si("synthetic_modal_update", &t), now);
    assert_eq!(ch, vec![UiKitChange::ModalUpdated("view-1".into())]);
    let ch = s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Ack),
        now,
    );
    assert!(ch.is_empty());
    assert!(s.modal().is_some());
    // A pushed modal.close (or anything else) closes it even on an empty body.
    let t = submit(&mut s, now);
    let mut close = fixture("uikit/synthetic_modal_close_viewid.json");
    close["triggerId"] = json!(t);
    close["viewId"] = json!("view-1");
    close["appId"] = json!("app1");
    let ch = s.apply(ServerInteraction::from_value(close), now);
    assert_eq!(ch, vec![UiKitChange::ModalClosed("view-1".into())]);
    let ch = s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Empty),
        now,
    );
    assert!(ch.is_empty());
}

#[test]
fn modal_open_answer_reusing_the_submitted_id_is_not_closed() {
    let now = Instant::now();
    let mut s = with_modal(now);
    s.view_state_mut(ViewTarget::Modal, "view-1").unwrap().set(
        "question",
        Some("b_q"),
        json!("changed"),
    );
    let t = submit(&mut s, now);
    let ch = s.finish(&t, resp("synthetic_modal_open", &t), now);
    assert_eq!(ch, vec![UiKitChange::ModalOpened("view-1".into())]);
    let m = s.modal().unwrap();
    // A fresh modal with fresh state.
    assert_eq!(m.state.get("question"), Some(&json!("Lunch?")));
    assert!(!m.submitting);
}

#[test]
fn triggers_gate_server_interactions() {
    let now = Instant::now();
    let mut s = with_modal(now);
    // Unknown trigger (e.g. a push meant for another device): ignored.
    assert!(
        s.apply(si("synthetic_errors_object", "someone-else"), now)
            .is_empty()
    );
    assert!(s.modal().unwrap().errors.is_empty());
    // Two interactions for one trigger: only the first applies.
    let t = submit(&mut s, now);
    assert_eq!(s.apply(si("synthetic_errors_object", &t), now).len(), 1);
    assert!(s.apply(si("synthetic_errors_array", &t), now).is_empty());
    assert_eq!(s.modal().unwrap().errors.len(), 1);
    // Expired trigger: 5 s after the HTTP call settled.
    let (_, i) = s
        .view_block_action(
            ViewTarget::Modal,
            "view-1",
            None,
            "b_act",
            "add",
            Some(json!("add")),
            now,
        )
        .unwrap();
    let t = i.trigger_id().to_owned();
    s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Ack),
        now,
    );
    assert!(
        s.apply(
            si("synthetic_modal_update", &t),
            now + Duration::from_secs(6)
        )
        .is_empty()
    );
    // Built-in slash command triggers never accept pushes.
    let b = s.slash_command_trigger(None, "r1", None, now);
    assert!(s.apply(si("synthetic_modal_open", &b), now).is_empty());
}

#[test]
fn updates_and_errors_for_views_that_are_not_open_are_ignored() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    assert!(s.apply(si("synthetic_modal_update", &t), now).is_empty());
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    assert!(s.apply(si("synthetic_errors_object", &t), now).is_empty());
    assert!(s.modal().is_none());
}

#[test]
fn view_block_actions_and_close() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let (app, i) = s
        .view_block_action(
            ViewTarget::Modal,
            "view-1",
            None,
            "b_act",
            "add",
            Some(json!("add")),
            now,
        )
        .unwrap();
    assert_eq!(app, "app1");
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(v["container"], json!({"type": "view", "id": "view-1"}));
    assert!(v.get("rid").is_none());
    assert!(
        s.view_block_action(ViewTarget::Modal, "nope", None, "b", "a", None, now)
            .is_none()
    );

    let (app, i, ch) = s
        .view_closed(ViewTarget::Modal, "view-1", true, now)
        .unwrap();
    assert_eq!(app, "app1");
    assert_eq!(ch, UiKitChange::ModalClosed("view-1".into()));
    assert!(s.modal().is_none());
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(v["payload"]["isCleared"], true);
    assert_eq!(v["payload"]["view"]["state"]["b_q"]["question"], "Lunch?");
}

#[test]
fn modal_open_replaces_and_modal_close_matches() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = s.slash_command_trigger(Some("videoconf-core"), "r1", None, now);
    let ch = s.apply(si("synthetic_videoconf_info", &t), now);
    assert_eq!(ch, vec![UiKitChange::ModalOpened("callid123-info".into())]);
    assert_eq!(s.modal().unwrap().app_id, "videoconf-core");
    // modal.close with another view id: nothing.
    let t = s.slash_command_trigger(Some("videoconf-core"), "r1", None, now);
    assert!(
        s.apply(si("synthetic_modal_close_viewid", &t), now)
            .is_empty()
    );
    // modal.close without a view id closes the app's own modal.
    let t = s.slash_command_trigger(Some("videoconf-core"), "r1", None, now);
    let close = ServerInteraction::from_value(
        json!({"type": "modal.close", "triggerId": t, "appId": "videoconf-core"}),
    );
    assert_eq!(
        s.apply(close, now),
        vec![UiKitChange::ModalClosed("callid123-info".into())]
    );
}

#[test]
fn contextual_bars_open_in_the_origin_room() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let button = ActionButton {
        app_id: "app1".into(),
        action_id: "room-polls".into(),
        context: ButtonContext::RoomAction,
        label_i18n: "room_polls".into(),
        ..Default::default()
    };
    let (_, i) = s.action_button(&button, Some("r1"), Some("t1"), Some("m1"), None, now);
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(
        v,
        json!({"type": "actionButton", "actionId": "room-polls", "rid": "r1",
               "payload": {"context": "roomAction"}, "triggerId": i.trigger_id()})
    );
    let t = i.trigger_id().to_owned();
    let ch = s.finish(&t, resp("synthetic_contextual_bar_open", &t), now);
    assert_eq!(
        ch,
        vec![UiKitChange::BarOpened {
            rid: Some("r1".into()),
            view_id: "bar-1".into()
        }]
    );
    assert_eq!(s.bar_for_room("r1").unwrap().id(), "bar-1");
    // Bar interactions carry the room.
    let (_, i) = s
        .view_block_action(ViewTarget::Bar, "bar-1", None, "tabs", "t1", None, now)
        .unwrap();
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(v["rid"], "r1");
    let t = i.trigger_id().to_owned();
    let ch = s.apply(si("synthetic_contextual_bar_close", &t), now);
    assert_eq!(
        ch,
        vec![UiKitChange::BarClosed {
            rid: Some("r1".into()),
            view_id: "bar-1".into()
        }]
    );
    // User-menu buttons have no room: the bar opens without one.
    let menu = ActionButton {
        context: ButtonContext::UserDropdownAction,
        ..button
    };
    let (_, i) = s.action_button(&menu, Some("r1"), None, None, None, now);
    assert!(serde_json::to_value(&i).unwrap().get("rid").is_none());
    let t = i.trigger_id().to_owned();
    s.apply(si("synthetic_contextual_bar_open", &t), now);
    assert_eq!(s.bar("bar-1").unwrap().rid, None);
    // Its interactions carry no room until the UI places it.
    let (_, i) = s
        .view_block_action(ViewTarget::Bar, "bar-1", None, "tabs", "t1", None, now)
        .unwrap();
    assert!(serde_json::to_value(&i).unwrap().get("rid").is_none());
    assert_eq!(
        s.place_bar("bar-1", "r2"),
        vec![UiKitChange::BarOpened {
            rid: Some("r2".into()),
            view_id: "bar-1".into()
        }]
    );
    assert!(s.place_bar("bar-1", "r3").is_empty());
    let (_, i) = s.view_submit(ViewTarget::Bar, "bar-1", now).unwrap();
    assert_eq!(serde_json::to_value(&i).unwrap()["rid"], "r2");
}

#[test]
fn closing_a_room_drops_only_its_bars() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let open = |s: &mut UiKitStore, rid: Option<&str>, id: &str| {
        let origin = Origin::new(OriginKind::ViewBlock).rid(rid);
        let t = s.begin(Some("app1"), origin, now);
        let mut v = fixture("uikit/synthetic_contextual_bar_open.json");
        v["triggerId"] = json!(t);
        v["view"]["id"] = json!(id);
        s.apply(ServerInteraction::from_value(v), now);
    };
    open(&mut s, Some("r1"), "bar-r1");
    open(&mut s, Some("r2"), "bar-r2");
    open(&mut s, None, "bar-free");
    assert_eq!(s.bars().len(), 3);
    assert_eq!(
        s.close_room_bars("r1"),
        vec![UiKitChange::BarClosed {
            rid: Some("r1".into()),
            view_id: "bar-r1".into()
        }]
    );
    assert!(s.bar_for_room("r1").is_none());
    assert!(s.bar("bar-r2").is_some());
    assert!(s.bar("bar-free").is_some());
    // A second unplaced bar replaces the first instead of piling up.
    open(&mut s, None, "bar-free2");
    assert!(s.bar("bar-free").is_none());
    assert_eq!(s.bars().len(), 2);
}

#[test]
fn bar_moving_rooms_closes_it_in_the_old_room() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    for rid in ["r1", "r2"] {
        let t = s.begin(
            Some("app1"),
            Origin::new(OriginKind::ViewBlock).rid(Some(rid)),
            now,
        );
        let ch = s.apply(si("synthetic_contextual_bar_open", &t), now);
        if rid == "r2" {
            assert_eq!(
                ch,
                vec![
                    UiKitChange::BarClosed {
                        rid: Some("r1".into()),
                        view_id: "bar-1".into()
                    },
                    UiKitChange::BarOpened {
                        rid: Some("r2".into()),
                        view_id: "bar-1".into()
                    },
                ]
            );
        }
    }
    assert!(s.bar_for_room("r1").is_none());
    // Reopening in the same room is an in-place replacement.
    let t = s.begin(
        Some("app1"),
        Origin::new(OriginKind::ViewBlock).rid(Some("r2")),
        now,
    );
    assert_eq!(
        s.apply(si("synthetic_contextual_bar_open", &t), now),
        vec![UiKitChange::BarOpened {
            rid: Some("r2".into()),
            view_id: "bar-1".into()
        }]
    );
}

#[test]
fn stale_submit_answer_keeps_a_newer_modal_with_the_same_id() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let old = submit(&mut s, now);
    // Another trigger reopens `view-1` while the submit is in flight.
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    s.apply(si("synthetic_modal_open", &t), now);
    s.finish_command(&t, now);
    s.view_state_mut(ViewTarget::Modal, "view-1").unwrap().set(
        "question",
        Some("b_q"),
        json!("typing"),
    );
    let ch = s.finish(
        &old,
        InteractionResult::Response(InteractionResponse::Ack),
        now,
    );
    assert!(ch.is_empty(), "{ch:?}");
    let m = s.modal().unwrap();
    assert_eq!(m.state.get("question"), Some(&json!("typing")));
    assert!(!m.submitting);
}

#[test]
fn builtin_commands_do_not_count_as_busy() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(None, "r1", None, now);
    assert_eq!(s.busy(), 0);
    s.finish_command(&t, now);
    let app = s.slash_command_trigger(Some("app1"), "r1", None, now);
    let builtin = s.slash_command_trigger(None, "r1", None, now);
    assert_eq!(s.busy(), 1);
    s.finish_command(&builtin, now);
    assert_eq!(s.busy(), 1);
    s.finish_command(&app, now);
    s.finish_command(&app, now);
    assert_eq!(s.busy(), 0);
}

#[test]
fn lost_requests_stop_counting_as_busy() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    s.slash_command_trigger(Some("app1"), "r1", None, now);
    s.prune(now + Duration::from_secs(1));
    assert_eq!(s.busy(), 1);
    // Never finished (its result was dropped): gone once the trigger expires.
    s.prune(now + trigger::TRIGGER_TTL + trigger::REQUEST_TIMEOUT + Duration::from_secs(1));
    assert_eq!(s.busy(), 0);
}

#[test]
fn button_and_translation_changes_bump_the_revision() {
    let mut s = UiKitStore::new();
    let r0 = s.revision();
    s.set_buttons(Vec::new());
    let r1 = s.revision();
    assert_ne!(r0, r1);
    s.translations_mut();
    assert_ne!(s.revision(), r1);
    let r2 = s.revision();
    s.apply_apps_event(&AppsStreamEvent::Removed("app1".into()));
    assert_ne!(s.revision(), r2);
    let r3 = s.revision();
    s.scratch_mut().open = Some("x".into());
    assert_eq!(s.revision(), r3);
}

#[test]
fn views_without_app_ids_fall_back_to_the_trigger_app() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let strip = |name: &str, t: &str| {
        let mut v = fixture(&format!("uikit/{name}.json"));
        v["triggerId"] = json!(t);
        v.as_object_mut().unwrap().remove("appId");
        v["view"].as_object_mut().unwrap().remove("appId");
        ServerInteraction::from_value(v)
    };
    let t = s.slash_command_trigger(Some("poll-app"), "r1", None, now);
    s.apply(strip("synthetic_modal_open", &t), now);
    assert_eq!(s.modal().unwrap().app_id, "poll-app");
    let (app, _) = s.view_submit(ViewTarget::Modal, "view-1", now).unwrap();
    assert_eq!(app, "poll-app");
    // No app anywhere (a built-in command never accepts pushes; a bare
    // registry trigger with an empty id stands in for that): not opened.
    let mut s = UiKitStore::new();
    let t = s.begin(
        Some(""),
        Origin::new(OriginKind::ViewBlock).rid(Some("r1")),
        now,
    );
    assert!(
        s.apply(strip("synthetic_contextual_bar_open", &t), now)
            .is_empty()
    );
    assert!(s.bars().is_empty());
}

#[test]
fn rate_limits_and_expired_sessions_are_not_app_errors() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = submit(&mut s, now);
    let r: InteractionResult = Err(rocketchat::Error::RateLimited {
        retry_after: Some(Duration::from_secs(7)),
        message: None,
    })
    .into();
    assert_eq!(
        s.finish(&t, r, now),
        vec![UiKitChange::Toast(UiKitToast::RateLimited(Some(
            Duration::from_secs(7)
        )))]
    );
    assert!(s.modal().is_some());
    let t = submit(&mut s, now);
    let r: InteractionResult = Err(rocketchat::Error::from_response(
        401,
        None,
        br#"{"status":"error","message":"You must be logged in to do this."}"#,
    ))
    .into();
    assert_eq!(s.finish(&t, r, now), vec![UiKitChange::Unauthorized]);
    assert!(s.modal().is_some());
    // A gateway's page ends no sign-in, and nothing of it is shown.
    let t = submit(&mut s, now);
    let r: InteractionResult = Err(rocketchat::Error::from_response(
        401,
        None,
        b"<html>sign in</html>",
    ))
    .into();
    let changes = s.finish(&t, r, now);
    let [UiKitChange::Toast(UiKitToast::AppError(said))] = changes.as_slice() else {
        panic!("{changes:?}");
    };
    assert!(said.contains("401") && !said.contains("html"), "{said}");
    assert!(s.modal().is_some());
}

#[test]
fn view_lists_are_not_capped_like_messages() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    let options: Vec<Value> = (0..600)
        .map(|i| json!({"text": {"type": "plain_text", "text": format!("o{i}")}, "value": format!("v{i}")}))
        .collect();
    let mut blocks: Vec<Value> = (0..60)
        .map(
            |i| json!({"type": "section", "text": {"type": "plain_text", "text": format!("s{i}")}}),
        )
        .collect();
    blocks.push(json!({"type": "input", "blockId": "tz", "label": {"type": "plain_text", "text": "TZ"},
        "element": {"type": "static_select", "actionId": "tz", "options": options, "initialValue": "v550"}}));
    let v = json!({"type": "modal.open", "triggerId": t, "appId": "app1",
        "view": {"appId": "app1", "id": "big", "title": {"type": "plain_text", "text": "Big"}, "blocks": blocks}});
    s.apply(ServerInteraction::from_value(v), now);
    let m = s.modal().unwrap();
    assert_eq!(m.view.view.blocks.len(), 61);
    let Some(rocketchat::uikit::LayoutBlock::Input { element, .. }) = m.view.view.blocks.last()
    else {
        panic!()
    };
    let rocketchat::uikit::Element::StaticSelect { options, .. } = element.as_ref() else {
        panic!()
    };
    assert_eq!(options.len(), 600);
    assert_eq!(m.state.get("tz"), Some(&json!("v550")));
    assert_eq!(
        rocketchat::uikit::Surface::Modal
            .renderable(&m.view.view.blocks)
            .len(),
        61
    );
}

#[test]
fn composer_buttons_send_the_text() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let b = ActionButton {
        app_id: "app1".into(),
        action_id: "create-poll".into(),
        context: ButtonContext::MessageBoxAction,
        ..Default::default()
    };
    let (_, i) = s.action_button(&b, Some("r1"), Some("t1"), Some("m1"), None, now);
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(
        v["payload"],
        json!({"context": "messageBoxAction", "message": ""})
    );
    assert_eq!(v["tmid"], "t1");
    assert!(v.get("mid").is_none());
}

#[test]
fn message_block_actions_follow_the_trust_rule() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let m = cat_message();
    assert!(
        s.message_block_action(
            &m,
            false,
            false,
            Some("mention-core"),
            "b",
            "dismiss",
            None,
            now
        )
        .is_none()
    );
    let (app, i) = s
        .message_block_action(
            &m,
            true,
            false,
            Some("mention-core"),
            "b",
            "dismiss",
            Some(json!("[]")),
            now,
        )
        .unwrap();
    assert_eq!(app, "mention-core");
    let UserInteraction::BlockAction {
        mid,
        rid,
        container,
        ..
    } = &i
    else {
        panic!()
    };
    assert_eq!(mid.as_deref(), Some("1794088390781"));
    assert_eq!(rid.as_deref(), Some("r1"));
    assert_eq!(
        *container,
        rocketchat::uikit::Container::Message("1794088390781".into())
    );
    // No resolvable app id.
    assert!(
        s.message_block_action(&m, true, false, None, "b", "a", None, now)
            .is_none()
    );
    assert_eq!(s.busy(), 1);
    // A message action whose answer is a modal opens it.
    let t = i.trigger_id().to_owned();
    s.finish(&t, resp("synthetic_modal_open", &t), now);
    assert!(s.modal().is_some());
    assert_eq!(s.busy(), 0);
}

#[test]
fn unknown_interactions_toast() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    assert_eq!(
        s.apply(si("synthetic_unknown_interaction", &t), now),
        vec![UiKitChange::Toast(UiKitToast::Unsupported(
            "toast.show".into()
        ))]
    );
}

#[test]
fn banners_from_rest_and_interactions() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let banners: Vec<Banner> = rocketchat::models::lenient::vec_from_value(
        fixture("uikit/synthetic_banners.json")["banners"].clone(),
    );
    // The inactive one is skipped; the modal announcement opens as the modal.
    assert_eq!(
        s.set_banners(banners.clone()),
        vec![UiKitChange::ModalOpened("announcement-1".into())]
    );
    assert_eq!(s.banners().len(), 1);
    let b = s.current_banner().unwrap();
    assert_eq!(b.app_id, CLOUD_ANNOUNCEMENTS_APP);
    assert_eq!(b.view_id(), "ban1-view");
    let title = match b.view.view.title.as_ref().unwrap() {
        rocketchat::uikit::StrOrText::Text(t) => t.clone(),
        _ => panic!(),
    };
    assert_eq!(s.translations().text(&title, None, "en"), "Cloud news");
    let m = s.modal().unwrap();
    assert_eq!(
        (m.id(), m.app_id.as_str()),
        ("announcement-1", CLOUD_ANNOUNCEMENTS_APP)
    );
    assert!(
        s.view_state_mut(ViewTarget::Modal, "announcement-1")
            .is_some()
    );
    // A refetch while it is open (the server lists it until its dismiss
    // ran) neither duplicates it nor queues it again.
    assert!(s.set_banners(banners.clone()).is_empty());
    assert_eq!(s.banners().len(), 1);
    assert!(s.open_announcement_modal().is_none());
    let (app, i) = s
        .view_submit(ViewTarget::Modal, "announcement-1", now)
        .unwrap();
    assert_eq!(app, CLOUD_ANNOUNCEMENTS_APP);
    let t = i.trigger_id().to_owned();
    s.finish(
        &t,
        InteractionResult::Response(InteractionResponse::Ack),
        now,
    );
    assert!(s.modal().is_none());
    // Closed: it does not come back, not even after another refetch.
    assert!(s.open_announcement_modal().is_none());
    assert!(s.set_banners(banners.clone()).is_empty());
    assert!(s.modal().is_none());
    // Once the server stopped listing it, a new listing shows it again.
    let without: Vec<Banner> = banners
        .iter()
        .filter(|b| b.surface != rocketchat::models::BannerSurface::Modal)
        .cloned()
        .collect();
    s.set_banners(without);
    assert_eq!(
        s.set_banners(banners),
        vec![UiKitChange::ModalOpened("announcement-1".into())]
    );
    let (app, _, ch) = s
        .view_closed(ViewTarget::Modal, "announcement-1", true, now)
        .unwrap();
    assert_eq!(app, CLOUD_ANNOUNCEMENTS_APP);
    assert_eq!(ch, UiKitChange::ModalClosed("announcement-1".into()));

    // banner.open / banner.close interactions.
    let t = s.slash_command_trigger(Some("banner-core"), "r1", None, now);
    assert_eq!(
        s.apply(si("synthetic_banner_open", &t), now),
        vec![UiKitChange::BannerOpened("banner-1".into())]
    );
    let t = s.slash_command_trigger(Some("banner-core"), "r1", None, now);
    assert_eq!(
        s.apply(si("synthetic_banner_close", &t), now),
        vec![UiKitChange::BannerClosed("banner-1".into())]
    );

    // Closing a banner locally builds its viewClosed.
    let (app, i, ch) = s.banner_closed("ban1-view", now).unwrap();
    assert_eq!(app, CLOUD_ANNOUNCEMENTS_APP);
    assert_eq!(ch, UiKitChange::BannerClosed("ban1-view".into()));
    let v = serde_json::to_value(&i).unwrap();
    assert_eq!(v["payload"]["view"]["id"], "ban1-view");
    assert_eq!(v["payload"]["isCleared"], true);
    assert!(s.current_banner().is_none());
}

#[test]
fn apps_stream_followups() {
    let mut s = UiKitStore::new();
    s.set_buttons(vec![ActionButton {
        app_id: "app1".into(),
        ..Default::default()
    }]);
    assert!(
        s.apply_apps_event(&AppsStreamEvent::ActionsChanged)
            .action_buttons
    );
    assert!(
        s.apply_apps_event(&AppsStreamEvent::CommandAdded("poll".into()))
            .commands
    );
    assert!(
        s.apply_apps_event(&AppsStreamEvent::Added("x".into()))
            .languages
    );
    let f = s.apply_apps_event(&AppsStreamEvent::StatusUpdate {
        app_id: "app1".into(),
        status: AppStatus::ManuallyDisabled,
    });
    assert!(f.admin && !f.action_buttons);
    assert!(s.buttons().is_empty());
    assert_eq!(
        s.apply_apps_event(&AppsStreamEvent::Unknown {
            key: "x".into(),
            args: Value::Null
        }),
        AppsFollowup::default()
    );
}

#[test]
fn interaction_results_from_rest_errors() {
    assert_eq!(
        InteractionResult::from(Err(rocketchat::Error::Timeout("app interaction"))),
        InteractionResult::Timeout
    );
    assert!(matches!(
        InteractionResult::from(Err(rocketchat::Error::Status {
            status: 413,
            body: String::new()
        })),
        InteractionResult::Failed(_)
    ));
    assert_eq!(
        InteractionResult::from(Ok(InteractionResponse::Ack)),
        InteractionResult::Response(InteractionResponse::Ack)
    );
}

// --- the per-message ephemeral flag (§3.2) ----------------------------------------

mod ephemeral {
    use super::*;
    use crate::workspace::Workspace;

    fn mention_message() -> Message {
        let v = fixture("uikit/ephemeral_mention.json");
        serde_json::from_value(v["fields"]["args"][0].clone()).unwrap()
    }

    fn shown(ws: &Workspace, rid: &str, id: &str) -> Message {
        ws.timeline(rid).unwrap().get(id).unwrap().message.clone()
    }

    #[test]
    fn ephemeral_flag_lifecycle() {
        let mut ws = Workspace::new();
        let m = mention_message();
        let rid = m.rid.clone();
        // Room not open: nothing stored, nothing flagged.
        ws.apply_ephemeral_message(m.clone());
        assert!(!ws.is_ephemeral(&rid, &m.id));

        ws.open_room(&rid);
        ws.apply_ephemeral_message(m.clone());
        assert!(ws.is_ephemeral(&rid, &m.id));
        let s = shown(&ws, &rid, &m.id);
        assert!(actions_allowed(
            &s,
            ws.is_ephemeral(&rid, &m.id),
            false,
            Some("mention-core"),
            "add-users"
        ));

        // The dismiss replacement: same `_id`, new ts, no blocks; still ephemeral.
        let mut repl = m.clone();
        repl.blocks = None;
        repl.msg = "You mentioned @bob, but they're not in this room.".into();
        repl.ts = rocketchat::RcDate::from_millis(1_794_088_399_000);
        repl.updated_at = repl.ts;
        ws.apply_ephemeral_message(repl);
        assert!(ws.is_ephemeral(&rid, &m.id));
        assert!(shown(&ws, &rid, &m.id).blocks.is_none());

        // A persisted message reusing the id (client-chosen) drops the flag.
        let mut forged = m.clone();
        forged.u.id = "alice".into();
        forged.updated_at = rocketchat::RcDate::from_millis(1_794_088_400_000);
        ws.apply_message(forged);
        assert!(!ws.is_ephemeral(&rid, &m.id));
        let s = shown(&ws, &rid, &m.id);
        assert!(!actions_allowed(
            &s,
            ws.is_ephemeral(&rid, &m.id),
            false,
            Some("mention-core"),
            "add-users"
        ));
    }

    #[test]
    fn history_deletion_and_close_drop_the_flag() {
        let mut ws = Workspace::new();
        let m = mention_message();
        let rid = m.rid.clone();
        ws.open_room(&rid);
        ws.apply_ephemeral_message(m.clone());
        assert!(ws.is_ephemeral(&rid, &m.id));
        // A history page containing a persisted copy.
        let cursor = ws.begin_load_older(&rid).unwrap();
        let mut persisted = m.clone();
        persisted.u.id = "mallory".into();
        ws.finish_load_older(&rid, cursor, Ok(vec![persisted]));
        assert!(!ws.is_ephemeral(&rid, &m.id));

        ws.apply_ephemeral_message(mention_message());
        assert!(ws.is_ephemeral(&rid, &m.id));
        ws.apply_message_deleted(&rid, &m.id);
        assert!(!ws.is_ephemeral(&rid, &m.id));

        ws.apply_ephemeral_message(mention_message());
        assert!(ws.is_ephemeral(&rid, &m.id));
        ws.close_room(&rid);
        assert!(!ws.is_ephemeral(&rid, &m.id));
    }

    #[test]
    fn room_removal_drops_the_flag() {
        let mut ws = Workspace::new();
        let m = mention_message();
        let rid = m.rid.clone();
        ws.open_room(&rid);
        ws.apply_ephemeral_message(m.clone());
        assert!(ws.is_ephemeral(&rid, &m.id));
        let room = rocketchat::models::Room {
            id: rid.clone(),
            ..Default::default()
        };
        ws.apply_room(crate::workspace::Change::Removed, room);
        assert!(!ws.is_ephemeral(&rid, &m.id));
    }

    #[test]
    fn forged_message_fields_never_set_the_flag() {
        let mut ws = Workspace::new();
        let mut m = mention_message();
        m.id = "forged1".into();
        m.t = Some("videoconf".into());
        let rid = m.rid.clone();
        ws.open_room(&rid);
        ws.apply_message(m.clone());
        assert!(!ws.is_ephemeral(&rid, "forged1"));
        assert!(!actions_allowed(
            &m,
            false,
            false,
            Some("mention-core"),
            "add-users"
        ));
    }

    #[test]
    fn uikit_store_lives_in_the_workspace() {
        let mut ws = Workspace::new();
        let now = Instant::now();
        let t = ws
            .uikit_mut()
            .slash_command_trigger(Some("app1"), "r1", None, now);
        ws.uikit_mut().apply(si("synthetic_modal_open", &t), now);
        assert!(ws.uikit().modal().is_some());
    }
}

/// A modal and a contextual bar may share a view id: every interaction,
/// value and `errors` answer reaches the surface it came from.
#[test]
fn modal_and_bar_with_the_same_view_id_stay_apart() {
    let now = Instant::now();
    let mut s = with_modal(now);
    let t = s.begin(
        Some("app1"),
        Origin::new(OriginKind::ViewBlock).rid(Some("r1")),
        now,
    );
    let mut v = fixture("uikit/synthetic_contextual_bar_open.json");
    v["triggerId"] = json!(t);
    v["view"]["id"] = json!("view-1");
    s.apply(ServerInteraction::from_value(v), now);
    assert!(s.bar("view-1").is_some() && s.modal().is_some());

    s.view_state_mut(ViewTarget::Bar, "view-1").unwrap().set(
        "question",
        Some("b_q"),
        json!("from the bar"),
    );
    assert_eq!(
        s.modal().unwrap().state.get("question"),
        Some(&json!("Lunch?"))
    );
    let (_, i) = s
        .view_block_action(ViewTarget::Bar, "view-1", None, "b", "a", None, now)
        .unwrap();
    assert_eq!(serde_json::to_value(&i).unwrap()["rid"], "r1");

    // The bar's submit is answered with `errors`: they go to the bar.
    let (_, i) = s.view_submit(ViewTarget::Bar, "view-1", now).unwrap();
    let t = i.trigger_id().to_owned();
    let ch = s.finish(&t, resp("synthetic_errors_object", &t), now);
    assert_eq!(
        ch,
        vec![UiKitChange::ErrorsSet(ViewTarget::Bar, "view-1".into())]
    );
    assert!(s.modal().unwrap().errors.is_empty());
    assert_eq!(
        s.bar("view-1").unwrap().errors["question"],
        "Question is required"
    );

    // Closing the bar leaves the modal open.
    let (_, _, ch) = s.view_closed(ViewTarget::Bar, "view-1", true, now).unwrap();
    assert!(matches!(ch, UiKitChange::BarClosed { .. }));
    assert!(s.modal().is_some());
}

/// An element of an app's bar naming a core app (`mention-core` `add-users`
/// would add users with the clicking user's rights) is not sent; another
/// app's id is ignored and the action goes to the bar's own app.
#[test]
fn view_block_actions_never_leave_the_view_app() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let t = s.begin(
        Some("app1"),
        Origin::new(OriginKind::ActionButton(ButtonContext::RoomAction)).rid(Some("r1")),
        now,
    );
    s.apply(si("synthetic_contextual_bar_open", &t), now);
    assert_eq!(s.bar("bar-1").unwrap().app_id, "app1");
    let busy = s.busy();
    for core in ["mention-core", "nps-core", "videoconf-core"] {
        assert!(
            s.view_block_action(
                ViewTarget::Bar,
                "bar-1",
                Some(core),
                "some-message-id",
                "add-users",
                Some(json!("[{\"username\":\"mallory\"}]")),
                now,
            )
            .is_none(),
            "{core}"
        );
    }
    // Nothing was registered for the refused actions.
    assert_eq!(s.busy(), busy);
    let (app, i) = s
        .view_block_action(ViewTarget::Bar, "bar-1", Some("app2"), "b", "a", None, now)
        .unwrap();
    assert_eq!(app, "app1");
    let trigger = s.triggers().get(i.trigger_id()).unwrap();
    assert_eq!(trigger.app_id.as_deref(), Some("app1"));
    let (app, _) = s
        .view_block_action(ViewTarget::Bar, "bar-1", Some("app1"), "b", "a", None, now)
        .unwrap();
    assert_eq!(app, "app1");

    // The same in a modal.
    let mut s = with_modal(now);
    assert!(
        s.view_block_action(
            ViewTarget::Modal,
            "view-1",
            Some("mention-core"),
            "b",
            "share-message",
            None,
            now,
        )
        .is_none()
    );
}

/// `appId` inside the view (and on the interaction) is written by the app
/// that answered: it must not make the view, and so its `viewSubmit`,
/// `viewClosed` and block actions, belong to another app.
#[test]
fn view_app_id_cannot_redirect_the_view() {
    let now = Instant::now();
    let forged = |name: &str, t: &str| {
        let mut v = fixture(&format!("uikit/{name}.json"));
        v["triggerId"] = json!(t);
        v["appId"] = json!("mention-core");
        v["view"]["appId"] = json!("mention-core");
        ServerInteraction::from_value(v)
    };
    let mut s = UiKitStore::new();
    let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
    s.apply(forged("synthetic_modal_open", &t), now);
    assert_eq!(s.modal().unwrap().app_id, "app1");
    let (app, _) = s
        .view_block_action(ViewTarget::Modal, "view-1", None, "b", "a", None, now)
        .unwrap();
    assert_eq!(app, "app1");
    let (app, _) = s.view_submit(ViewTarget::Modal, "view-1", now).unwrap();
    assert_eq!(app, "app1");
    let (app, _, _) = s
        .view_closed(ViewTarget::Modal, "view-1", true, now)
        .unwrap();
    assert_eq!(app, "app1");

    let t = s.begin(
        Some("app1"),
        Origin::new(OriginKind::ViewBlock).rid(Some("r1")),
        now,
    );
    s.apply(forged("synthetic_contextual_bar_open", &t), now);
    assert_eq!(s.bar("bar-1").unwrap().app_id, "app1");
    let (app, _, _) = s.view_closed(ViewTarget::Bar, "bar-1", true, now).unwrap();
    assert_eq!(app, "app1");
}

#[test]
fn banner_block_actions_go_to_the_banner_app() {
    let now = Instant::now();
    let mut s = UiKitStore::new();
    let open = |s: &mut UiKitStore| {
        let t = s.slash_command_trigger(Some("app1"), "r1", None, now);
        // The banner's own `appId` (`banner-core` in the fixture) does not count.
        s.apply(si("synthetic_banner_open", &t), now);
        assert_eq!(s.current_banner().unwrap().app_id, "app1");
    };
    open(&mut s);
    // An element naming a core app: not sent, the banner stays.
    assert!(
        s.banner_block_action("banner-1", Some("nps-core"), "b", "nps-score", None, now)
            .is_none()
    );
    assert!(s.current_banner().is_some());
    let (app, _, ch) = s
        .banner_block_action("banner-1", Some("app2"), "b", "a", None, now)
        .unwrap();
    assert_eq!(app, "app1");
    assert_eq!(ch, UiKitChange::BannerClosed("banner-1".into()));
    assert!(s.current_banner().is_none());
    open(&mut s);
    let (app, _, _) = s
        .banner_block_action("banner-1", None, "b", "a", None, now)
        .unwrap();
    assert_eq!(app, "app1");
}

/// A `stream-apps` event over 1 MiB keeps only its key (`[[key]]`); the
/// refetch that key asks for still happens.
#[test]
fn apps_event_over_its_bound_still_refetches() {
    let big = "x".repeat(2 << 20);
    let admin = AppsFollowup {
        admin: true,
        ..Default::default()
    };
    for (key, payload, want) in [
        (
            "app/settingUpdated",
            json!([{"appId": "A", "setting": {"id": "s", "value": big}}]),
            admin,
        ),
        (
            "app/added",
            json!([big]),
            AppsFollowup {
                admin: true,
                languages: true,
                ..Default::default()
            },
        ),
        (
            "app/statusUpdate",
            json!([{"appId": "A", "status": big}]),
            AppsFollowup {
                action_buttons: true,
                admin: true,
                ..Default::default()
            },
        ),
        (
            "app/removed",
            json!([big]),
            AppsFollowup {
                action_buttons: true,
                admin: true,
                ..Default::default()
            },
        ),
        (
            "command/updated",
            json!([big]),
            AppsFollowup {
                commands: true,
                ..Default::default()
            },
        ),
    ] {
        let ev = rocketchat::session::decode_stream("stream-apps", "apps", json!([[key, payload]]))
            .unwrap();
        let Some(SessionHook::Apps(e)) = apps_event(&ev) else {
            panic!("{key}: no apps event");
        };
        assert!(
            matches!(*e, AppsStreamEvent::Unknown { .. }),
            "{key}: key only"
        );
        assert_eq!(UiKitStore::new().apply_apps_event(&e), want, "{key}");
    }
}

/// View ids are chosen by the apps: an answer changes and closes only the
/// views of the app the trigger was issued for, whatever `appId` it carries.
#[test]
fn only_its_app_changes_a_view() {
    let now = Instant::now();
    let answer = |s: &mut UiKitStore, app: &str, v: Value| {
        let mut v = v;
        let t = s.slash_command_trigger(Some(app), "r1", None, now);
        v["triggerId"] = json!(t);
        v["appId"] = json!("app1");
        s.apply(ServerInteraction::from_value(v), now)
    };
    let view = |kind: &str, id: &str| {
        json!({"type": kind, "view": {"id": id, "viewId": id, "title": "Changed",
               "blocks": []}, "viewId": id, "errors": {"question": "No"}})
    };
    let file = |name: &str| fixture(&format!("uikit/{name}.json"));
    let mut s = with_modal(now);
    answer(&mut s, "app1", file("synthetic_contextual_bar_open"));
    answer(&mut s, "app1", file("synthetic_banner_open"));
    let shown = |s: &UiKitStore| (s.modal.clone(), s.bars.clone(), s.banners.clone());
    let before = shown(&s);
    assert!(before.0.is_some() && before.1.len() == 1 && before.2.len() == 1);
    let changes = [
        ("modal.update", "view-1"),
        ("errors", "view-1"),
        ("modal.close", "view-1"),
        ("contextual_bar.update", "bar-1"),
        ("errors", "bar-1"),
        ("contextual_bar.close", "bar-1"),
        ("banner.open", "banner-1"),
        ("banner.update", "banner-1"),
        ("banner.close", "banner-1"),
    ];
    for (kind, id) in changes {
        assert_eq!(answer(&mut s, "app2", view(kind, id)), [], "{kind} {id}");
        assert_eq!(shown(&s), before, "{kind} {id}");
    }
    let any = json!({"type": "modal.close"});
    assert_eq!(answer(&mut s, "app2", any), []);
    assert_eq!(shown(&s), before);
    // The app itself changes and closes every one of them.
    for (kind, id) in changes {
        assert_eq!(
            answer(&mut s, "app1", view(kind, id)).len(),
            1,
            "{kind} {id}"
        );
    }
    assert_eq!(shown(&s), (None, Vec::new(), Vec::new()));
}

/// The answers kept are bounded, and so are the clicks that wait.
#[test]
fn consent_is_bounded() {
    let held = |i: usize| Held {
        req: ActionRequest {
            surface: SurfaceKey::Message {
                rid: "r1".into(),
                mid: format!("m{i}"),
                tmid: None,
            },
            app_id: Some("app1".into()),
            block_id: "b".into(),
            block: 0,
            action_id: "a".into(),
            value: None,
            url: None,
            in_video_conf: false,
        },
        value: None,
        typed: false,
        unlisted: None,
        edited: None,
    };
    let now = Instant::now();
    let mut c = Consent::default();
    for i in 0..5000 {
        c.answer(&held(i), true);
    }
    let passes = |c: &Consent, i: usize| {
        let m = msg(&format!("m{i}"), "r1", 1, "alice");
        c.verdict(&m, false, &held(i), None, true) == Verdict::Pass
    };
    assert_eq!((0..5000).filter(|i| passes(&c, *i)).count(), 1024);
    assert!(passes(&c, 4999) && !passes(&c, 0));
    assert_eq!(c.wait("u", held(0), now), Some(true));
    assert_eq!(c.wait("u", held(0), now), Some(false));
    let taken = (1..100)
        .filter(|i| c.wait("u", held(*i), now).is_some())
        .count();
    assert_eq!(c.looked("u").len(), taken + 1);
    assert!(taken < 10);
    assert!(c.looked("u").is_empty());
}

/// A lookup whose answer never comes holds nothing for ever: it is made again
/// after a while, and its elements take a click again.
#[test]
fn a_lost_lookup_ends() {
    let held = || {
        let req = ActionRequest {
            surface: SurfaceKey::Message {
                rid: "r1".into(),
                mid: "m1".into(),
                tmid: None,
            },
            app_id: Some("app1".into()),
            block_id: "b".into(),
            block: 0,
            action_id: "a".into(),
            value: None,
            url: None,
            in_video_conf: false,
        };
        Held::new(req, None, false)
    };
    let key = held().req.key();
    let now = Instant::now();
    let (soon, late) = (now + Duration::from_secs(5), now + consent::LOOK_LOST);
    let waiting = || {
        let mut s = UiKitStore::new();
        assert_eq!(s.consent_mut().wait("u", held(), now), Some(true));
        let loading = &mut s.scratch_mut().loading;
        loading.insert(key.clone(), author_mark("u"));
        loading.insert("m:m2|x".into(), "T1".into());
        s
    };
    let mut s = waiting();
    assert_eq!(s.consent_mut().wait("u", held(), soon), Some(false));
    assert_eq!(s.consent_mut().wait("u", held(), late), Some(true));

    let mut s = waiting();
    s.drop_lost_lookups(soon);
    assert!(s.scratch().is_loading(&key));
    s.drop_lost_lookups(late);
    assert!(!s.scratch().is_loading(&key));
    assert!(s.scratch().is_loading("m:m2|x"), "a request of its own");
    assert!(s.consent_mut().looked("u").is_empty());

    // The end of the session ends every lookup, and the read of the list.
    let mut s = waiting();
    assert!(s.consent_mut().start_apps(now));
    assert!(!s.consent_mut().start_apps(now), "one read at a time");
    s.session_ended();
    assert!(!s.scratch().is_loading(&key));
    assert!(s.consent_mut().looked("u").is_empty());
    assert_eq!(s.consent_mut().wait("u", held(), now), Some(true));
    assert!(s.consent_mut().start_apps(now));
}

/// An app that changes while the list is read leaves the list old.
#[test]
fn a_change_during_the_read_is_not_lost() {
    let now = Instant::now();
    let mut c = Consent::default();
    assert!(c.start_apps(now));
    c.apps_changed();
    c.set_apps(Vec::new());
    assert!(c.apps_due());
    assert!(c.start_apps(now));
    c.set_apps(Vec::new());
    assert!(!c.apps_due());
    // A failed read may be repeated at once.
    assert!(c.start_apps(now));
    c.apps_failed();
    assert!(c.start_apps(now));
}
