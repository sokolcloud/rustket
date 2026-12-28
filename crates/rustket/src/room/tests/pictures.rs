//! Going from one picture to the next in the viewer of a room.

use iced::keyboard::key::Named;
use rocketchat::models::MessageAttachment;

use super::*;
use crate::room::render::{ImageRef, RenderMsg};
use crate::room::timeline::interact::Msg as ItemMsg;
use crate::room::timeline::pictures::Way;
use crate::room::timeline::{Message as Tl, ViewerMsg};

fn picture(id: &str, ms: i64) -> RcMessage {
    let mut m = from_bob(id, ms);
    m.attachments = Some(vec![MessageAttachment {
        kind: Some("file".into()),
        title: Some(format!("{id}.png")),
        title_link: Some(format!("/file-upload/{id}")),
        image_url: Some(format!("/thumb/{id}")),
        ..Default::default()
    }]);
    m
}

fn opened(id: &str) -> ViewerMsg {
    ViewerMsg::Render(RenderMsg::OpenImage(ImageRef {
        mid: id.into(),
        url: format!("http://chat.test/file-upload/{id}"),
        preview: format!("http://chat.test/thumb/{id}"),
        title: format!("{id}.png"),
        mime: None,
    }))
}

fn view(m: ViewerMsg) -> Tl {
    Tl::Item(ItemMsg::View(m))
}

/// A room with a page of `messages`; more pages before it.
fn room(ws: &mut Workspace, prefs: &UiPrefs, messages: Vec<RcMessage>) -> RoomView {
    in_room(ws, prefs, |ctx| {
        let (mut rv, _) = RoomView::open(ctx);
        first_page(&mut rv, ctx, messages);
        changed(&mut rv, ctx);
        rv
    })
}

fn changed(rv: &mut RoomView, ctx: &mut UpdateCtx<'_>) {
    let ch = ctx.workspace.take_changes();
    let _ = rv.on_changes(&ch, ctx);
}

/// All that is written in the room view.
fn texts(rv: &RoomView, ws: &Workspace, prefs: &UiPrefs) -> String {
    rust_i18n::set_locale("en");
    let sid = ServerId("s".into());
    let url = ServerUrl::parse("http://chat.test").unwrap();
    let images = Images::new(None);
    let vctx = view_ctx(ws, &sid, &url, &images, prefs);
    let Some((_, overlay, _)) = rv.timeline.overlay(&vctx) else {
        return String::new();
    };
    crate::tree_probe::texts(overlay).join("|")
}

/// A page's worth (50) of messages, pictures among them.
fn page(from: i64, pictures: &[(&str, i64)]) -> Vec<RcMessage> {
    let text = |i: i64| from_bob(&format!("t{}", from + i), from + i);
    let mut all: Vec<_> = (0..50 - pictures.len() as i64).map(text).collect();
    all.extend(pictures.iter().map(|(id, ts)| picture(id, *ts)));
    all
}

