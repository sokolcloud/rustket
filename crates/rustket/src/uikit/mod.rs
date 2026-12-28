//! Apps-engine UIKit UI (docs/uikit.md §10.3): message blocks, modals,
//! contextual bars, banners, app action buttons and app slash commands.
//! Strings: `locales/uikit.yml` (`uikit.*`).
//!
//! The durable state lives in the workspace (`rustket_core::uikit::UiKitStore`:
//! triggers, open views and their values, banners, buttons, plus the
//! transient widget [`Scratch`]); [`controller`] turns [`UiKitMsg`]s into REST
//! calls and store updates, the app glue (`app/uikit.rs`) runs them.
//! Surfaces owned by other components only render through this module and
//! forward [`UiKitMsg`] as `Effect::UiKit`.

pub mod banner;
pub mod bar;
pub mod buttons;
mod cache;
pub mod commands;
pub mod controller;
pub(crate) mod elements;
pub mod modal;
pub mod mrkdwn;
pub mod render;
mod text;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use iced::Element;
use iced::widget::text_editor;
use rocketchat::ServerUrl;
use rocketchat::models::{ActionButton, AppLanguages, Banner, Message as RcMessage};
use rocketchat::uikit::{Confirm, LayoutBlock, Surface};
use rustket_core::Workspace;
use rustket_core::uikit::InteractionResult;
pub use rustket_core::uikit::{
    ActionRequest, Scratch, SessionHook, Suggestion, SurfaceKey, apps_event,
};

use crate::error::Res;
use crate::images::Images;
use crate::room::render::fold::{Budget, Shown};
use crate::room::render::{RenderCtx, RenderMsg, safe_url};

/// An interaction with a UIKit surface or an app button.
#[derive(Debug, Clone, PartialEq)]
pub enum UiKitMsg {
    /// An element changed (button click, selection, date, scale point, tab):
    /// `req.value` is the new value. `emit` sends a block action (after the
    /// confirmation dialog when the element has `confirm`); otherwise the
    /// value is only stored (view state, or the local widget value).
    Change {
        req: ActionRequest,
        emit: bool,
        confirm: Option<Box<Confirm>>,
    },
    /// `value` was picked from a list (select, overflow menu, radio button,
    /// scale, calendar): a [`UiKitMsg::Change`] whose request is made here,
    /// at the click, from what the whole list shares.
    Pick {
        from: Arc<Shared>,
        value: String,
        /// The link of an overflow option.
        url: Option<Arc<str>>,
    },
    /// `option` of a multi-value element was toggled. The new selection is
    /// computed from the stored one (`shown`: the selection the element
    /// showed, for one that has none stored yet); the state keeps the whole
    /// array. `whole`: so does an emitted action (multi select); without it
    /// the action carries only the toggled option (checkbox, switch; §2.4).
    Toggle {
        from: Arc<Shared>,
        shown: Arc<Vec<String>>,
        option: String,
        whole: bool,
    },
    /// Text typed into a plain text input (`req.value` = the text);
    /// `dispatch`: `on_character_entered` (debounced in views, §5.2).
    Text {
        req: ActionRequest,
        dispatch: bool,
    },
    /// Edit of a multiline input of the modal (`text_editor`).
    Editor {
        req: ActionRequest,
        dispatch: bool,
        action: text_editor::Action,
    },
    /// Half-typed date/time text of an element (`key`); applied when valid.
    Typing {
        req: ActionRequest,
        text: String,
        emit: bool,
        kind: Typed,
    },
    /// Open (`Some(key)`) or close a popover (select list, overflow, calendar,
    /// composer app menu).
    Popover(Option<String>),
    /// Filter text of the open select.
    Filter(String),
    /// Autocomplete query of a users / channels select.
    Query {
        req: ActionRequest,
        text: String,
        users: bool,
    },
    /// "Show more..." of an actions block (`key`).
    ShowMore(String),
    Submit(SurfaceKey),
    /// Close a view (`cleared`: X button, backdrop, Escape; §5.3).
    Close {
        surface: SurfaceKey,
        cleared: bool,
    },
    /// Answer of the confirmation dialog.
    Confirmed(bool),
    /// An app action button (§6.3); `message` is the composer text.
    Button {
        button: Box<ActionButton>,
        rid: Option<String>,
        tmid: Option<String>,
        mid: Option<String>,
        message: Option<String>,
    },
    /// Run an app or built-in slash command (`commands.run`, §7) from a
    /// composer; `app_id` from `commands.list`.
    Command {
        rid: String,
        tmid: Option<String>,
        command: String,
        params: String,
        /// The whole line as typed.
        typed: String,
        app_id: Option<String>,
    },
    /// A link or mention inside a text object.
    Render(Box<RenderMsg>),
}

