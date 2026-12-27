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