/// Left at the oldest picture asks for one page; its newest picture is shown
/// once it is there. A picture that arrives or goes makes no jump.
#[tokio::test]
async fn the_viewer_goes_along_the_room() {
    let mut ws = workspace();
    let prefs = UiPrefs::default();
    let mut rv = room(
        &mut ws,
        &prefs,
        page(5_000_000, &[("p1", 5_100_000), ("p2", 5_200_000)]),
    );
    let asks = |a: &Action<Tl>| {
        let older = |e: &&Effect| matches!(e, Effect::LoadOlder);
        a.effects.iter().filter(older).count()
    };
    in_room(&mut ws, &prefs, |ctx| {
        let a = rv.timeline.update(view(opened("p1")), ctx);
        assert_eq!(asks(&a), 0);
        let a = rv.timeline.update(view(ViewerMsg::Go(Way::Older)), ctx);
        assert_eq!(asks(&a), 1);
    });
    let (c, t) = ws.begin_load_older_ticket("R1").unwrap();
    in_room(&mut ws, &prefs, |ctx| {
        changed(&mut rv, ctx);
        let a = rv.timeline.update(view(ViewerMsg::Go(Way::Older)), ctx);
        assert_eq!(asks(&a), 0, "it is on its way");
    });
    let seen = texts(&rv, &ws, &prefs);
    assert!(
        seen.contains("p1.png") && seen.contains("Loading older"),
        "{seen}"
    );
    in_room(&mut ws, &prefs, |ctx| {
        let older = vec![picture("o1", 1_000_000), picture("o2", 2_000_000)];
        let _ = rv.update(Message::HistoryPage(c, t, Ok(older)), ctx);
        changed(&mut rv, ctx);
    });
    // There may be more pages: the whole number is not known.
    let seen = texts(&rv, &ws, &prefs);
    assert!(seen.contains("o2.png") && !seen.contains(" of "), "{seen}");

    in_room(&mut ws, &prefs, |ctx| {
        ctx.workspace.apply_message(picture("new", 9_000_000));
        ctx.workspace.apply_message_deleted("R1", "o1");
        changed(&mut rv, ctx);
    });
    let seen = texts(&rv, &ws, &prefs);
    assert!(seen.contains("o2.png"), "{seen}");
    in_room(&mut ws, &prefs, |ctx| {
        ctx.workspace.apply_message_deleted("R1", "o2");
        changed(&mut rv, ctx);
    });
    let seen = texts(&rv, &ws, &prefs);
    assert!(seen.contains("no longer here"), "{seen}");
    in_room(&mut ws, &prefs, |ctx| {
        let _ = rv.timeline.update(view(ViewerMsg::Go(Way::Newer)), ctx);
    });
    assert!(texts(&rv, &ws, &prefs).contains("p1.png"));
}

/// Pictures of an ignored author are passed, and count once their row is
/// opened.
#[tokio::test]
async fn an_ignored_author_is_passed() {
    let mut ws = workspace();
    let prefs = UiPrefs::default();
    let mut other = picture("hidden", 2_000_000);
    other.u.id = "eve".into();
    let messages = vec![picture("a", 1_000_000), other, picture("c", 3_000_000)];
    let mut sub = ws.subscription("R1").unwrap().clone();
    sub.ignored = Some(vec!["eve".into()]);
    ws.apply_subscription(rustket_core::Change::Updated, sub);
    let mut rv = room(&mut ws, &prefs, messages);
    let step = |rv: &mut RoomView, ws: &mut Workspace| {
        in_room(ws, &prefs, |ctx| {
            let _ = rv.timeline.update(view(opened("a")), ctx);
            let _ = rv.timeline.update(view(ViewerMsg::Go(Way::Newer)), ctx);
        });
        texts(rv, ws, &prefs)
    };
    let seen = step(&mut rv, &mut ws);
    assert!(seen.contains("c.png"), "{seen}");
    in_room(&mut ws, &prefs, |ctx| {
        let reveal = RenderMsg::ToggleCollapsed("hidden".into(), timeline::list::IGNORED_REVEAL);
        let _ = rv.timeline.update(view(ViewerMsg::Render(reveal)), ctx);
    });
    let seen = step(&mut rv, &mut ws);
    assert!(seen.contains("hidden.png"), "{seen}");
}

/// The arrow keys go on, from fit size; Escape closes. Which key is older
/// does not depend on anything.
#[tokio::test]
async fn keys_of_the_viewer() {
    let mut ws = workspace();
    let prefs = UiPrefs::default();
    let pictures = ["a", "b", "c"].iter().zip(1..);
    let messages = pictures.map(|(id, n)| picture(id, n * 1_000_000)).collect();
    let mut rv = room(&mut ws, &prefs, messages);
    let mut s = Screen::new();
    let mut press_and_see = |rv: &mut RoomView, ws: &mut Workspace, key: Named| {
        let ms = s.send(rv, ws, &prefs, &[press(key)]);
        apply(rv, ws, &prefs, ms);
        texts(rv, ws, &prefs)
    };
    in_room(&mut ws, &prefs, |ctx| {
        let _ = rv.timeline.update(view(opened("b")), ctx);
        let _ = rv.timeline.update(view(ViewerMsg::ToggleZoom), ctx);
    });
    let zoomed = |rv: &RoomView| rv.timeline.viewer_zoomed();
    assert!(zoomed(&rv));
    assert!(press_and_see(&mut rv, &mut ws, Named::ArrowLeft).contains("a.png"));
    assert!(!zoomed(&rv));
    for want in ["b.png", "c.png", "c.png"] {
        let seen = press_and_see(&mut rv, &mut ws, Named::ArrowRight);
        assert!(seen.contains(want), "{seen}");
    }
    assert_eq!(press_and_see(&mut rv, &mut ws, Named::Escape), "");
}

