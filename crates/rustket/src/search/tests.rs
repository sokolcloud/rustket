#![allow(clippy::unwrap_used)]

use rocketchat::models::{Room, RoomType, Subscription, User};
use rustket_core::Workspace;
use rustket_core::search::Has;
use rustket_core::workspace::Change;

use super::*;

fn ws() -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_me(User {
        id: "u1".into(),
        username: Some("alice".into()),
        ..Default::default()
    });
    for (rid, name, t) in [
        ("r1", "general", RoomType::Channel),
        ("r2", "dev-team", RoomType::Private),
        ("d1", "bob", RoomType::Direct),
    ] {
        ws.apply_subscription(
            Change::Inserted,
            Subscription {
                id: format!("s-{rid}"),
                rid: rid.into(),
                name: name.into(),
                t,
                open: true,
                ..Default::default()
            },
        );
        ws.apply_room(
            Change::Inserted,
            Room {
                id: rid.into(),
                t,
                name: Some(name.into()),
                ..Default::default()
            },
        );
    }
    ws
}

fn starts(outs: &[Out]) -> bool {
    outs.iter().any(|o| matches!(o, Out::Start))
}

#[test]
fn typing_debounces_and_stale_debounces_are_ignored() {
    let ws = ws();
    let mut v = SearchView::new(String::new());
    let outs = v.update(Msg::Query("dep".into()), &ws);
    let Some(Out::Debounce(first)) = outs.first().cloned() else {
        panic!("{outs:?}")
    };
    let outs = v.update(Msg::Query("deploy".into()), &ws);
    let Some(Out::Debounce(second)) = outs.first().cloned() else {
        panic!("{outs:?}")
    };
    assert!(v.update(Msg::Debounced(first), &ws).is_empty());
    assert!(starts(&v.update(Msg::Debounced(second), &ws)));
    assert!(starts(&v.update(Msg::Submit, &ws)));
}

#[test]
fn builder_rewrites_the_query() {
    let ws = ws();
    let mut v = SearchView::new("deploy".into());
    assert!(starts(&v.update(Msg::ToggleHas(Has::Link), &ws)));
    assert_eq!(v.query, "has:link deploy");
    v.update(Msg::ToggleMentionsMe, &ws);
    assert_eq!(v.query, "mention:alice has:link deploy");
    v.update(Msg::ToggleMentionsMe, &ws);
    v.update(Msg::AddFrom("bob".into()), &ws);
    v.update(Msg::AddRoom("general".into()), &ws);
    assert_eq!(v.query, "from:bob has:link in:#general deploy");
    v.update(Msg::RemoveFrom("bob".into()), &ws);
    v.update(Msg::RemoveRoom("general".into()), &ws);
    v.update(Msg::ToggleHas(Has::Link), &ws);
    assert_eq!(v.query, "deploy");
    // Pickers: Enter takes the first suggestion, or a typed date.
    v.update(Msg::Pick(Some(Picker::In)), &ws);
    v.update(Msg::PickerInput("dev".into()), &ws);
    assert!(starts(&v.update(Msg::PickerSubmit, &ws)));
    assert!(v.picker.is_none());
    assert_eq!(v.parsed().rooms, ["dev-team"]);
    v.update(Msg::Pick(Some(Picker::From)), &ws);
    v.update(Msg::PickerInput("@carol".into()), &ws);
    v.update(Msg::PickerSubmit, &ws);
    assert_eq!(v.parsed().from, ["carol"], "an unknown username as typed");
    v.update(Msg::Pick(Some(Picker::Before)), &ws);
    v.update(Msg::PickerInput("bad".into()), &ws);
    assert!(v.update(Msg::PickerSubmit, &ws).is_empty());
    v.update(Msg::PickerInput("1/2/2026".into()), &ws);
    v.update(Msg::PickerSubmit, &ws);
    assert!(v.query.contains("before:01/02/2026"));
    v.update(Msg::ClearDate(Picker::Before), &ws);
    assert!(!v.query.contains("before:"));
    // Clicking the open picker's chip closes it.
    v.update(Msg::Pick(Some(Picker::After)), &ws);
    v.update(Msg::Pick(Some(Picker::After)), &ws);
    assert!(v.picker.is_none());
}

#[test]
fn suggestions() {
    let ws = ws();
    let users = user_suggestions(&ws, "");
    assert_eq!(users[0].0, "alice");
    assert!(users.iter().any(|u| u.0 == "bob"));
    assert_eq!(user_suggestions(&ws, "@bo")[0].0, "bob");
    let rooms: Vec<String> = room_suggestions(&ws, "#dev")
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(rooms, ["dev-team"]);
}

