use super::{KeyedColumn, keyed_list_keys};
use crate::widget::text;
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget, tree};
use iced::widget::{container, lazy, sensor, space};
use iced::{Element, Length, Rectangle, Size, Theme, mouse};
use std::cell::Cell;

type El = Element<'static, (), Theme, ()>;

const SENSOR: u64 = 0;

thread_local! {
    static BUILDS: Cell<usize> = const { Cell::new(0) };
}

/// A stateful leaf whose state remembers the key it was created for, like the
/// `show` flag of a row's context menu.
struct Probe(u64);
struct ProbeState(u64);

impl Widget<(), Theme, ()> for Probe {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &(), _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn draw(
        &self,
        _: &Tree,
        _: &mut (),
        _: &Theme,
        _: &renderer::Style,
        _: layout::Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ProbeState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ProbeState(self.0))
    }
}

fn column(rows: impl IntoIterator<Item = (u64, El)>) -> El {
    rows.into_iter()
        .fold(KeyedColumn::new(), |col, (key, el)| col.push(key, el))
        .into()
}

/// Key 0 is a sensor (the list's top trigger), other keys are lazy rows
/// holding a probe; every lazy build is counted.
fn rows(keys: &[u64]) -> El {
    column(keys.iter().map(|&k| {
        let el: El = if k == SENSOR {
            sensor(space().height(1)).key(k).into()
        } else {
            lazy(k, |k| -> El {
                BUILDS.with(|b| b.set(b.get() + 1));
                Element::new(Probe(*k))
            })
            .into()
        };
        (k, el)
    }))
}

/// Diffs `to` over the tree of `from`; returns the tree and the lazy builds.
fn step(from: &[u64], to: &[u64]) -> (Tree, usize) {
    let mut tree = Tree::new(rows(from).as_widget());
    let new = rows(to);
    BUILDS.with(|b| b.set(0));
    tree.diff(new.as_widget());
    (tree, BUILDS.with(Cell::get))
}

fn tags_match(tree: &Tree, fresh: &Tree) -> bool {
    tree.tag == fresh.tag
        && tree.children.len() == fresh.children.len()
        && tree
            .children
            .iter()
            .zip(&fresh.children)
            .all(|(a, b)| tags_match(a, b))
}

/// For every lazy row: the key its probe state was created for.
fn owners(tree: &Tree, keys: &[u64]) -> Vec<(u64, u64)> {
    keys.iter()
        .zip(&tree.children)
        .filter(|(k, _)| **k != SENSOR)
        .map(|(k, t)| (*k, t.children[0].state.downcast_ref::<ProbeState>().0))
        .collect()
}