/// Closed, the message of the picture last seen is looked for, and gone to
/// only when it is not on the screen.
#[tokio::test]
async fn back_to_the_message_last_seen() {
    let mut ws = workspace();
    let prefs = UiPrefs::default();
    let mut rv = room(
        &mut ws,
        &prefs,
        page(5_000_000, &[("far", 4_000_000), ("near", 6_000_000)]),
    );
    let mut s = Screen::new();
    let mut close = |rv: &mut RoomView, ws: &mut Workspace, from: &str, way: Option<Way>| {
        in_room(ws, &prefs, |ctx| {
            let _ = rv.timeline.update(view(opened(from)), ctx);
            if let Some(way) = way {
                let _ = rv.timeline.update(view(ViewerMsg::Go(way)), ctx);
            }
            let _ = rv.timeline.update(view(ViewerMsg::CloseImage), ctx);
        });
        let (scroll, row) = rv.timeline.returning_row()?;
        // Two frames, as the row gets its id and the list its place.
        let _ = s.send(rv, ws, &prefs, &[]);
        let mut look = timeline::list::look_for(scroll, row);
        s.operate(
            rv,
            ws,
            &prefs,
            &mut iced::advanced::widget::operation::black_box(&mut look),
        );
        use iced::advanced::widget::operation::{Operation as _, Outcome};
        let Outcome::Some(on) = look.finish() else {
            panic!("no answer");
        };
        Some(on)
    };
    assert_eq!(close(&mut rv, &mut ws, "far", None), None, "gone nowhere");
    let on = close(&mut rv, &mut ws, "far", Some(Way::Newer));
    assert_eq!(on, Some(true), "at the bottom");
    in_room(&mut ws, &prefs, |ctx| {
        let _ = rv.timeline.update(Tl::Looked("near".into(), true), ctx);
    });
    assert_eq!(rv.timeline.selected(), None);
    let on = close(&mut rv, &mut ws, "near", Some(Way::Older));
    assert_eq!(on, Some(false), "at the top of a long page");
    in_room(&mut ws, &prefs, |ctx| {
        let _ = rv.timeline.update(Tl::Looked("far".into(), false), ctx);
    });
    assert_eq!(rv.timeline.selected(), Some("far"));
}

/// One frame of the room's view, and what the app does with what it tells.
fn frame(s: &mut Screen, rv: &mut RoomView, ws: &mut Workspace, prefs: &UiPrefs) {
    use iced::window::Event::RedrawRequested;
    let redraw = iced::Event::Window(RedrawRequested(std::time::Instant::now()));
    let ms = s.send(rv, ws, prefs, &[redraw]);
    apply(rv, ws, prefs, ms);
    in_room(ws, prefs, |ctx| after_update(rv, ctx));
}

