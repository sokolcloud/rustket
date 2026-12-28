use rocketchat::models::MessageAttachment;

use super::*;
use crate::room::render::RenderMsg;

fn server() -> ServerUrl {
    ServerUrl::parse("http://chat.test").unwrap()
}

fn upload(name: &str) -> MessageAttachment {
    MessageAttachment {
        kind: Some("file".into()),
        title: Some(name.into()),
        title_link: Some(format!("/file-upload/{name}")),
        image_url: Some(format!("/thumb/{name}")),
        ..Default::default()
    }
}

fn with(id: &str, attachments: Vec<MessageAttachment>) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "r".into(),
        attachments: Some(attachments),
        ..Default::default()
    }
}

fn names(row: &[Picture]) -> Vec<&str> {
    row.iter().map(|p| p.image.title.as_str()).collect()
}

/// Several of one message in their order; no video, file, removed file, quote
/// or system message, nothing collapsed until it is opened.
#[test]
fn what_is_in_the_row() {
    let quote = MessageAttachment {
        message_link: Some("http://chat.test/channel/general?msg=x".into()),
        attachments: Some(vec![upload("quoted")]),
        ..Default::default()
    };
    let video = MessageAttachment {
        kind: Some("file".into()),
        video_url: Some("/v.mp4".into()),
        ..Default::default()
    };
    let file = MessageAttachment {
        kind: Some("file".into()),
        title_link: Some("/f.pdf".into()),
        ..Default::default()
    };
    let removed = MessageAttachment {
        kind: Some("removed-file".into()),
        ..upload("removed")
    };
    let card = MessageAttachment {
        title: Some("Card".into()),
        attachments: Some(vec![upload("in-card")]),
        ..Default::default()
    };
    let folded = MessageAttachment {
        collapsed: Some(true),
        ..upload("folded")
    };
    let mut notice = with("pinned", vec![upload("notice")]);
    notice.t = Some("message_pinned".into());
    let messages = [
        with(
            "a",
            vec![upload("one"), quote, video, upload("two"), upload("one")],
        ),
        notice,
        with("b", vec![file, removed, card, folded, upload("last")]),
        with("c", vec![upload("one")]),
    ];
    let row = |state: &RenderState| of_messages(&messages, &server(), state, |_| false);
    let mut state = RenderState::new();
    let shown = row(&state);
    assert_eq!(names(&shown), ["one", "two", "in-card", "last", "one"]);
    assert_eq!(shown[0].image.url, "http://chat.test/file-upload/one");
    assert_eq!(shown[0].image.preview, "http://chat.test/thumb/one");
    // The toggle counts as the drawn cards do: file, removed, card and the
    // picture inside it come first.
    assert!(state.handle(&RenderMsg::ToggleCollapsed("b".into(), 4)));
    assert_eq!(
        names(&row(&state)),
        ["one", "two", "in-card", "folded", "last", "one"]
    );
    let of_b = |m: &RcMessage| m.id == "b";
    let without = of_messages(&messages, &server(), &state, of_b);
    assert_eq!(names(&without), ["one", "two", "one"]);
}

/// Pictures by number: `n` of message `n`, sent at `n`.
fn row(of: impl IntoIterator<Item = i64>, older: Older) -> Row {
    let picture = |n: i64| Picture {
        image: ImageRef {
            mid: format!("m{n}"),
            url: format!("u{n}"),
            preview: String::new(),
            title: String::new(),
            mime: None,
        },
        size: None,
        ts: Some(n),
    };
    Row {
        pictures: of.into_iter().map(picture).collect(),
        older,
        gap: 0,
        from: None,
    }
}

fn walk(row_: Row, at: i64) -> Walk {
    let image = row([at], Older::Nothing).pictures.remove(0).image;
    Walk::new(row_, &image).unwrap()
}

fn shown(w: &Walk) -> i64 {
    w.shown().ts.unwrap()
}

#[test]
fn steps_and_the_place() {
    use Way::{Newer, Older as Back};
    let mut w = walk(row(1..=3, Older::Nothing), 2);
    assert_eq!(w.place(), Some((2, 3)));
    assert!(w.ahead().is_none() && !w.has_moved());
    assert_eq!(w.step(Newer), Step::Moved);
    assert_eq!((shown(&w), w.place()), (3, Some((3, 3))));
    assert_eq!(w.step(Newer), Step::Stays);
    assert!(!w.can(Newer) && w.can(Back));
    assert_eq!(w.step(Back), Step::Moved);
    assert_eq!(w.ahead().unwrap().ts, Some(1), "a step further that way");
    assert_eq!(w.neighbours().count(), 2);
    // The whole number is not known while there may be older ones.
    assert_eq!(walk(row(1..=3, Older::More), 2).place(), None);
    assert_eq!(walk(row([1], Older::Nothing), 1).place(), None);
    // Too large to be fetched unasked.
    let mut large = row(1..=3, Older::Nothing);
    large.pictures[2].size = Some(MAX_DOWNLOAD_BYTES + 1);
    let mut w = walk(large, 1);
    assert_eq!(w.step(Newer), Step::Moved);
    assert!(w.ahead().is_none());
}

