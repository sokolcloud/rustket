//! The field for a text of several lines.

use iced::advanced::text::highlighter::PlainText;
use iced::widget::text_editor::{Content, TextEditor};

use crate::widget::text::Wrapping;

/// iced's `text_editor` that also breaks a word wider than the field: with
/// iced's own default such a word goes on out of sight, and the cursor with it.
pub fn multiline<Message>(content: &Content) -> TextEditor<'_, PlainText, Message> {
    TextEditor::new(content).wrapping(Wrapping::WordOrGlyph)
}