type Case = (&'static str, &'static [u64], &'static [u64]);

const SHAPES: &[Case] = &[
    ("steady", &[0, 1, 2, 3], &[0, 1, 2, 3]),
    ("append", &[0, 1, 2, 3], &[0, 1, 2, 3, 4]),
    ("prepend", &[0, 3, 4], &[0, 1, 2, 3, 4]),
    ("slide", &[0, 1, 2, 3], &[0, 2, 3, 4]),
    ("remove middle", &[0, 1, 2, 3], &[0, 1, 3]),
    ("reorder", &[0, 1, 2, 3], &[0, 3, 1, 2]),
    ("first reply", &[7, 0], &[7, 0, 1]),
    ("new reply", &[7, 0, 1, 2], &[7, 0, 1, 2, 3]),
    ("thread switch, more", &[7, 0, 1], &[8, 0, 2, 3, 4]),
    ("thread switch, fewer", &[7, 0, 1, 2, 3], &[8, 0, 4, 5]),
];

#[test]
fn state_follows_key() {
    for (name, from, to) in SHAPES {
        let (tree, _) = step(from, to);
        assert_eq!(keyed_list_keys::<u64>(&tree), Some(*to), "{name}");
        let owners = owners(&tree, to);
        assert!(owners.iter().all(|(k, s)| k == s), "{name}: {owners:?}");
        assert!(
            tags_match(&tree, &Tree::new(rows(to).as_widget())),
            "{name}"
        );
    }
}

#[test]
fn only_new_rows_are_built() {
    let window: Vec<u64> = (1..=60).collect();
    let with_top = |keys: &[u64]| [&[SENSOR][..], keys].concat();
    let shift = |by: u64| -> Vec<u64> { window.iter().map(|k| k + by).collect() };

    let steady = step(&with_top(&window), &with_top(&window)).1;
    let append = step(&with_top(&window), &with_top(&(1..=61).collect::<Vec<_>>())).1;
    let slide = step(&with_top(&window), &with_top(&shift(1))).1;
    // An older page of 50 above the loaded rows.
    let older: Vec<u64> = (1..=110).collect();
    let prepend = step(&with_top(&shift(50)), &with_top(&older)).1;
    let reply = step(&[100, SENSOR, 1, 2, 3], &[100, SENSOR, 1, 2, 3, 4]).1;
    assert_eq!((steady, append, slide, prepend, reply), (0, 1, 1, 50, 1));
}

#[test]
fn widget_type_changes_under_one_key_rebuild_the_tree() {
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Lazy,
        Container,
        Sensor,
    }
    fn child(kind: Kind, n: u64) -> El {
        match kind {
            Kind::Lazy => lazy(n, |n| -> El { text(n.to_string()).into() }).into(),
            Kind::Container => container(text(n.to_string())).into(),
            Kind::Sensor => sensor(space().height(1)).key(n).into(),
        }
    }
    fn frame(rows: &[(u64, Kind)]) -> El {
        column(rows.iter().map(|&(k, kind)| (k, child(kind, k))))
    }
    let kinds = [Kind::Lazy, Kind::Container, Kind::Sensor];
    for a in kinds {
        for b in kinds {
            let from = frame(&[(0, Kind::Sensor), (1, a), (2, Kind::Lazy)]);
            let to = frame(&[(0, Kind::Sensor), (1, b), (2, Kind::Lazy)]);
            let mut tree = Tree::new(from.as_widget());
            tree.diff(to.as_widget());
            assert!(
                tags_match(&tree, &Tree::new(to.as_widget())),
                "{a:?} -> {b:?}"
            );
            // Diffing again must not touch foreign state.
            tree.diff(to.as_widget());
            tree.diff(from.as_widget());
            assert!(
                tags_match(&tree, &Tree::new(from.as_widget())),
                "{b:?} -> {a:?}"
            );
        }
    }
}

#[test]
fn duplicate_keys_match_in_order() {
    // Debug builds assert on duplicates outside these tests.
    for (from, to) in [
        (&[1u64, 1, 2][..], &[1u64, 1, 2, 3][..]),
        (&[1, 2, 3], &[2, 2, 2]),
        (&[2, 2], &[1]),
    ] {
        let (tree, _) = step(from, to);
        assert!(
            tags_match(&tree, &Tree::new(rows(to).as_widget())),
            "{from:?} -> {to:?}"
        );
        assert_eq!(tree.children.len(), to.len());
    }
    // Every row, repeated or not, still gets a tree of its own key.
    let (tree, _) = step(&[1, 1, 2, 3], &[3, 1, 1, 2]);
    assert!(owners(&tree, &[3, 1, 1, 2]).iter().all(|(k, s)| k == s));
}

#[test]
fn empty_lists() {
    let (tree, builds) = step(&[], &[1, 2]);
    assert_eq!((tree.children.len(), builds), (2, 2));
    let (tree, builds) = step(&[1, 2], &[]);
    assert_eq!((tree.children.len(), builds), (0, 0));
}

mod focus {
    use super::super::keyed_list;
    use crate::icon::Icon;
    use crate::widget::focus_ring::{focus_button, focused_button};
    use crate::widget::{icon_button_with, text};
    use iced::advanced::widget::Tree;
    use iced::widget::row;
    use iced::{Element, Theme};

    /// Keys from here on are no rows.
    const HEADING: u64 = 100;