/// What the options of one element have in common.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared {
    /// The element's request, without a value.
    pub req: ActionRequest,
    pub emit: bool,
    pub confirm: Option<Confirm>,
}

/// An address a control of a block opens. The label beside it is the
/// sender's word, so the control names [`Link::host`] as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub url: Arc<str>,
    /// Where it leads: the host, or the address of a `mailto:` link.
    pub host: String,
}

/// Most characters of [`Link::host`].
const HOST_CHARS: usize = 100;

/// The link to `url`, if it is one that may be opened ([`safe_url`]). Every
/// control of a block that opens an address gets it here.
pub(crate) fn link(url: &str) -> Option<Link> {
    let url = safe_url(url)?;
    let host = url::Url::parse(&url).ok().and_then(|u| {
        u.host_str()
            .map(str::to_owned)
            .or_else(|| (u.scheme() == "mailto").then(|| u.path().to_owned()))
    });
    let host = rustket_ui::widget::shown_label(host.as_deref().unwrap_or(&url)).into_owned();
    Some(Link {
        host: tail(&host, HOST_CHARS),
        url: url.into(),
    })
}

impl Link {
    /// Opens the link, nothing else.
    pub fn open(&self) -> UiKitMsg {
        let link = rustket_core::links::Link::beside_its_host(self.url.clone());
        UiKitMsg::Render(Box::new(RenderMsg::OpenUrl(link)))
    }
}

/// `host` with at most `max` characters. Its end stays: that is the part
/// that says whose host it is.
pub(crate) fn tail(host: &str, max: usize) -> String {
    let n = host.chars().count();
    if n <= max {
        return host.to_owned();
    }
    std::iter::once('…')
        .chain(host.chars().skip(n + 1 - max))
        .collect()
}

/// What a typed field holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Date,
    Time,
    /// The month a date picker's calendar shows (`YYYY-MM`).
    Month,
}

/// App-level messages of the UIKit controller (`Message::UiKit`).
#[derive(Debug, Clone)]
pub enum Msg {
    /// A surface interaction; `rid` is the room it came from, if any.
    Ui {
        rid: Option<String>,
        msg: UiKitMsg,
    },
    /// The HTTP part of interaction `trigger` ended.
    Finished {
        trigger: String,
        result: InteractionResult,
    },
    /// Debounce timer of an `on_character_entered` input.
    Debounced {
        req: ActionRequest,
        stamp: u64,
    },
    /// Debounce timer of an autocomplete query.
    QueryDue {
        req: ActionRequest,
        users: bool,
        stamp: u64,
    },
    /// Autocomplete results of element `key` for the query `term`.
    Suggestions {
        key: String,
        term: String,
        result: Res<Vec<Suggestion>>,
    },
    /// `commands.run` ended.
    CommandRan(commands::Ran),
    /// Refetch the action buttons (debounced `actions/changed`).
    RefreshButtons(u64),
    Buttons(Res<Vec<ActionButton>>),
    Banners(Res<Vec<Banner>>),
    Languages(Res<Vec<AppLanguages>>),
    /// A click that waits before it goes to an app.
    Ask(controller::ask::Msg),
}

/// Per-server UI state that cannot live in the workspace (iced types).
#[derive(Default)]
pub struct Local {
    /// Contents of multiline inputs of the modal, by scratch key.
    pub editors: HashMap<String, text_editor::Content>,
}