#[test]
fn highlights_index_the_text_shown() {
    // Bidi controls (3 bytes each) are dropped before the ranges are
    // computed: ranges into the raw text made view() panic mid-character.
    for (text, word) in [
        ("\u{202A}+7912\u{202C} звонить завтра", "звонить"),
        ("\u{202B}Привет, коллеги! Как дела?", "коллеги"),
        ("\u{2068}мир\u{2069} мир", "мир"),
    ] {
        let (snip, ranges) = hit_snippet(text, &[word.to_owned()], 220);
        assert!(!ranges.is_empty(), "{text:?}");
        for r in &ranges {
            assert_eq!(&snip[r.clone()].to_lowercase(), word, "{text:?}");
        }
    }
}

/// The link of a quoted message is not in the snippet of the reply; any
/// other address is.
#[test]
fn snippets_leave_quote_links_out() {
    let words = ["agreed".to_owned()];
    let of = |text: &str| hit_snippet(text, &words, 220);
    let quote = "[ ](https://chat.example.com/channel/x?msg=abc) agreed";
    assert_eq!(of(quote), of("agreed"));
    let other = "[ ](https://example.com/x) agreed";
    assert_eq!(of(other).0, other);
}

/// A result that only quotes (a forward without a comment) has a snippet:
/// what it quotes, else the address, with the match in it.
#[test]
fn snippets_of_messages_that_only_quote() {
    let words = ["general".to_owned()];
    let mut m = RcMessage {
        msg: "[ ](https://chat.example.com/channel/general?msg=abc)".into(),
        ..Default::default()
    };
    let (text, ranges) = message_snippet(&m, &words, 220);
    assert_eq!(text, "https://chat.example.com/channel/general?msg=abc");
    assert_eq!(ranges.len(), 1);
    assert_eq!(&text[ranges[0].clone()], "general");
    m.attachments = Some(vec![rocketchat::models::MessageAttachment {
        text: Some("a general remark".into()),
        ..Default::default()
    }]);
    // As the result's row asks for it.
    let snip = SearchView::new("general".into()).snippet(&m, &words, 220);
    assert_eq!(snip.0, "a general remark");
    assert_eq!(snip.1, std::slice::from_ref(&(2..9)));
    // A forward of a forward: its quote has no text of its own.
    m.attachments.as_mut().unwrap()[0].text = Some(m.msg.clone());
    let (text, ranges) = message_snippet(&m, &words, 220);
    assert_eq!(text, "https://chat.example.com/channel/general?msg=abc");
    assert_eq!(ranges.len(), 1);
    // A message with a text keeps it, whatever it quotes.
    m.msg.push_str(" agreed");
    assert_eq!(message_snippet(&m, &words, 220).0, "agreed");
}

/// A result's snippet is made of the text's first 16 KiB: a match past
/// them is not looked for, and a short text gives what it gave before.
#[test]
fn snippet_reads_a_bounded_window() {
    let words = ["needle".to_owned()];
    let text = format!("{}needle", "word ".repeat(200_000));
    let window = &text[..16 * 1024];
    assert_eq!(
        hit_snippet(&text, &words, 220),
        hit_snippet(window, &words, 220)
    );
    let short = "a needle in a short text";
    assert_eq!(
        hit_snippet(short, &words, 220),
        rustket_core::search::snippet(short, &words, 220)
    );
    // The tag of a text past the window follows its length and window.
    assert_eq!(
        text_tag(&text),
        text_tag(&format!("{}x", &text[..text.len() - 1]))
    );
    assert_ne!(text_tag(&text), text_tag(&format!("{text}x")));
    // The window counts characters: a match after 5,000 four-byte
    // characters (the server's default message size) is found.
    let wide = format!("{} needle", "😀".repeat(5_000));
    let (_, ranges) = hit_snippet(&wide, &words, 220);
    assert_eq!(ranges.len(), 1, "{ranges:?}");
}

fn server() -> crate::workspace::ServerState {
    let entry = rustket_core::config::ServerEntry {
        id: rustket_core::ServerId("s-search".into()),
        url: "http://localhost:3000".into(),
        ..Default::default()
    };
    crate::workspace::ServerState::from_entry(&entry, &Default::default()).unwrap()
}

