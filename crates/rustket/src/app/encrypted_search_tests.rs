#![allow(clippy::unwrap_used)]
//! The words of a search and what a server ([`MockRc`]) gets of them.

use rocketchat::RcDate;
use rocketchat::models::{RoomType, User};
use rustket_core::e2e::memory::Why;
use rustket_core::search::{Pacing, Provider};
use rustket_core::sync::InitialData;
use rustket_core::workspace::ConnectionState;
use rustket_core::{Change, Workspace, cache::CachedState};
use serde_json::json;

use super::answers::tests::mock_rc::{Reply, Request, UID};
use super::dm_reply_tests::{Live, join, outputs, room_of, sub};
use crate::login_mock::run;
use crate::message::Message;
use crate::room;
use crate::room::panel::{BodyMsg, Kind, Message as PanelMsg, files, messages};

const WORDS: &str = "where is the treasure";
const SEARCH: &str = "/api/v1/chat.search";
const THREADS: &str = "/api/v1/chat.getThreadsList";
const FILES: &str = "/api/v1/groups.files";

/// The panels with a field whose words the server gets.
const PANELS: [Kind; 3] = [Kind::Search, Kind::Threads, Kind::Files];

/// The room `r1` turns encrypted or readable.
fn encrypted(l: &mut Live, rid: &str, on: bool) {
    let ws = &mut l.server().workspace;
    let mut r = ws.room(rid).unwrap().room.clone().unwrap();
    r.encrypted = Some(on);
    ws.apply_room(Change::Updated, r);
}

async fn live() -> Live {
    answering(Live::start(RoomType::Private).await)
}

fn answering(l: Live) -> Live {
    let none = json!({"messages": [], "success": true});
    l.mock.route("GET", SEARCH, Reply::json(200, none));
    let none = json!({"threads": [], "count": 0, "offset": 0, "total": 0, "success": true});
    l.mock.route("GET", THREADS, Reply::json(200, none));
    let none = json!({"files": [], "count": 0, "offset": 0, "total": 0, "success": true});
    l.mock.route("GET", FILES, Reply::json(200, none));
    l
}

/// Whether the server got a word of [`WORDS`] in any request.
fn told(l: &Live) -> bool {
    let has = |r: &Request| format!("{}?{} {}", r.path, r.query, r.body).contains("treasure");
    l.mock.requests().iter().any(has)
        || l.mock
            .ddp_frames()
            .iter()
            .any(|(_, f)| f.to_string().contains("treasure"))
}

/// Opens the panel `kind`; its first load ends.
async fn open(l: &mut Live, kind: Kind) {
    open_in(l, "r1", kind).await;
}

async fn open_in(l: &mut Live, rid: &str, kind: Kind) {
    let tell = |l: &mut Live, m| {
        let (sid, epoch) = (l.sid.clone(), l.server().generation);
        let m = room::Message::Panel(m);
        l.app.update(Message::Room(sid, epoch, rid.to_owned(), m))
    };
    let _ = tell(l, PanelMsg::Open(kind));
    let g = l.server().rooms[rid].panel.generation();
    let task = tell(l, PanelMsg::Activate(g));
    l.settle(task).await;
}

/// The person types [`WORDS`] into the field of the open panel.
fn typed(l: &mut Live) -> iced::Task<Message> {
    let panel = &l.server().rooms["r1"].panel;
    let m = if panel.kind() == Some(&Kind::Files) {
        BodyMsg::Files(files::Msg::Query(WORDS.into()))
    } else {
        BodyMsg::Messages(messages::Msg::Query(WORDS.into()))
    };
    let g = panel.generation();
    l.tell(room::Message::Panel(PanelMsg::Body(g, m)))
}

/// Types [`WORDS`], waits out the typing pause and lets `meanwhile` happen in
/// it; the search that follows runs to its end.
async fn type_words(l: &mut Live, meanwhile: impl FnOnce(&mut Live)) {
    let task = typed(l);
    let typed = outputs(task).await;
    meanwhile(l);
    for m in typed {
        let task = l.app.update(m);
        l.settle(task).await;
    }
}