/// One page for one step, which is made when the page is there.
#[test]
fn the_older_end_asks_for_a_page_once() {
    let mut w = walk(row(5..=6, Older::More), 5);
    assert_eq!(w.step(Way::Older), Step::Load);
    assert_eq!(w.follow(row(5..=6, Older::Loading)), Step::Stays);
    assert_eq!(w.older(), Some(Older::Loading));
    assert_eq!(w.step(Way::Older), Step::Stays, "it is on its way");
    assert_eq!(w.follow(row(3..=6, Older::More)), Step::Moved);
    assert_eq!(shown(&w), 4);

    // A page without a picture, and one that failed, leave it where it is.
    for older in [Older::More, Older::Failed] {
        let mut w = walk(row(5..=6, Older::More), 5);
        assert_eq!(w.step(Way::Older), Step::Load);
        assert_eq!(w.follow(row(5..=6, older)), Step::Stays);
        assert_eq!(w.follow(row(3..=6, Older::More)), Step::Stays);
        assert_eq!(shown(&w), 5);
        assert_eq!(w.step(Way::Older), Step::Moved);
    }

    // Gone the other way meanwhile.
    let mut w = walk(row(5..=6, Older::More), 5);
    assert_eq!(w.step(Way::Older), Step::Load);
    assert_eq!(w.step(Way::Newer), Step::Moved);
    assert_eq!(w.follow(row(3..=6, Older::More)), Step::Stays);
    assert_eq!(shown(&w), 6);
}

#[test]
fn changes_keep_the_shown_picture() {
    let mut w = walk(row([2, 4, 6], Older::Nothing), 4);
    assert_eq!(w.follow(row(1..=9, Older::Nothing)), Step::Stays);
    assert_eq!((shown(&w), w.place()), (4, Some((4, 9))));

    // Deleted: it says so, and both ways go on from its place.
    for (way, next) in [(Way::Older, 3), (Way::Newer, 5)] {
        let mut w = w.clone();
        w.follow(row([1, 2, 3, 5, 6], Older::Nothing));
        assert!(w.is_gone() && w.place().is_none());
        // One more, and one that comes.
        w.follow(row([1, 3, 5, 6, 7], Older::Nothing));
        assert!(w.is_gone());
        assert_eq!(w.step(way), Step::Moved);
        assert_eq!((shown(&w), w.is_gone()), (next, false));
    }
    let mut only = walk(row([1], Older::Nothing), 1);
    only.follow(row([], Older::Nothing));
    assert!(only.is_gone() && !only.can(Way::Older) && !only.can(Way::Newer));

    // Its page is no longer loaded: not deleted.
    let from = |ts| Row {
        from: Some(ts),
        ..row([8, 9], Older::More)
    };
    let mut away = w.clone();
    away.follow(from(8));
    assert!(!away.is_gone() && shown(&away) == 4);
    assert_eq!(away.step(Way::Newer), Step::Moved);
    assert_eq!(shown(&away), 8);
    w.follow(from(3));
    assert!(w.is_gone());
}

/// Deleted while the step to an older picture waits for its page: the step is
/// made when the page is there.
#[test]
fn a_waiting_step_is_made_from_a_deleted_picture() {
    let mut w = walk(row(5..=6, Older::More), 5);
    assert_eq!(w.step(Way::Older), Step::Load);
    w.follow(row([6], Older::Loading));
    assert_eq!(w.leave(), Some(Step::Stays));
    assert_eq!(shown(&w), 5);
    let mut empty = w.clone();
    assert_eq!(w.follow(row([3, 4, 6], Older::More)), Step::Moved);
    assert_eq!(shown(&w), 4);
    // A page without a picture: the newer one is left.
    assert_eq!(empty.follow(row([6], Older::More)), Step::Stays);
    assert_eq!(empty.leave(), Some(Step::Moved));
    assert_eq!(shown(&empty), 6);
}