#[test]
fn closed_view_keeps_its_run_until_the_account_resets() {
    use crate::workspace::MainView;
    use rustket_core::search::{Backend, SearchRun};
    let mut s = server();
    let mut v = SearchView::new("kumquat from:bob".into());
    v.set_run(Some(SearchRun::new(
        7,
        "kumquat".into(),
        Backend::Provider,
        vec!["r1".into()],
        0,
        false,
    )));
    s.main_view = Some(MainView::Search(Box::new(v)));
    // Another view (All unreads, Drafts …) replaces it: put away, run kept.
    s.show_main_view(MainView::Drafts(crate::drafts::DraftsView::new()));
    let stash = s.search.stash.as_ref().unwrap();
    assert_eq!(stash.query, "kumquat from:bob");
    assert_eq!(stash.run.as_ref().map(|r| r.id), Some(7));
    // Logout / another account: nothing of it is left.
    s.reset();
    assert!(s.search.stash.is_none());
}

/// A server-wide answer too large to load says so when the run stops; any
/// other failure keeps the generic text.
#[test]
fn a_search_answer_too_large_is_said_so() {
    use rustket_core::inbox::load::LoadFailure;
    use rustket_core::search::{Backend, Next};
    let t0 = std::time::Instant::now();
    let mut pacing = Pacing::default();
    let mut run = SearchRun::new(1, "q".into(), Backend::Global, Vec::new(), 0, false);
    let generic = stopped_texts(&run);
    assert_eq!(run.next(t0, &mut pacing), Next::Fetch(Target::All));
    note_failure(&mut run, &Failure::from(rocketchat::Error::BodyTooLarge));
    run.finish(&Target::All, Err(LoadFailure::Other), t0, &mut pacing);
    assert!(run.stopped);
    let too_large = crate::i18n::t!("errors.response_too_large").into_owned();
    assert_eq!(stopped_texts(&run), (too_large.clone(), too_large));
    let mut other = SearchRun::new(2, "q".into(), Backend::Global, Vec::new(), 0, false);
    note_failure(&mut other, &Failure::from(rocketchat::Error::Refused));
    assert_eq!(stopped_texts(&other), generic);
}

#[test]
fn picker_suggestions_follow_the_input() {
    let ws = ws();
    let mut v = SearchView::new(String::new());
    v.update(Msg::Pick(Some(Picker::In)), &ws);
    assert!(v.suggestions.iter().any(|r| r.0 == "dev-team"));
    v.update(Msg::PickerInput("gen".into()), &ws);
    let rooms: Vec<&str> = v.suggestions.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(rooms, ["general"]);
    v.update(Msg::Pick(None), &ws);
    assert!(v.suggestions.is_empty());
}

#[test]
fn snippet_follows_a_server_copy_that_replaced_a_cached_hit() {
    use rustket_core::search::{Backend, SearchRun};
    let mut v = SearchView::new("deploy".into());
    v.set_run(Some(SearchRun::new(
        3,
        "deploy".into(),
        Backend::Provider,
        vec!["r1".into()],
        0,
        false,
    )));
    let words = ["deploy".to_owned()];
    let mut m = RcMessage {
        id: "m1".into(),
        rid: "r1".into(),
        msg: "deploy at 5pm, password hunter2".into(),
        ..Default::default()
    };
    assert!(v.snippet(&m, &words, 220).0.contains("hunter2"));
    // The room's server answer brings the edited text in the same run.
    m.msg = "deploy at 6pm".into();
    let snip = v.snippet(&m, &words, 220);
    assert_eq!(snip.0, "deploy at 6pm");
    assert!(!snip.1.is_empty());
}

#[test]
fn a_query_edited_before_closing_is_searched_on_reopening() {
    use rustket_core::search::{Backend, SearchRun};
    let ws = ws();
    let mut v = SearchView::new("kumquat".into());
    v.set_run(Some(SearchRun::new(
        5,
        "kumquat".into(),
        Backend::Provider,
        vec!["r1".into()],
        0,
        false,
    )));
    assert!(v.resumable());
    // Typed, then closed before the debounce ran out.
    let outs = v.update(Msg::Query("kumquat deploy".into()), &ws);
    assert!(matches!(outs.as_slice(), [Out::Debounce(_)]));
    let v = Box::new(v).stashed();
    assert_eq!(v.query, "kumquat deploy");
    assert!(!v.resumable());
    // No run at all: nothing to resume either.
    assert!(!SearchView::new("kumquat".into()).resumable());
}