/// The search and the filters of threads and files send the words of a
/// readable room, and none of an encrypted one or one with the open question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_room_sends_no_words() {
    for kind in PANELS {
        let mut l = live().await;
        open(&mut l, kind.clone()).await;
        type_words(&mut l, |_| {}).await;
        assert!(told(&l), "{kind:?}: a readable room is searched");
        for asks in [false, true] {
            let mut l = live().await;
            encrypted(&mut l, "r1", true);
            if asks {
                encrypted(&mut l, "r1", false);
            }
            open(&mut l, kind.clone()).await;
            type_words(&mut l, |_| {}).await;
            assert!(!told(&l), "{kind:?} {asks}");
            for (list, path) in [(Kind::Threads, THREADS), (Kind::Files, FILES)] {
                let loads = l.mock.requests_to("GET", path).len();
                assert_eq!(loads, usize::from(kind == list), "{kind:?}");
            }
            if asks {
                let ws = &mut l.server().workspace;
                assert!(ws.agree_to_readable("r1", Why::RoomOff));
                type_words(&mut l, |_| {}).await;
                assert!(told(&l), "{kind:?}: after the yes");
            }
        }
    }
}

/// A room that turns encrypted in the typing pause sends nothing either;
/// threads and files are listed without the words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn words_typed_before_the_encryption_stay_here() {
    for kind in PANELS {
        let mut l = live().await;
        open(&mut l, kind.clone()).await;
        type_words(&mut l, |l| encrypted(l, "r1", true)).await;
        assert!(!told(&l), "{kind:?}");
        let _ = l.tell(room::Message::Panel(PanelMsg::Close));
    }
}

/// A search over all rooms asks none that is or was encrypted, also one that
/// `in:` names, nor one that turns encrypted while it waits for its turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_of_all_rooms_leaves_encrypted_ones_out() {
    use crate::search::Msg as Find;
    let mut l = live().await;
    let ws = &mut l.server().workspace;
    for (i, name) in ["later", "secret", "former"].into_iter().enumerate() {
        let mut r = room_of(name, name, RoomType::Private);
        r.lm = RcDate::from_millis(5_000 - i as i64);
        join(ws, r);
    }
    let mut first = ws.room("r1").unwrap().room.clone().unwrap();
    first.lm = RcDate::from_millis(9_000);
    ws.apply_room(Change::Updated, first);
    ws.apply_connection(ConnectionState::Connected);
    encrypted(&mut l, "secret", true);
    encrypted(&mut l, "former", true);
    encrypted(&mut l, "former", false);
    let _ = l.app.open_search(&l.sid.clone(), false);
    let _ = l.app.update(Message::Noop);
    l.server().search.provider = Provider::Known(None);
    let epoch = l.server().generation;
    let find = |l: &mut Live, m| l.app.update(Message::Search(l.sid.clone(), epoch, m));
    let _ = find(&mut l, Find::Query(format!("in:secret in:former {WORDS}")));
    let task = find(&mut l, Find::Submit);
    l.settle(task).await;
    assert!(!told(&l), "in:");

    let _ = find(&mut l, Find::Query(WORDS.into()));
    let running = run(find(&mut l, Find::Submit));
    l.mock.wait_request(|r| r.is("GET", SEARCH));
    encrypted(&mut l, "later", true);
    l.server().search.pacing = Pacing::default();
    let task = find(&mut l, Find::Pace);
    l.settle(task).await;
    running.abort();
    let asked: Vec<_> = l
        .mock
        .requests_to("GET", SEARCH)
        .iter()
        .filter_map(|r| r.query_param("roomId"))
        .collect();
    assert_eq!(asked, ["r1"]);
    let view = l.server().main_view.as_ref().and_then(|v| v.search());
    assert_eq!(view.unwrap().run.as_ref().unwrap().encrypted, 3);
}