/// Without another picture one page is asked for, then the person goes on.
#[test]
fn a_deleted_picture_asks_for_one_page() {
    let mut w = walk(row([5], Older::More), 5);
    w.follow(row([], Older::More));
    assert_eq!(w.leave(), Some(Step::Load));
    w.follow(row([], Older::Loading));
    assert_eq!(w.leave(), Some(Step::Stays));
    w.follow(row([], Older::More));
    for _ in 0..3 {
        assert_eq!(w.leave(), Some(Step::Stays));
    }
    assert!(w.is_gone() && w.can(Way::Older));
    assert_eq!(w.step(Way::Older), Step::Load);
    let mut last = w.clone();
    w.follow(row([3, 4], Older::More));
    assert_eq!(shown(&w), 4, "the one next to it");
    // The next one deleted asks again.
    w.follow(row([], Older::More));
    assert_eq!(w.leave(), Some(Step::Load));
    last.follow(row([], Older::Nothing));
    assert_eq!(last.leave(), None);
}

/// In a thread older replies come in after the parent's pictures.
#[test]
fn a_page_of_a_thread_comes_after_its_parent() {
    let of = |n: &[i64], older| Row {
        gap: 1,
        ..row(n.iter().copied(), older)
    };
    let mut w = walk(of(&[1, 7, 8], Older::More), 7);
    assert_eq!(w.step(Way::Older), Step::Load);
    w.follow(of(&[1, 7, 8], Older::Loading));
    assert_eq!(w.follow(of(&[1, 6, 7, 8], Older::Nothing)), Step::Moved);
    assert_eq!(shown(&w), 6);
    assert_eq!(w.step(Way::Older), Step::Moved);
    assert_eq!((shown(&w), w.step(Way::Older)), (1, Step::Stays));
}

/// Newest first in the list, oldest first in the row.
#[test]
fn the_row_of_a_files_list() {
    let file = |id: &str, group: &str| FileItem {
        id: id.into(),
        name: id.into(),
        type_group: Some(group.into()),
        path: Some(format!("/file-upload/{id}")),
        ..Default::default()
    };
    let list = [file("c", "image"), file("v", "video"), file("a", "image")];
    assert_eq!(names(&of_files(&list, &server())), ["a", "c"]);
}

/// The parent's pictures stand first, and the replies still to load come after
/// them.
#[test]
fn the_row_of_a_thread() {
    let mut ws = Workspace::new();
    ws.open_thread("r", "p");
    let reply = RcMessage {
        tmid: Some("p".into()),
        ts: rocketchat::RcDate::from_millis(5),
        ..with("a", vec![upload("reply")])
    };
    let parent = with("p", vec![upload("one"), upload("two")]);
    ws.seed_cached_messages("r", Some("p"), Some(parent), vec![reply]);
    let row = of_source(
        &ws,
        "r",
        &Source::Thread("p".into()),
        &server(),
        &RenderState::default(),
        &Default::default(),
        &CollapseCache::default(),
    )
    .unwrap();
    assert_eq!(names(&row.pictures), ["one", "two", "reply"]);
    assert_eq!((row.gap, row.older), (2, Older::More));
}

/// A step that waits for a page is not made under a picture the person has
/// begun to zoom or to move.
#[test]
fn a_waiting_step_is_forgotten() {
    let mut w = walk(row(5..=6, Older::More), 5);
    assert_eq!(w.step(Way::Older), Step::Load);
    w.follow(row(5..=6, Older::Loading));
    assert!(w.waits());
    w.stay();
    assert_eq!(w.follow(row(3..=6, Older::More)), Step::Stays);
    assert_eq!(shown(&w), 5);
    assert_eq!(w.step(Way::Older), Step::Moved);
}

/// The work grows with the pictures, not with their square: long addresses that
/// differ only at their end. (Compared pairwise either part took far longer than
/// the bound in a debug build; now the whole test takes about 2 s.)
#[test]
fn many_pictures_with_long_addresses() {
    let long = "a".repeat(7_900);
    let of = |id: usize, n: usize| {
        let files = (0..n).map(|k| upload(&format!("{long}{id}-{k}")));
        with(&format!("m{id}"), files.collect())
    };
    let bound = std::time::Duration::from_secs(8);

    let one = [of(0, 8_192)];
    let started = std::time::Instant::now();
    let row = of_messages(&one, &server(), &RenderState::new(), |_| false);
    assert!(started.elapsed() < bound, "{:?}", started.elapsed());
    assert_eq!(row.len(), 8_192);

    let page = |from: usize| {
        let messages: Vec<_> = (from..from + 50).map(|id| of(id, 128)).collect();
        Row {
            pictures: of_messages(&messages, &server(), &RenderState::new(), |_| false),
            older: Older::Nothing,
            gap: 0,
            from: None,
        }
    };
    // The whole row goes at once.
    let (old, new) = (page(0), page(50));
    let image = old.pictures[6_399].image.clone();
    let mut w = Walk::new(old, &image).unwrap();
    let started = std::time::Instant::now();
    w.follow(new);
    assert!(started.elapsed() < bound, "{:?}", started.elapsed());
    assert!(w.is_gone());
}
