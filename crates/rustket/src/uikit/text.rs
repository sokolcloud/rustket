//! Text objects (docs/uikit.md §2.1): `plain_text` is literal (the `emoji`
//! flag is ignored, like the web), `mrkdwn` is parsed client side and drawn
//! by the shared message renderer; `i18n` keys resolve in the app's bundle.

use std::rc::Rc;

use iced::Element;
use iced::widget::{space, text};
use rocketchat::models::md::Block;
use rocketchat::uikit::TextObject;
use rustket_ui::style;
use rustket_ui::theme::{TEXT_BODY, TEXT_CAPTION};
use rustket_ui::widget::sanitize_bidi;

use super::render::Env;
use super::{UiKitMsg, mrkdwn};
use crate::room::render;
use crate::room::render::fold::BLOCK_COST;

/// Most characters handed to a widget that shows one line and ends it with
/// "…" ([`rustket_ui::widget::ellipsis`] shapes 256 graphemes of them).
const LINE_CHARS: usize = 512;

/// The start of `s` a one-line widget can show.
pub fn clip(s: &str) -> &str {
    render::char_prefix(s, LINE_CHARS)
}

/// `s` as one line of at most `max` characters, "…" after what was cut.
pub fn one_line(s: &str, max: usize) -> String {
    let clipped = clip(s);
    let line = sanitize_bidi(clipped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let start = render::char_prefix(&line, max);
    if start.len() < line.len() || clipped.len() < s.len() {
        return format!("{start}…");
    }
    line
}

/// The string of `t` after i18n (`app_id`: the namespace when `t` names none).
pub fn string(env: &Env<'_>, t: &TextObject, app_id: Option<&str>) -> String {
    env.rc
        .workspace
        .uikit()
        .translations()
        .text(t, app_id.or(env.app_id.as_deref()), &env.lang)
}

/// A label (buttons, fields): markup is not parsed.
pub fn label(env: &Env<'_>, t: &TextObject, app_id: Option<&str>) -> String {
    sanitize_bidi(env.take(&string(env, t, app_id))).into_owned()
}

/// Like [`label`] where one line of it is shown (placeholders, captions).
pub fn line(env: &Env<'_>, t: &TextObject, app_id: Option<&str>) -> String {
    sanitize_bidi(env.take(clip(&string(env, t, app_id)))).into_owned()
}

/// The [`one_line`] of a title.
pub fn title(env: &Env<'_>, t: &TextObject, app_id: Option<&str>, max: usize) -> String {
    let s = string(env, t, app_id);
    env.take(clip(&s));
    one_line(&s, max)
}

/// The label of an option in an open list or menu, which lies over the
/// message and takes nothing from its budget.
pub fn option(env: &Env<'_>, t: &TextObject) -> String {
    sanitize_bidi(clip(&string(env, t, None))).into_owned()
}

/// `s` parsed as far as the budget can show it. The renderer cuts what does
/// not fit, not the source: half a link's source would lead elsewhere.
fn parsed(env: &Env<'_>, s: &str) -> Rc<Vec<Block>> {
    let max = match env.left() {
        usize::MAX => mrkdwn::MAX_LEN,
        left => left.max(mrkdwn::MAX_LEN),
    };
    let (root, whole) = mrkdwn::parse_upto(s, max);
    if !whole {
        env.mark_cut();
    }
    root
}

/// Renders `t` as body text. In a message a text costs [`BLOCK_COST`] and its
/// characters, a `mrkdwn` one that for each of its blocks.
pub fn body(env: &Env<'_>, t: &TextObject, app_id: Option<&str>) -> Element<'static, UiKitMsg> {
    if env.is_cut() {
        return space().into();
    }
    let s = string(env, t, app_id);
    if t.is_mrkdwn() {
        let root = parsed(env, &s);
        if root.is_empty() && !env.charge(BLOCK_COST) {
            return space().into();
        }
        let (el, spent) = render::md_tree(&root, &env.surface.prefix(), &env.rc, env.left());
        env.spend(spent);
        el.map(|r| UiKitMsg::Render(Box::new(r)))
    } else {
        if !env.charge(BLOCK_COST) {
            return space().into();
        }
        text(sanitize_bidi(env.take(&s)).into_owned())
            .size(TEXT_BODY)
            .into()
    }
}

/// Renders `t` small in the hint colour (context blocks, captions).
pub fn small(env: &Env<'_>, t: &TextObject, app_id: Option<&str>) -> Element<'static, UiKitMsg> {
    let s = string(env, t, app_id);
    if !env.charge(BLOCK_COST) {
        return space().into();
    }
    if t.is_mrkdwn() {
        let (el, spent) = render::md_tree_sized(
            &parsed(env, &s),
            &env.surface.prefix(),
            &env.rc,
            TEXT_CAPTION,
            env.left(),
        );
        env.spend(spent);
        el.map(|r| UiKitMsg::Render(Box::new(r)))
    } else {
        text(sanitize_bidi(env.take(&s)).into_owned())
            .size(TEXT_CAPTION)
            .style(style::text_hint)
            .into()
    }
}