/// Whether a room is encrypted is not known: from its subscription alone, or
/// while only the saved state is shown. Nothing is sent, and once the room is
/// known to be readable it is searched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_that_is_not_known_sends_no_words() {
    let me = || User {
        id: UID.into(),
        username: Some("alice".into()),
        ..Default::default()
    };
    let room = || room_of("r1", "general", RoomType::Private);
    for kind in PANELS {
        for saved in [false, true] {
            let what = format!("{kind:?} {saved}");
            let mut l = answering(Live::knowing(RoomType::Private, Vec::new()).await);
            if saved {
                let ws = &mut l.server().workspace;
                *ws = Workspace::new();
                assert!(ws.apply_cached(CachedState {
                    me: Some(me()),
                    rooms: vec![room()],
                    subscriptions: vec![sub("r1", "general", RoomType::Private)],
                    ..Default::default()
                }));
            }
            open(&mut l, kind.clone()).await;
            type_words(&mut l, |_| {}).await;
            assert!(!told(&l), "{what}");
            let ws = &mut l.server().workspace;
            if saved {
                ws.apply_initial(InitialData {
                    me: me(),
                    rooms: vec![room()],
                    subscriptions: vec![sub("r1", "general", RoomType::Private)],
                    ..Default::default()
                });
            } else {
                ws.apply_room(Change::Inserted, room());
            }
            type_words(&mut l, |_| {}).await;
            assert!(told(&l), "{what}: known");
        }
    }
}

/// The same for a search over all rooms: it leaves an unknown room out, also
/// one `in:` names, and begins once the saved state is confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_of_all_rooms_waits_for_what_is_known() {
    use crate::search::Msg as Find;
    let mut l = live().await;
    let subs = || ["r1", "r2"].map(|r| sub(r, r, RoomType::Private)).to_vec();
    let rooms = |ids: &[&str]| -> Vec<_> {
        let room = |r: &&str| room_of(r, r, RoomType::Private);
        ids.iter().map(room).collect()
    };
    let ws = &mut l.server().workspace;
    *ws = Workspace::new();
    assert!(ws.apply_cached(CachedState {
        rooms: rooms(&["r1", "r2"]),
        subscriptions: subs(),
        ..Default::default()
    }));
    ws.apply_connection(ConnectionState::Connected);
    let _ = l.app.open_search(&l.sid.clone(), false);
    let _ = l.app.update(Message::Noop);
    l.server().search.provider = Provider::Known(None);
    let epoch = l.server().generation;
    let find = |l: &mut Live, m| l.app.update(Message::Search(l.sid.clone(), epoch, m));
    let _ = find(&mut l, Find::Query(WORDS.into()));
    let task = find(&mut l, Find::Submit);
    l.settle(task).await;
    assert!(!told(&l), "only saved");

    // The record of the second room was not readable.
    l.server().workspace.apply_initial(InitialData {
        rooms: rooms(&["r1"]),
        subscriptions: subs(),
        ..Default::default()
    });
    let task = l.app.update(Message::Noop);
    l.settle(task).await;
    let asked = |l: &Live| -> Vec<_> {
        let all = l.mock.requests_to("GET", SEARCH);
        all.iter().filter_map(|r| r.query_param("roomId")).collect()
    };
    assert_eq!(asked(&l), ["r1"]);
    let view = l.server().main_view.as_ref().and_then(|v| v.search());
    assert_eq!(view.unwrap().run.as_ref().unwrap().encrypted, 1);

    l.server().search.pacing = Pacing::default();
    let _ = find(&mut l, Find::Query(format!("in:r2 {WORDS}")));
    let task = find(&mut l, Find::Submit);
    l.settle(task).await;
    assert_eq!(asked(&l), ["r1"], "in:");
}

/// Where the person may not write, the composer does not ask: the note's own
/// button is the yes, and the room is searched after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_note_asks_where_the_composer_does_not() {
    for kind in PANELS {
        let mut l = live().await;
        encrypted(&mut l, "r1", true);
        encrypted(&mut l, "r1", false);
        open(&mut l, kind.clone()).await;
        for read_only in [false, true] {
            let ws = &mut l.server().workspace;
            let mut r = ws.room("r1").unwrap().room.clone().unwrap();
            r.ro = Some(read_only);
            ws.apply_room(Change::Updated, r);
            let shown = crate::tree_probe::texts(l.app.view());
            assert_eq!(
                shown.iter().any(|t| t == "Search unencrypted"),
                read_only,
                "{kind:?} {shown:?}"
            );
        }
        let pressed = crate::tree_probe::click_text(l.app.view(), "Search unencrypted");
        for m in pressed.unwrap() {
            let task = l.app.update(m);
            l.settle(task).await;
        }
        type_words(&mut l, |_| {}).await;
        assert!(told(&l), "{kind:?}");
    }
}