impl std::fmt::Debug for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Local")
            .field("editors", &self.editors.len())
            .finish()
    }
}

/// Language used for app translations.
pub(crate) fn lang() -> String {
    rust_i18n::locale().to_string()
}

/// The blocks of `msg` rendered on the message surface, `None` when the
/// message has none (then its markdown body shows instead, §3.1), and whether
/// `budget`, the characters the blocks may lay out, left something hidden.
pub fn message_blocks(
    msg: &RcMessage,
    rc: &RenderCtx<'_>,
    budget: &mut Budget,
) -> Option<(Element<'static, RenderMsg>, bool)> {
    let blocks = cache::blocks(msg)?;
    let Shown::Upto(chars) = budget.next(0) else {
        return Some((iced::widget::space().into(), true));
    };
    let surface = SurfaceKey::Message {
        rid: msg.rid.clone(),
        mid: msg.id.clone(),
        tmid: msg.tmid.clone(),
    };
    let renderable = Surface::Message.renderable(&blocks);
    let env = render::Env::message(msg, surface, rc, chars);
    let el: Element<'static, UiKitMsg> = render::blocks(&env, None, &renderable);
    let el = el.map(|m| match m {
        UiKitMsg::Render(r) => *r,
        m => RenderMsg::UiKit(Box::new(m)),
    });
    budget.spend(chars - env.left());
    if env.is_cut() {
        budget.hide();
    }
    Some((el, budget.hidden()))
}

/// Part of a timeline row's cache key for the UIKit state of `msg`: app
/// buttons and translations (the row's menus list app entries), and for
/// messages with blocks the widget scratch of that message, the ephemeral
/// flag and loaded block images.
pub fn row_key(ws: &Workspace, images: &Images, server: &ServerUrl, msg: &RcMessage) -> u64 {
    let store = ws.uikit();
    let Some(pictures) = cache::pictures(msg, server) else {
        return store.revision();
    };
    let mut h = DefaultHasher::new();
    store.revision().hash(&mut h);
    let surface = SurfaceKey::Message {
        rid: msg.rid.clone(),
        mid: msg.id.clone(),
        tmid: msg.tmid.clone(),
    };
    store.scratch().digest(&surface.prefix()).hash(&mut h);
    ws.is_ephemeral(&msg.rid, &msg.id).hash(&mut h);
    crate::i18n::cache_tag().hash(&mut h);
    for url in pictures.iter() {
        images.state(url).hash(&mut h);
    }
    h.finish().max(1)
}

/// The decoded, renderable blocks of a view (no size guard: views come from
/// accepted interactions).
pub(crate) fn view_blocks(blocks: &[LayoutBlock], surface: Surface) -> Vec<LayoutBlock> {
    surface.renderable(blocks)
}

/// The confirmation dialog (first) or the modal of `app`, with its key and
/// the message of the backdrop / Escape.
pub fn overlay<'a>(
    app: modal::AppCtx<'a>,
    local: &'a Local,
) -> Option<(String, Element<'a, UiKitMsg>, UiKitMsg)> {
    if let Some(c) = &app.workspace.uikit().scratch().confirm {
        return Some((
            String::from("confirm"),
            modal::confirm_view(app, &c.confirm),
            UiKitMsg::Confirmed(false),
        ));
    }
    modal::view(app, local)
}

/// Widget-tree key of the overlay [`overlay`] shows: the confirmation
/// dialog or the modal's view id.
pub fn overlay_key(ws: &Workspace) -> Option<String> {
    let store = ws.uikit();
    if store.scratch().confirm.is_some() {
        return Some(String::from("confirm"));
    }
    store
        .modal()
        .map(|m| format!("modal:{}:{}", m.generation, m.id()))
}

/// What the app shows above the room area: the banner (the busy pill floats
/// over the area instead, `App::uikit_busy_over`).
pub fn strips<'a>(app: modal::AppCtx<'a>) -> Vec<Element<'a, UiKitMsg>> {
    banner::view(app).into_iter().collect()
}