/// A room at its bottom, all of it read; with `viewer` the person looks at an
/// older picture when bob's next message comes. Whether a read mark went out,
/// and the words of the view once the viewer is closed.
fn arrives_while_looking(viewer: bool) -> (bool, String) {
    let mut ws = workspace();
    let prefs = UiPrefs::default();
    let messages = page(5_000_000, &[("far", 4_000_000), ("near", 6_000_000)]);
    let mut rv = room(&mut ws, &prefs, messages);
    let server_says = |ws: &mut Workspace, ls: i64, unread: u64| {
        let mut sub = ws.subscription("R1").unwrap().clone();
        sub.ls = RcDate::from_millis(ls);
        (sub.unread, sub.alert) = (unread, unread > 0);
        ws.apply_subscription(rustket_core::Change::Updated, sub);
    };
    server_says(&mut ws, 6_000_000, 0);
    let mut s = Screen::new();
    for _ in 0..3 {
        frame(&mut s, &mut rv, &mut ws, &prefs);
    }
    if rv.marking_read {
        let done = vec![Message::MarkedRead(Ok(()))];
        apply(&mut rv, &mut ws, &prefs, done);
    }
    assert!(!rv.marking_read && !rv.wants_auto_read(&ws) && rv.timeline.at_bottom());
    if viewer {
        in_room(&mut ws, &prefs, |ctx| {
            let _ = rv.timeline.update(view(opened("near")), ctx);
            let _ = rv.timeline.update(view(ViewerMsg::Go(Way::Older)), ctx);
        });
        assert!(texts(&rv, &ws, &prefs).contains("far.png"));
        frame(&mut s, &mut rv, &mut ws, &prefs);
    }

    server_says(&mut ws, 6_000_000, 1);
    ws.apply_message(from_bob("news", 7_000_000));
    for _ in 0..3 {
        frame(&mut s, &mut rv, &mut ws, &prefs);
    }
    let marked = rv.marking_read;

    if viewer {
        in_room(&mut ws, &prefs, |ctx| {
            let _ = rv.timeline.update(view(ViewerMsg::CloseImage), ctx);
        });
        assert!(rv.timeline.returning_row().is_some());
        in_room(&mut ws, &prefs, |ctx| {
            let _ = rv.timeline.update(Tl::Looked("far".into(), false), ctx);
        });
    }
    if marked {
        // The server took the mark.
        server_says(&mut ws, 7_000_001, 0);
        let done = vec![Message::MarkedRead(Ok(()))];
        apply(&mut rv, &mut ws, &prefs, done);
    }
    for _ in 0..2 {
        frame(&mut s, &mut rv, &mut ws, &prefs);
    }
    rust_i18n::set_locale("en");
    let (sid, images) = (ServerId("s".into()), Images::new(None));
    let url = ServerUrl::parse("http://chat.test").unwrap();
    let vctx = view_ctx(&ws, &sid, &url, &images, &prefs);
    let all = crate::tree_probe::texts(rv.view(&vctx));
    let signs = ["latest", "new message", "unread"];
    let said = all.into_iter().filter(|t| {
        let t = t.to_lowercase();
        signs.iter().any(|s| t.contains(s))
    });
    (marked, said.collect::<Vec<_>>().join("|"))
}

/// What comes while a picture covers the room was not seen: it is not marked
/// as read, and the room says so once the viewer is closed.
#[tokio::test]
async fn nothing_is_read_behind_the_viewer() {
    let (marked, _) = arrives_while_looking(false);
    assert!(marked, "control: read when it is on screen");
    let (marked, said) = arrives_while_looking(true);
    assert!(
        !marked,
        "read behind the viewer; the room then says: {said:?}"
    );
    assert!(said.contains("New messages: 1"), "{said:?}");
}

fn no_replies() -> rocketchat::models::Paginated<RcMessage> {
    rocketchat::models::Paginated {
        raw_len: 0,
        count: 0,
        items: Vec::new(),
        offset: 0,
        total: 0,
        refused: 0,
        dropped: 0,
    }
}

/// The answer to the look for the closed picture's row never comes, in the room
/// or its thread: the room is read all the same.
#[tokio::test]
async fn a_look_without_an_answer_ends() {
    use crate::room::panel::{BodyMsg, thread::Msg as InThread};
    for thread in [false, true] {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let messages = page(5_000_000, &[("far", 4_000_000), ("near", 6_000_000)]);
        let mut rv = room(&mut ws, &prefs, messages);
        rv.panel.open(panel::Kind::Thread("far".into()));
        let g = rv.panel.generation();
        let activate = Message::Panel(panel::Message::Activate(g));
        apply(&mut rv, &mut ws, &prefs, vec![activate]);
        let _ = ws.begin_load_thread_ticket("far");
        ws.finish_load_thread("far", Ok(no_replies()));
        let mut reply = picture("reply", 6_500_000);
        reply.tmid = Some("far".into());
        ws.apply_message(reply);
        let mut s = Screen::new();
        frame(&mut s, &mut rv, &mut ws, &prefs);
        assert!(rv.is_visible());
        let from = if thread { "reply" } else { "near" };
        let steps = [
            opened(from),
            ViewerMsg::Go(Way::Older),
            ViewerMsg::CloseImage,
        ];
        in_room(&mut ws, &prefs, |ctx| {
            for m in steps {
                let _ = if thread {
                    let m = InThread::Item(ItemMsg::View(m));
                    let m = panel::Message::Body(g, BodyMsg::Thread(m));
                    rv.update(Message::Panel(m), ctx).task
                } else {
                    rv.update(Message::Timeline(view(m)), ctx).task
                };
            }
        });
        let returning = |rv: &mut RoomView, until: std::time::Instant| {
            let r = match thread {
                true => rv.panel.thread_returning(),
                false => &mut rv.timeline.returning,
            };
            r.as_mut().expect("a row is looked for").until = until;
        };
        let now = std::time::Instant::now();
        returning(&mut rv, now + std::time::Duration::from_secs(3600));
        in_room(&mut ws, &prefs, |ctx| after_update(&mut rv, ctx));
        assert!(rv.is_on_screen() && !rv.is_visible(), "thread: {thread}");
        returning(&mut rv, now);
        in_room(&mut ws, &prefs, |ctx| after_update(&mut rv, ctx));
        assert!(rv.is_visible(), "thread: {thread}");
    }
}

