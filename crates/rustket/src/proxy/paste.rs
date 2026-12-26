//! A field that takes a list from the clipboard: a text field drops line ends and tabs, which
//! would join the names between them.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, clipboard, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector, mouse};

/// `content`, for which line ends and tabs in the clipboard are commas.
pub fn list_paste<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Element::new(ListPaste {
        content: content.into(),
    })
}

/// Stands where whole lines that were pasted begin and end, until [`tidy`]: of private use, so
/// the field takes it and nobody types it.
const EDGE: char = '\u{e000}';

/// `text` on one line, commas in place of line ends and tabs, and an [`EDGE`] on both sides when
/// it has one of these at its own edge.
pub(super) fn one_line(text: &str) -> String {
    let ends = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if !text.contains(ends) {
        return text.to_owned();
    }
    let blank = |c: char| c.is_whitespace() || ends(c);
    let lines = text.trim_matches(blank);
    let at_edge = |edge: &str| edge.contains(ends);
    let start = text.len() - text.trim_start_matches(blank).len();
    if lines.is_empty() || at_edge(&text[..start]) || at_edge(&text[start + lines.len()..]) {
        return format!("{EDGE}{}{EDGE}", joined(lines, ends));
    }
    joined(text, ends)
}

/// The value of the field after a paste: a comma for each [`EDGE`] that touches another entry.
pub(super) fn tidy(text: String) -> String {
    if !text.contains(EDGE) {
        return text;
    }
    let separates = |c: char| c.is_whitespace() || matches!(c, ',' | ';' | '，' | '、' | '；');
    let mut out = String::with_capacity(text.len());
    for part in text.split(EDGE).filter(|part| !part.is_empty()) {
        if !out.is_empty() && !out.ends_with(separates) && !part.starts_with(separates) {
            out.push_str(", ");
        }
        out.push_str(part);
    }
    out
}

fn joined(text: &str, ends: impl Fn(char) -> bool + Copy) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split(ends).filter(|part| !part.trim().is_empty()) {
        if !out.is_empty() {
            out.push_str(if out.trim_end().ends_with([',', ';']) {
                " "
            } else {
                ", "
            });
        }
        out.push_str(part);
    }
    out
}

struct Lists<'a>(&'a mut dyn Clipboard);

impl Clipboard for Lists<'_> {
    fn read(&self, kind: clipboard::Kind) -> Option<String> {
        self.0.read(kind).map(|text| one_line(&text))
    }

    fn write(&mut self, kind: clipboard::Kind, contents: String) {
        self.0.write(kind, contents);
    }
}

struct ListPaste<'a, M> {
    content: Element<'a, M>,
}

impl<M> Widget<M, Theme, iced::Renderer> for ListPaste<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            &mut Lists(clipboard),
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