/// The same of a live chat whose composer a line stands for: on hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_note_asks_in_a_live_chat_on_hold() {
    let mut l = live().await;
    let ws = &mut l.server().workspace;
    ws.apply_subscription(Change::Inserted, sub("L", "V", RoomType::Livechat));
    let chat = |hold: bool| {
        serde_json::from_value(json!({
            "_id": "L", "t": "l", "fname": "V", "open": true, "onHold": hold,
            "servedBy": {"_id": UID},
        }))
        .unwrap()
    };
    ws.apply_room(Change::Inserted, chat(false));
    let unsure = rustket_core::e2e::memory::Saved {
        incomplete: true,
        ..Default::default()
    };
    ws.restore_encryption_memory(UID, Some(unsure));
    let _ = l.app.open_room(&l.sid.clone(), "L");
    open_in(&mut l, "L", Kind::Search).await;
    for hold in [false, true] {
        l.server().workspace.apply_room(Change::Updated, chat(hold));
        let shown = crate::tree_probe::texts(l.app.view());
        let has = |t: &str| shown.iter().any(|s| s == t);
        assert_eq!(has("Search unencrypted"), hold, "{shown:?}");
        assert_eq!(has("Write unencrypted"), !hold, "{shown:?}");
    }
}

/// In the smallest window the button is out of sight, and scrolled to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notes_button_is_within_reach_in_a_small_window() {
    use iced::advanced::widget::{Id, Operation, operation::Scrollable};
    use iced::{Rectangle, Size, Vector, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};
    /// Where the button of a text is drawn, by what its scrollable moved.
    #[derive(Default)]
    struct Find {
        label: String,
        moved: Vec<Vector>,
        at: Option<Rectangle>,
    }
    impl Operation for Find {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            let before = self.moved.len();
            operate(self);
            self.moved.truncate(before);
        }
        fn scrollable(
            &mut self,
            _: Option<&Id>,
            _: Rectangle,
            _: Rectangle,
            by: Vector,
            _: &mut dyn Scrollable,
        ) {
            self.moved.push(by);
        }
        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            if text == self.label {
                let by = self.moved.iter().fold(Vector::ZERO, |a, b| a + *b);
                self.at = Some(bounds - by);
            }
        }
    }
    rustket_ui::probe::load_fonts();
    let size = Size::new(480.0, 400.0);
    for kind in PANELS {
        let mut l = live().await;
        encrypted(&mut l, "r1", true);
        encrypted(&mut l, "r1", false);
        let ws = &mut l.server().workspace;
        let mut r = ws.room("r1").unwrap().room.clone().unwrap();
        r.ro = Some(true);
        ws.apply_room(Change::Updated, r);
        open(&mut l, kind.clone()).await;
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(rustket_ui::theme::TEXT_BODY),
        ));
        let mut ui = UserInterface::build(l.app.view(), size, Cache::default(), &mut renderer);
        let start = std::time::Instant::now();
        let mut out = Vec::new();
        let redraw = |ms| {
            let at = start + std::time::Duration::from_millis(ms);
            iced::Event::Window(iced::window::Event::RedrawRequested(at))
        };
        let over = iced::Point::new(380.0, 260.0);
        let wheel = iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels {
                x: 0.0,
                y: -2_000.0,
            },
        });
        let _ = ui.update(
            &[redraw(0), wheel, redraw(1_000)],
            mouse::Cursor::Available(over),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut out,
        );
        let mut find = Find {
            label: "Search unencrypted".into(),
            ..Find::default()
        };
        ui.operate(&renderer, &mut find);
        let at = find.at.expect("the button").center();
        assert!(at.y < size.height, "{kind:?}: {at:?}");
        out.clear();
        let _ = ui.update(
            &[
                redraw(2_000),
                redraw(3_000),
                iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            mouse::Cursor::Available(at),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut out,
        );
        let agreed = out.iter().any(|m| format!("{m:?}").contains("Agree"));
        assert!(agreed, "{kind:?}: {out:?}");
    }
}