    /// The buttons of a list's child, and whether they can be pressed.
    type Child = (u64, &'static [(Icon, bool)]);

    const TWO: &[(Icon, bool)] = &[(Icon::Check, true), (Icon::X, true)];

    fn list(children: &[Child], keep: bool) -> Element<'static, (), Theme, iced::Renderer> {
        let mut list = keyed_list();
        if keep {
            list = list.keep_focus(|key| *key < HEADING, &[Icon::Star, Icon::Bell]);
        }
        for (key, buttons) in children {
            let buttons = buttons
                .iter()
                .map(|(icon, on)| icon_button_with(*icon, on.then_some(()), "", false, 28.0));
            list = list.push(*key, row![text("words")].extend(buttons));
        }
        list.into()
    }

    fn glyph((key, icon): (u64, Icon)) -> (u64, char) {
        (key, icon.into())
    }

    /// The child with the focus and its button, once `from` became `to` with the
    /// focus on `at` before.
    fn after(
        from: &[Child],
        at: Option<(u64, Icon)>,
        to: &[Child],
        keep: bool,
    ) -> Option<(u64, char)> {
        let mut tree = Tree::new(list(from, keep).as_widget());
        if let Some((key, icon)) = at {
            let i = from.iter().take_while(|c| c.0 != key).count();
            assert!(focus_button(&mut tree.children[i], &[icon.into()]));
        }
        tree.diff(list(to, keep).as_widget());
        let mut focused = to
            .iter()
            .zip(&tree.children)
            .filter_map(|(c, tree)| Some((c.0, focused_button(tree)??)));
        let first = focused.next();
        assert_eq!(focused.next(), None, "one focus");
        first
    }

    #[test]
    fn a_row_that_leaves_hands_its_focus_on() {
        use Icon::{Bell, Check, X};
        const OFF: &[(Icon, bool)] = &[(Icon::Check, true), (Icon::X, false)];
        const TURNED: &[(Icon, bool)] = &[(Icon::Bell, true), (Icon::X, true)];
        const BELL: &[(Icon, bool)] = &[(Icon::Bell, true)];
        let three: &[Child] = &[(1, TWO), (2, TWO), (3, TWO)];
        type Case = (
            &'static str,
            &'static [Child],
            (u64, Icon),
            &'static [Child],
            Option<(u64, Icon)>,
        );
        let cases: &[Case] = &[
            (
                "the next",
                three,
                (2, X),
                &[(1, TWO), (3, TWO)],
                Some((3, X)),
            ),
            (
                "after the last",
                three,
                (3, X),
                &[(1, TWO), (2, TWO)],
                Some((2, X)),
            ),
            (
                "two at once",
                three,
                (1, Check),
                &[(3, TWO)],
                Some((3, Check)),
            ),
            (
                "one more on top",
                three,
                (2, X),
                &[(4, TWO), (1, TWO), (3, TWO)],
                Some((3, X)),
            ),
            (
                "the next moved",
                three,
                (2, X),
                &[(3, TWO), (1, TWO)],
                Some((3, X)),
            ),
            (
                "after the last shown",
                three,
                (3, X),
                &[(1, TWO), (2, TWO), (4, TWO)],
                Some((4, X)),
            ),
            (
                "at another place in the row",
                &[(1, TWO), (2, BELL)],
                (2, Bell),
                &[(1, TURNED)],
                Some((1, Bell)),
            ),
            (
                "no such button",
                &[(1, TWO), (2, BELL)],
                (1, X),
                &[(2, BELL)],
                Some((2, Bell)),
            ),
            (
                "it cannot be pressed, nor may another",
                &[(1, TWO), (2, OFF)],
                (1, X),
                &[(2, OFF)],
                None,
            ),
            (
                "it cannot be pressed: the next that can",
                &[(1, TWO), (2, OFF), (3, TWO)],
                (1, X),
                &[(2, OFF), (3, TWO)],
                Some((3, X)),
            ),
            (
                "a row without buttons",
                &[(1, TWO), (2, &[]), (3, TWO)],
                (1, X),
                &[(2, &[]), (3, TWO)],
                Some((3, X)),
            ),
            (
                "past a heading",
                &[(1, TWO), (HEADING, TWO), (2, TWO), (HEADING + 1, TWO)],
                (1, X),
                &[(HEADING, TWO), (2, TWO), (HEADING + 1, TWO)],
                Some((2, X)),
            ),
            (
                "not what follows the rows",
                &[(1, TWO), (2, TWO), (HEADING, TWO)],
                (2, X),
                &[(1, TWO), (HEADING, TWO)],
                Some((1, X)),
            ),
            ("another list", three, (2, X), &[(7, TWO), (8, TWO)], None),
            ("nothing left", three, (2, X), &[], None),
            (
                "a heading that leaves",
                &[(HEADING, TWO), (1, TWO)],
                (HEADING, X),
                &[(1, TWO)],
                None,
            ),
        ];
        for (name, from, at, to, want) in cases {
            assert_eq!(after(from, Some(*at), to, true), want.map(glyph), "{name}");
        }
    }