/// The open thread under a cover of the room, whichever it is: a reply is not
/// read, nor is the room, and both are once the cover goes.
#[tokio::test]
async fn nothing_is_read_under_a_cover_of_the_room() {
    use crate::e2e::room::{Dialog, Msg as E2e};
    use crate::room::panel::{BodyMsg, thread::Msg as InThread};
    let in_thread = |g: u64, m: ViewerMsg| {
        let m = InThread::Item(ItemMsg::View(m));
        Message::Panel(panel::Message::Body(g, BodyMsg::Thread(m)))
    };
    let covers = |g: u64| {
        [
            (
                "the room's viewer",
                Message::Timeline(view(opened("near"))),
                Message::Timeline(view(ViewerMsg::CloseImage)),
            ),
            (
                "the thread's viewer",
                in_thread(g, opened("P")),
                in_thread(g, ViewerMsg::CloseImage),
            ),
            (
                "the header's dialog",
                Message::Header(header::Message::E2e(E2e::Open(Dialog::Enable))),
                Message::Header(header::Message::E2e(E2e::Cancel)),
            ),
        ]
    };
    for case in 0..3 {
        let mut ws = workspace();
        let prefs = UiPrefs::default();
        let messages = vec![picture("P", 4_000_000), picture("near", 6_000_000)];
        let mut rv = room(&mut ws, &prefs, messages);
        rv.panel.open(panel::Kind::Thread("P".into()));
        let g = rv.panel.generation();
        let (what, open, close) = covers(g).into_iter().nth(case).unwrap();
        let activate = Message::Panel(panel::Message::Activate(g));
        apply(&mut rv, &mut ws, &prefs, vec![activate]);
        let _ = ws.begin_load_thread_ticket("P");
        let none = no_replies();
        ws.finish_load_thread("P", Ok(none));
        let unread = |ws: &mut Workspace, ls: i64, unread: u64, thread: bool| {
            let mut sub = ws.subscription("R1").unwrap().clone();
            sub.ls = RcDate::from_millis(ls);
            (sub.unread, sub.alert) = (unread, unread > 0);
            sub.tunread = thread.then(|| vec!["P".into()]);
            ws.apply_subscription(rustket_core::Change::Updated, sub);
        };
        unread(&mut ws, 6_000_000, 0, false);
        let mut s = Screen::new();
        for _ in 0..3 {
            frame(&mut s, &mut rv, &mut ws, &prefs);
        }
        let done = vec![Message::MarkedRead(Ok(()))];
        apply(&mut rv, &mut ws, &prefs, done);
        apply(&mut rv, &mut ws, &prefs, vec![open]);
        frame(&mut s, &mut rv, &mut ws, &prefs);
        assert!(rv.is_on_screen() && !rv.is_visible(), "{what}");

        unread(&mut ws, 6_000_000, 1, true);
        ws.apply_message(from_bob("news", 7_000_000));
        let mut reply = from_bob("reply", 7_000_001);
        reply.tmid = Some("P".into());
        ws.apply_message(reply);
        for _ in 0..3 {
            frame(&mut s, &mut rv, &mut ws, &prefs);
        }
        assert!(!rv.marking_read, "{what}: the room");
        assert_eq!(rv.marked().1, None, "{what}: the thread");

        apply(&mut rv, &mut ws, &prefs, vec![close]);
        for _ in 0..3 {
            frame(&mut s, &mut rv, &mut ws, &prefs);
        }
        assert!(rv.is_visible() && rv.marking_read, "{what}: the room after");
        assert_eq!(rv.marked().1, Some(7_000_001), "{what}: the thread after");
    }
}