    #[test]
    fn a_focus_that_did_not_leave_stays() {
        use Icon::X;
        let three: &[Child] = &[(1, TWO), (2, TWO), (3, TWO)];
        let to: &[Child] = &[(3, TWO), (4, TWO), (1, TWO)];
        assert_eq!(
            after(three, Some((1, X)), to, true),
            Some(glyph((1, X))),
            "moved"
        );
        assert_eq!(after(three, None, to, true), None, "it is elsewhere");
        assert_eq!(after(three, Some((2, X)), to, false), None, "not asked for");
    }

    /// The focus after one of the buttons `from` became `to`.
    fn tools(from: &[Icon], at: Icon, to: &[Icon]) -> Option<char> {
        let bar = |icons: &[Icon]| {
            let button = |i: &Icon| {
                (
                    char::from(*i),
                    icon_button_with(*i, Some(()), "", false, 28.0),
                )
            };
            crate::widget::message_tools(icons.iter().map(button), &[Icon::Eye])
        };
        let mut tree = Tree::new(bar(from).as_widget());
        assert!(focus_button(&mut tree, &[at.into()]));
        tree.diff(bar(to).as_widget());
        focused_button(&tree).flatten()
    }

    /// The buttons of one row do different things: the focus stays on its button
    /// wherever that stands, and goes to a harmless one when it leaves.
    #[test]
    fn a_button_that_leaves_hands_the_focus_to_a_harmless_one() {
        use Icon::{Check, Eye, Star, X};
        assert_eq!(tools(&[Eye, X, Star], X, &[Eye, Star]), Some(Eye.into()));
        assert_eq!(
            tools(&[Eye, Star], Star, &[Eye, X, Star]),
            Some(Star.into())
        );
        assert_eq!(tools(&[X, Star], X, &[Check, Star]), None);
    }

    /// A button that is not to be pressed unawares gets no focus from its like.
    #[test]
    fn a_row_does_not_hand_on_what_cannot_be_undone() {
        use Icon::{Check, Star, X};
        const THREE: &[(Icon, bool)] = &[(Icon::Check, true), (Icon::Star, true), (Icon::X, true)];
        let list = |keys: &[u64], buttons: &'static [(Icon, bool)]| -> Element<'static, ()> {
            let mut list = keyed_list().keep_focus(|_| true, &[Star]).never_on(&[X]);
            for key in keys {
                let button =
                    |(icon, _): &(Icon, bool)| icon_button_with(*icon, Some(()), "", false, 28.0);
                list = list.push(*key, row(buttons.iter().map(button)));
            }
            list.into()
        };
        for (buttons, at, want) in [
            (THREE, X, Some(Star)),
            (THREE, Check, Some(Check)),
            (TWO, X, None),
        ] {
            let mut tree = Tree::new(list(&[1, 2], buttons).as_widget());
            assert!(focus_button(&mut tree.children[0], &[at.into()]));
            tree.diff(list(&[2], buttons).as_widget());
            assert_eq!(
                focused_button(&tree).flatten(),
                want.map(char::from),
                "{at:?}"
            );
        }
    }
}
