//! UIKit layout blocks and block elements (`UK:blocks/*`).
//!
//! Decoding never fails: a block or element with an unknown `type`, or one that
//! lacks a field it cannot do without, becomes `Unknown(Value)`; missing texts
//! are `""`, missing lists are empty, invalid list entries are skipped.

use std::borrow::Cow;
use std::collections::HashSet;

use serde_json::{Map, Value};

use super::text::TextObject;

/// Most top-level blocks decoded from one message list.
pub const MAX_BLOCKS: usize = 50;
/// Most elements decoded per `actions` / `context` block or info-card row of a message.
pub const MAX_ELEMENTS: usize = 25;
/// Most options decoded per select / overflow / checkbox list of a message, over
/// all its groups together (a list of every IANA time zone has about 600).
pub const MAX_OPTIONS: usize = 1_000;
/// Longest `appId`, `blockId` or `actionId` of a message, in bytes.
pub const MAX_ID_BYTES: usize = 1_024;
/// Most titles, and most descriptions, decoded per `preview` block of a message.
pub const MAX_PREVIEW_LINES: usize = 25;
/// Most characters of the text of a message's confirmation dialog.
pub const MAX_CONFIRM_TEXT: usize = 4_096;
/// Most characters of the dialog's title and of its button labels.
pub const MAX_CONFIRM_LABEL: usize = 256;

/// Caps applied while decoding. Message blocks are untrusted (anyone can
/// post them, §3.2) and use [`Limits::MESSAGE`]; views only come from accepted
/// interactions of installed or core apps and use the much looser [`Limits::VIEW`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub blocks: usize,
    pub elements: usize,
    /// Options of one element, over all its groups together.
    pub options: usize,
    /// Titles, and descriptions, of a `preview` block.
    pub preview_lines: usize,
    /// Bytes of an id. A longer one is not kept: its element does nothing
    /// ([`Actionable::inert`]), since a shortened id would name another one.
    pub id_bytes: usize,
    /// Characters of a confirmation's text.
    pub confirm_text: usize,
    /// Characters of a confirmation's title and button labels.
    pub confirm_label: usize,
    /// Initial selections keep only values of the element's options, each once.
    pub known_initials: bool,
}

impl Limits {
    pub const MESSAGE: Self = Self {
        blocks: MAX_BLOCKS,
        elements: MAX_ELEMENTS,
        options: MAX_OPTIONS,
        preview_lines: MAX_PREVIEW_LINES,
        id_bytes: MAX_ID_BYTES,
        confirm_text: MAX_CONFIRM_TEXT,
        confirm_label: MAX_CONFIRM_LABEL,
        known_initials: true,
    };
    pub const VIEW: Self = Self {
        blocks: 1_000,
        elements: 250,
        options: 10_000,
        preview_lines: 1_000,
        id_bytes: usize::MAX,
        confirm_text: usize::MAX,
        confirm_label: usize::MAX,
        known_initials: false,
    };
}
/// Most points rendered for a `linear_scale`.
pub const MAX_SCALE_POINTS: i64 = 101;

/// Engine name used to resolve `conditional` blocks (the web passes the same).
pub const ENGINE: &str = "rocket.chat";

type Obj = Map<String, Value>;

fn s(o: &Obj, k: &str) -> Option<String> {
    match o.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn flag(o: &Obj, k: &str) -> bool {
    o.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn text(o: &Obj, k: &str) -> Option<TextObject> {
    o.get(k).and_then(TextObject::from_value)
}

/// The id `k` of `o` (`None`: absent or empty), and whether it is longer
/// than `lim` allows and so left out.
fn id(o: &Obj, k: &str, lim: Limits) -> (Option<String>, bool) {
    if let Some(Value::String(x)) = o.get(k)
        && x.len() > lim.id_bytes
    {
        return (None, true);
    }
    (s(o, k).filter(|x| !x.is_empty()), false)
}

/// The first `max` text objects of the list `k`.
fn texts(o: &Obj, k: &str, max: usize) -> Vec<TextObject> {
    match o.get(k) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(TextObject::from_value)
            .take(max)
            .collect(),
        Some(v) => TextObject::from_value(v).into_iter().collect(),
        None => Vec::new(),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// The first `max` options of `o`.
fn options(o: &Obj, max: usize) -> Vec<UiOption> {
    match o.get("options") {
        Some(Value::Array(a)) => a
            .iter()
            .take(max)
            .filter_map(UiOption::from_value)
            .collect(),
        _ => Vec::new(),
    }
}

fn int(o: &Obj, k: &str) -> Option<i64> {
    match o.get(k)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `appId` / `blockId` of a layout block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockMeta {
    pub app_id: Option<String>,
    pub block_id: Option<String>,
    /// One of the ids was too long to keep: elements that would inherit it
    /// are inert.
    pub inert: bool,
}

impl BlockMeta {
    fn from_obj(o: &Obj, lim: Limits) -> Self {
        let (app_id, long_app) = id(o, "appId", lim);
        let (block_id, long_block) = id(o, "blockId", lim);
        Self {
            app_id,
            block_id,
            inert: long_app || long_block,
        }
    }
}

/// `{text, value, description?, url?}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiOption {
    pub text: TextObject,
    pub value: String,
    pub description: Option<TextObject>,
    pub url: Option<String>,
}

impl UiOption {
    pub fn from_value(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        Some(Self {
            text: text(o, "text").unwrap_or_default(),
            value: s(o, "value")?,
            description: text(o, "description"),
            url: s(o, "url"),
        })
    }
}

/// `{label, options}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OptionGroup {
    pub label: TextObject,
    pub options: Vec<UiOption>,
}

/// The options and option groups of a select: `lim.options` options over all
/// lists together, and at most as many groups.
fn grouped_options(o: &Obj, lim: Limits) -> (Vec<UiOption>, Vec<OptionGroup>) {
    let plain = options(o, lim.options);
    let mut left = lim.options - plain.len();
    let groups = match o.get("optionGroups") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_object)
            .take(lim.options)
            .map_while(|g| {
                if left == 0 {
                    return None;
                }
                let options = options(g, left);
                left -= options.len();
                Some(OptionGroup {
                    label: text(g, "label").unwrap_or_default(),
                    options,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    (plain, groups)
}

/// The lists of options `o` holds as they were sent: its own, then those of
/// its groups.
fn raw_options(o: &Obj) -> impl Iterator<Item = &Vec<Value>> {
    fn list(o: &Obj) -> Option<&Vec<Value>> {
        o.get("options")?.as_array()
    }
    let groups = o.get("optionGroups").and_then(Value::as_array);
    list(o).into_iter().chain(
        groups
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .filter_map(list),
    )
}

/// Whether `o` has more options or groups than `lim` lets be decoded.
fn lists_cut(o: &Obj, lim: Limits) -> bool {
    let groups = o.get("optionGroups").and_then(Value::as_array);
    groups.map_or(0, Vec::len) > lim.options
        || raw_options(o).map(Vec::len).sum::<usize>() > lim.options
}

/// The initial selection `list` of element `o`. An option past the limit
/// counts: leaving it out of the selection would take it away from the app.
fn initials(list: Option<Vec<String>>, o: &Obj, lim: Limits) -> Option<Vec<String>> {
    let list = list?;
    if !lim.known_initials {
        return Some(list);
    }
    let mut left: HashSet<Cow<'_, str>> = raw_options(o)
        .flatten()
        .filter_map(|x| match x.get("value")? {
            Value::String(s) => Some(Cow::Borrowed(s.as_str())),
            Value::Number(n) => Some(Cow::Owned(n.to_string())),
            _ => None,
        })
        .collect();
    Some(
        list.into_iter()
            .filter(|v| left.remove(v.as_str()))
            .collect(),
    )
}

/// `t` with at most `max` characters, the last a "…" when it was longer.
/// Interpolation arguments of more than `max` characters go: the app's own
/// text is shown then.
fn cut(mut t: TextObject, max: usize) -> TextObject {
    if max == usize::MAX {
        return t;
    }
    if t.text.char_indices().nth(max).is_some()
        && let Some((at, _)) = t.text.char_indices().nth(max - 1)
    {
        t.text.truncate(at);
        t.text.push('…');
    }
    t.i18n = t
        .i18n
        .filter(|i| i.key.len() <= max && Value::Object(i.args.clone()).to_string().len() <= max);
    t
}

/// `ConfirmationDialog`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Confirm {
    pub title: TextObject,
    pub text: TextObject,
    pub confirm: TextObject,
    pub deny: TextObject,
    /// `primary` or `danger`.
    pub style: Option<String>,
}

impl Confirm {
    fn from_value(v: &Value, lim: Limits) -> Option<Self> {
        let o = v.as_object()?;
        let part = |k: &str, max: usize| cut(text(o, k).unwrap_or_default(), max);
        Some(Self {
            title: part("title", lim.confirm_label),
            text: part("text", lim.confirm_text),
            confirm: part("confirm", lim.confirm_label),
            deny: part("deny", lim.confirm_label),
            style: s(o, "style").filter(|x| x.len() <= lim.confirm_label),
        })
    }
}

pub const ON_CHARACTER_ENTERED: &str = "on_character_entered";
pub const ON_ITEM_SELECTED: &str = "on_item_selected";

/// Fields every interactive element carries (`UK:blocks/Actionable.ts`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Actionable {
    pub app_id: Option<String>,
    pub block_id: Option<String>,
    pub action_id: String,
    pub confirm: Option<Confirm>,
    /// `on_character_entered` / `on_item_selected`.
    pub dispatch_action_config: Vec<String>,
    /// An id was too long to keep ([`Limits::id_bytes`]): the element is
    /// shown and takes no input.
    pub inert: bool,
    /// The element has more options than were decoded ([`Limits::options`]).
    pub options_cut: bool,
}

impl Actionable {
    fn from_obj(o: &Obj, lim: Limits) -> Self {
        let (app_id, long_app) = id(o, "appId", lim);
        let (block_id, long_block) = id(o, "blockId", lim);
        let (action_id, long_action) = id(o, "actionId", lim);
        // Only these two mean anything; the others are not kept.
        let config = o.get("dispatchActionConfig");
        let has = |d: &str| match config {
            Some(Value::Array(a)) => a.iter().any(|x| x.as_str() == Some(d)),
            Some(Value::String(x)) => x == d,
            _ => false,
        };
        Self {
            app_id,
            block_id,
            action_id: action_id.unwrap_or_default(),
            confirm: o.get("confirm").and_then(|c| Confirm::from_value(c, lim)),
            dispatch_action_config: [ON_CHARACTER_ENTERED, ON_ITEM_SELECTED]
                .into_iter()
                .filter(|d| has(d))
                .map(str::to_owned)
                .collect(),
            inert: long_app || long_block || long_action,
            options_cut: lists_cut(o, lim),
        }
    }

    /// The element's own `appId`/`blockId`, else the block's (§2.2; the element's
    /// values win).
    pub fn inherit(&self, block: &BlockMeta) -> Self {
        Self {
            app_id: self.app_id.clone().or_else(|| block.app_id.clone()),
            block_id: self.block_id.clone().or_else(|| block.block_id.clone()),
            inert: self.inert
                || (block.inert && (self.app_id.is_none() || self.block_id.is_none())),
            ..self.clone()
        }
    }

    pub fn dispatches_on_character(&self) -> bool {
        self.dispatch_action_config
            .iter()
            .any(|d| d == ON_CHARACTER_ENTERED)
    }

    pub fn dispatches_on_select(&self) -> bool {
        self.dispatch_action_config
            .iter()
            .any(|d| d == ON_ITEM_SELECTED)
    }
}

/// `icon` element.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Icon {
    /// `phone`, `phone-off`, `phone-issue`, `clock`, `arrow-forward`, `info`,
    /// `phone-question-mark` (others render as a generic icon).
    pub icon: String,
    /// `default`, `danger`, `secondary`, `warning`.
    pub variant: String,
    pub framed: bool,
}

impl Icon {
    fn from_value(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        Some(Self {
            icon: s(o, "icon")?,
            variant: s(o, "variant").unwrap_or_else(|| "default".to_owned()),
            framed: flag(o, "framed"),
        })
    }
}

/// A block element (`UK:blocks/BlockElementType.ts`), plus the text objects that
/// appear as context / info-card items.
#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Button {
        a: Actionable,
        text: TextObject,
        url: Option<String>,
        value: Option<String>,
        /// `primary`, `secondary`, `danger`, `warning`, `success`.
        style: Option<String>,
        secondary: bool,
    },
    Overflow {
        a: Actionable,
        options: Vec<UiOption>,
    },
    StaticSelect {
        a: Actionable,
        placeholder: Option<TextObject>,
        options: Vec<UiOption>,
        groups: Vec<OptionGroup>,
        initial: Option<String>,
    },
    MultiStaticSelect {
        a: Actionable,
        placeholder: Option<TextObject>,
        options: Vec<UiOption>,
        groups: Vec<OptionGroup>,
        max: Option<u32>,
        initial: Option<Vec<String>>,
    },
    UsersSelect {
        a: Actionable,
        placeholder: Option<TextObject>,
        multi: bool,
    },
    ChannelsSelect {
        a: Actionable,
        placeholder: Option<TextObject>,
        multi: bool,
    },
    ConversationsSelect {
        a: Actionable,
        multi: bool,
    },
    DatePicker {
        a: Actionable,
        placeholder: Option<TextObject>,
        initial: Option<String>,
    },
    TimePicker {
        a: Actionable,
        placeholder: Option<TextObject>,
        initial: Option<String>,
    },
    PlainTextInput {
        a: Actionable,
        placeholder: Option<TextObject>,
        initial: Option<String>,
        multiline: bool,
        min_len: Option<u32>,
        max_len: Option<u32>,
    },
    LinearScale {
        a: Actionable,
        min: i64,
        max: i64,
        initial: Option<Value>,
        pre: Option<TextObject>,
        post: Option<TextObject>,
    },
    Checkbox {
        a: Actionable,
        options: Vec<UiOption>,
        /// `None`: no `initialOptions` (an empty selection).
        initial: Option<Vec<String>>,
    },
    ToggleSwitch {
        a: Actionable,
        options: Vec<UiOption>,
        initial: Option<Vec<String>>,
    },
    RadioButton {
        a: Actionable,
        options: Vec<UiOption>,
        initial: Option<String>,
    },
    Tab {
        a: Actionable,
        title: TextObject,
        disabled: bool,
        selected: bool,
    },
    IconButton {
        a: Actionable,
        icon: Icon,
        label: Option<String>,
        url: Option<String>,
        value: Option<String>,
    },
    Icon(Icon),
    Image {
        image_url: String,
        alt_text: String,
    },
    Text(TextObject),
    Unknown(Value),
}

fn initial_option_value(o: &Obj) -> Option<String> {
    o.get("initialOption")
        .and_then(Value::as_object)
        .and_then(|io| s(io, "value"))
}

fn initial_options(o: &Obj) -> Option<Vec<String>> {
    match o.get("initialOptions") {
        Some(Value::Array(a)) => Some(
            a.iter()
                .filter_map(Value::as_object)
                .filter_map(|io| s(io, "value"))
                .collect(),
        ),
        _ => None,
    }
}

impl Element {
    /// Decodes one element; unknown types and unusable values become `Unknown`.
    pub fn from_value(v: &Value) -> Self {
        Self::from_value_with(v, Limits::MESSAGE)
    }

    /// [`Self::from_value`] with explicit list caps.
    pub fn from_value_with(v: &Value, lim: Limits) -> Self {
        Self::decode(v, lim).unwrap_or_else(|| Self::Unknown(v.clone()))
    }

    fn decode(v: &Value, lim: Limits) -> Option<Self> {
        let o = v.as_object()?;
        let kind = o.get("type")?.as_str()?;
        let a = || Actionable::from_obj(o, lim);
        let placeholder = || text(o, "placeholder");
        Some(match kind {
            "button" => Self::Button {
                a: a(),
                text: text(o, "text").unwrap_or_default(),
                url: s(o, "url").filter(|u| !u.is_empty()),
                value: s(o, "value"),
                style: s(o, "style"),
                secondary: flag(o, "secondary"),
            },
            "overflow" => Self::Overflow {
                a: a(),
                options: options(o, lim.options),
            },
            "static_select" => {
                let (options, groups) = grouped_options(o, lim);
                Self::StaticSelect {
                    a: a(),
                    placeholder: placeholder(),
                    options,
                    groups,
                    initial: s(o, "initialValue").or_else(|| initial_option_value(o)),
                }
            }
            "multi_static_select" => {
                let (options, groups) = grouped_options(o, lim);
                let initial = match o.get("initialValue") {
                    Some(v @ (Value::Array(_) | Value::String(_))) => Some(strings(Some(v))),
                    _ => initial_options(o).or_else(|| initial_option_value(o).map(|v| vec![v])),
                };
                Self::MultiStaticSelect {
                    a: a(),
                    placeholder: placeholder(),
                    initial: initials(initial, o, lim),
                    options,
                    groups,
                    max: int(o, "maxSelectItems").and_then(|m| u32::try_from(m).ok()),
                }
            }
            "users_select" | "multi_users_select" => Self::UsersSelect {
                a: a(),
                placeholder: placeholder(),
                multi: kind.starts_with("multi_"),
            },
            "channels_select" | "multi_channels_select" => Self::ChannelsSelect {
                a: a(),
                placeholder: placeholder(),
                multi: kind.starts_with("multi_"),
            },
            "conversations_select" | "multi_conversations_select" => Self::ConversationsSelect {
                a: a(),
                multi: kind.starts_with("multi_"),
            },
            "datepicker" => Self::DatePicker {
                a: a(),
                placeholder: placeholder(),
                initial: s(o, "initialDate"),
            },
            "time_picker" => Self::TimePicker {
                a: a(),
                placeholder: placeholder(),
                initial: s(o, "initialTime"),
            },
            "plain_text_input" => Self::PlainTextInput {
                a: a(),
                placeholder: placeholder(),
                initial: s(o, "initialValue"),
                multiline: flag(o, "multiline"),
                min_len: int(o, "minLength").and_then(|m| u32::try_from(m).ok()),
                max_len: int(o, "maxLength").and_then(|m| u32::try_from(m).ok()),
            },
            "linear_scale" => Self::LinearScale {
                a: a(),
                min: int(o, "minValue").unwrap_or(0),
                max: int(o, "maxValue").unwrap_or(10),
                initial: o
                    .get("initialValue")
                    .filter(|v| v.is_number() || v.is_string())
                    .cloned(),
                pre: text(o, "preLabel"),
                post: text(o, "postLabel"),
            },
            "checkbox" => {
                let options = options(o, lim.options);
                Self::Checkbox {
                    a: a(),
                    initial: initials(initial_options(o), o, lim),
                    options,
                }
            }
            "toggle_switch" => {
                let options = options(o, lim.options);
                Self::ToggleSwitch {
                    a: a(),
                    initial: initials(initial_options(o), o, lim),
                    options,
                }
            }
            "radio_button" => Self::RadioButton {
                a: a(),
                options: options(o, lim.options),
                initial: s(o, "initialValue").or_else(|| initial_option_value(o)),
            },
            "tab" => Self::Tab {
                a: a(),
                title: text(o, "title").unwrap_or_default(),
                disabled: flag(o, "disabled"),
                selected: flag(o, "selected"),
            },
            "icon_button" => Self::IconButton {
                a: a(),
                icon: o.get("icon").and_then(Icon::from_value)?,
                label: s(o, "label"),
                url: s(o, "url").filter(|u| !u.is_empty()),
                value: s(o, "value"),
            },
            "icon" => Self::Icon(Icon::from_value(v)?),
            "image" => Self::Image {
                image_url: s(o, "imageUrl")?,
                alt_text: s(o, "altText").unwrap_or_default(),
            },
            "plain_text" | "mrkdwn" => Self::Text(TextObject::from_value(v)?),
            _ => return None,
        })
    }

    /// The JSON `type` (`"unknown"` for undecodable values).
    pub fn type_name(&self) -> &str {
        match self {
            Self::Button { .. } => "button",
            Self::Overflow { .. } => "overflow",
            Self::StaticSelect { .. } => "static_select",
            Self::MultiStaticSelect { .. } => "multi_static_select",
            Self::UsersSelect { multi: false, .. } => "users_select",
            Self::UsersSelect { multi: true, .. } => "multi_users_select",
            Self::ChannelsSelect { multi: false, .. } => "channels_select",
            Self::ChannelsSelect { multi: true, .. } => "multi_channels_select",
            Self::ConversationsSelect { multi: false, .. } => "conversations_select",
            Self::ConversationsSelect { multi: true, .. } => "multi_conversations_select",
            Self::DatePicker { .. } => "datepicker",
            Self::TimePicker { .. } => "time_picker",
            Self::PlainTextInput { .. } => "plain_text_input",
            Self::LinearScale { .. } => "linear_scale",
            Self::Checkbox { .. } => "checkbox",
            Self::ToggleSwitch { .. } => "toggle_switch",
            Self::RadioButton { .. } => "radio_button",
            Self::Tab { .. } => "tab",
            Self::IconButton { .. } => "icon_button",
            Self::Icon(_) => "icon",
            Self::Image { .. } => "image",
            Self::Text(t) if t.is_mrkdwn() => "mrkdwn",
            Self::Text(_) => "plain_text",
            Self::Unknown(_) => "unknown",
        }
    }

    pub fn actionable(&self) -> Option<&Actionable> {
        match self {
            Self::Button { a, .. }
            | Self::Overflow { a, .. }
            | Self::StaticSelect { a, .. }
            | Self::MultiStaticSelect { a, .. }
            | Self::UsersSelect { a, .. }
            | Self::ChannelsSelect { a, .. }
            | Self::ConversationsSelect { a, .. }
            | Self::DatePicker { a, .. }
            | Self::TimePicker { a, .. }
            | Self::PlainTextInput { a, .. }
            | Self::LinearScale { a, .. }
            | Self::Checkbox { a, .. }
            | Self::ToggleSwitch { a, .. }
            | Self::RadioButton { a, .. }
            | Self::Tab { a, .. }
            | Self::IconButton { a, .. } => Some(a),
            Self::Icon(_) | Self::Image { .. } | Self::Text(_) | Self::Unknown(_) => None,
        }
    }

    fn actionable_mut(&mut self) -> Option<&mut Actionable> {
        match self {
            Self::Button { a, .. }
            | Self::Overflow { a, .. }
            | Self::StaticSelect { a, .. }
            | Self::MultiStaticSelect { a, .. }
            | Self::UsersSelect { a, .. }
            | Self::ChannelsSelect { a, .. }
            | Self::ConversationsSelect { a, .. }
            | Self::DatePicker { a, .. }
            | Self::TimePicker { a, .. }
            | Self::PlainTextInput { a, .. }
            | Self::LinearScale { a, .. }
            | Self::Checkbox { a, .. }
            | Self::ToggleSwitch { a, .. }
            | Self::RadioButton { a, .. }
            | Self::Tab { a, .. }
            | Self::IconButton { a, .. } => Some(a),
            Self::Icon(_) | Self::Image { .. } | Self::Text(_) | Self::Unknown(_) => None,
        }
    }

    pub fn action_id(&self) -> Option<&str> {
        self.actionable().map(|a| a.action_id.as_str())
    }

    /// A copy with `appId`/`blockId` inherited from `block` (see [`Actionable::inherit`]).
    pub fn inherited(&self, block: &BlockMeta) -> Self {
        let mut e = self.clone();
        if let Some(a) = e.actionable_mut() {
            *a = a.inherit(block);
        }
        e
    }

    /// `url` of a link button / icon button.
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Button { url, .. } | Self::IconButton { url, .. } => url.as_deref(),
            _ => None,
        }
    }

    /// Initial value for view state (§2.4, `getInitialValue`), keeping `0` and
    /// `""`. `None` when the element has none (it is then absent from `state`).
    pub fn initial_value(&self) -> Option<Value> {
        match self {
            Self::StaticSelect { initial, .. }
            | Self::DatePicker { initial, .. }
            | Self::TimePicker { initial, .. }
            | Self::PlainTextInput { initial, .. }
            | Self::RadioButton { initial, .. } => initial.clone().map(Value::String),
            Self::MultiStaticSelect { initial, .. }
            | Self::Checkbox { initial, .. }
            | Self::ToggleSwitch { initial, .. } => initial
                .as_ref()
                .map(|v| Value::Array(v.iter().cloned().map(Value::String).collect())),
            Self::LinearScale { initial, .. } => initial.clone(),
            _ => None,
        }
    }

    /// Whether the element may appear in `slot` (the element unions typed on
    /// each block, plus the web's rule that users/channels selects render only
    /// in input blocks; conversations selects and stray tabs never render).
    pub fn allowed_in(&self, slot: Slot) -> bool {
        use Element as E;
        match slot {
            Slot::Actions => matches!(
                self,
                E::Button { .. }
                    | E::DatePicker { .. }
                    | E::LinearScale { .. }
                    | E::MultiStaticSelect { .. }
                    | E::Overflow { .. }
                    | E::StaticSelect { .. }
                    | E::ToggleSwitch { .. }
                    | E::Checkbox { .. }
                    | E::RadioButton { .. }
                    | E::TimePicker { .. }
            ),
            Slot::Input => matches!(
                self,
                E::ChannelsSelect { .. }
                    | E::DatePicker { .. }
                    | E::LinearScale { .. }
                    | E::MultiStaticSelect { .. }
                    | E::UsersSelect { .. }
                    | E::PlainTextInput { .. }
                    | E::StaticSelect { .. }
                    | E::Checkbox { .. }
                    | E::RadioButton { .. }
                    | E::TimePicker { .. }
                    | E::ToggleSwitch { .. }
            ),
            Slot::SectionAccessory => matches!(
                self,
                E::Button { .. }
                    | E::DatePicker { .. }
                    | E::Image { .. }
                    | E::MultiStaticSelect { .. }
                    | E::Overflow { .. }
                    | E::StaticSelect { .. }
            ),
            Slot::Context => matches!(self, E::Text(_) | E::Image { .. }),
            Slot::CalloutAccessory => matches!(self, E::Button { .. } | E::Overflow { .. }),
            Slot::InfoCardElement => matches!(self, E::Icon(_) | E::Text(_)),
            Slot::InfoCardAction => matches!(self, E::IconButton { .. }),
            Slot::TabNavigation => matches!(self, E::Tab { .. }),
        }
    }
}

/// Where an element sits in its block (for [`Element::allowed_in`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Actions,
    Input,
    SectionAccessory,
    Context,
    CalloutAccessory,
    InfoCardElement,
    InfoCardAction,
    TabNavigation,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CalloutVariant {
    #[default]
    Info,
    Danger,
    Warning,
    Success,
}

/// Image of a `preview` block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreviewImage {
    pub url: String,
    /// `(width, height)`.
    pub dimensions: Option<(u32, u32)>,
}

impl PreviewImage {
    fn from_value(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let dims = o
            .get("dimensions")
            .and_then(Value::as_object)
            .and_then(|d| {
                let w = u32::try_from(int(d, "width")?).ok()?;
                let h = u32::try_from(int(d, "height")?).ok()?;
                Some((w, h))
            });
        Some(Self {
            url: s(o, "url")?,
            dimensions: dims,
        })
    }
}

/// `preview` block (`UK:blocks/layout/PreviewBlock.ts`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreviewBlock {
    pub meta: BlockMeta,
    pub title: Vec<TextObject>,
    pub description: Vec<TextObject>,
    /// Elements of the `footer` context block.
    pub footer: Option<Vec<Element>>,
    pub thumb: Option<PreviewImage>,
    pub preview: Option<PreviewImage>,
    pub external_url: Option<String>,
    pub oembed_url: Option<String>,
    /// The block has an `externalUrl` or `oembedUrl` key (even if empty).
    pub has_link_key: bool,
}

impl PreviewBlock {
    /// The web shows the cover image only with a link key and known dimensions.
    pub fn shows_cover(&self) -> bool {
        self.has_link_key
            && self
                .preview
                .as_ref()
                .is_some_and(|p| p.dimensions.is_some())
    }
}

/// `info_card` row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InfoCardRow {
    /// `default` or `secondary`.
    pub background: String,
    pub elements: Vec<Element>,
    pub action: Option<Box<Element>>,
}

/// A layout block (`UK:blocks/LayoutBlockType.ts`).
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutBlock {
    Section {
        meta: BlockMeta,
        text: Option<TextObject>,
        fields: Vec<TextObject>,
        accessory: Option<Box<Element>>,
    },
    Divider {
        meta: BlockMeta,
    },
    Image {
        meta: BlockMeta,
        image_url: String,
        alt_text: String,
        title: Option<TextObject>,
    },
    Actions {
        meta: BlockMeta,
        elements: Vec<Element>,
    },
    Context {
        meta: BlockMeta,
        elements: Vec<Element>,
    },
    Input {
        meta: BlockMeta,
        label: TextObject,
        element: Box<Element>,
        hint: Option<TextObject>,
        optional: bool,
    },
    Conditional {
        meta: BlockMeta,
        /// `when.engine`; `None` matches every engine.
        engines: Option<Vec<String>>,
        render: Vec<LayoutBlock>,
    },
    Preview(Box<PreviewBlock>),
    VideoConf {
        meta: BlockMeta,
        call_id: String,
    },
    Callout {
        meta: BlockMeta,
        title: Option<TextObject>,
        text: TextObject,
        variant: CalloutVariant,
        accessory: Option<Box<Element>>,
    },
    TabNavigation {
        meta: BlockMeta,
        tabs: Vec<Element>,
    },
    InfoCard {
        meta: BlockMeta,
        rows: Vec<InfoCardRow>,
    },
    Unknown(Value),
}

fn elements(o: &Obj, k: &str, lim: Limits) -> Vec<Element> {
    match o.get(k) {
        Some(Value::Array(a)) => a
            .iter()
            .take(lim.elements)
            .map(|e| Element::from_value_with(e, lim))
            .collect(),
        _ => Vec::new(),
    }
}

impl LayoutBlock {
    /// Decodes one block; unknown types and unusable values become `Unknown`.
    pub fn from_value(v: &Value) -> Self {
        Self::from_value_with(v, Limits::MESSAGE)
    }

    /// [`Self::from_value`] with explicit list caps.
    pub fn from_value_with(v: &Value, lim: Limits) -> Self {
        Self::decode(v, true, lim).unwrap_or_else(|| Self::Unknown(v.clone()))
    }

    fn decode(v: &Value, top: bool, lim: Limits) -> Option<Self> {
        let o = v.as_object()?;
        let kind = o.get("type")?.as_str()?;
        let meta = BlockMeta::from_obj(o, lim);
        Some(match kind {
            "section" => Self::Section {
                meta,
                text: text(o, "text"),
                fields: texts(o, "fields", lim.elements),
                accessory: o
                    .get("accessory")
                    .map(|a| Box::new(Element::from_value_with(a, lim))),
            },
            "divider" => Self::Divider { meta },
            "image" => Self::Image {
                meta,
                image_url: s(o, "imageUrl")?,
                alt_text: s(o, "altText").unwrap_or_default(),
                title: text(o, "title"),
            },
            "actions" => Self::Actions {
                meta,
                elements: elements(o, "elements", lim),
            },
            "context" => Self::Context {
                meta,
                elements: elements(o, "elements", lim),
            },
            "input" => Self::Input {
                meta,
                label: text(o, "label").unwrap_or_default(),
                element: Box::new(Element::from_value_with(o.get("element")?, lim)),
                hint: text(o, "hint"),
                optional: flag(o, "optional"),
            },
            // Not recursive: blocks inside `render` are plain layout blocks.
            "conditional" if top => Self::Conditional {
                meta,
                engines: o
                    .get("when")
                    .and_then(Value::as_object)
                    .and_then(|w| w.get("engine"))
                    .map(|e| strings(Some(e))),
                render: match o.get("render") {
                    Some(Value::Array(a)) => a
                        .iter()
                        .take(lim.blocks)
                        .map(|b| {
                            Self::decode(b, false, lim).unwrap_or_else(|| Self::Unknown(b.clone()))
                        })
                        .collect(),
                    _ => Vec::new(),
                },
            },
            "preview" => Self::Preview(Box::new(PreviewBlock {
                meta,
                title: texts(o, "title", lim.preview_lines),
                description: texts(o, "description", lim.preview_lines),
                footer: o
                    .get("footer")
                    .and_then(Value::as_object)
                    .map(|f| elements(f, "elements", lim)),
                thumb: o.get("thumb").and_then(PreviewImage::from_value),
                preview: o.get("preview").and_then(PreviewImage::from_value),
                external_url: s(o, "externalUrl").filter(|u| !u.is_empty()),
                oembed_url: s(o, "oembedUrl").filter(|u| !u.is_empty()),
                has_link_key: o.contains_key("externalUrl") || o.contains_key("oembedUrl"),
            })),
            "video_conf" => Self::VideoConf {
                meta,
                call_id: s(o, "callId")?,
            },
            "callout" => Self::Callout {
                meta,
                title: text(o, "title"),
                text: text(o, "text").unwrap_or_default(),
                variant: match o.get("variant").and_then(Value::as_str) {
                    Some("danger") => CalloutVariant::Danger,
                    Some("warning") => CalloutVariant::Warning,
                    Some("success") => CalloutVariant::Success,
                    _ => CalloutVariant::Info,
                },
                accessory: o
                    .get("accessory")
                    .map(|a| Box::new(Element::from_value_with(a, lim))),
            },
            "tab_navigation" => Self::TabNavigation {
                meta,
                tabs: elements(o, "tabs", lim),
            },
            "info_card" => Self::InfoCard {
                meta,
                rows: match o.get("rows") {
                    Some(Value::Array(a)) => a
                        .iter()
                        .take(lim.elements)
                        .filter_map(Value::as_object)
                        .map(|r| InfoCardRow {
                            background: s(r, "background").unwrap_or_else(|| "default".into()),
                            elements: elements(r, "elements", lim),
                            action: r
                                .get("action")
                                .map(|a| Box::new(Element::from_value_with(a, lim))),
                        })
                        .collect(),
                    _ => Vec::new(),
                },
            },
            _ => return None,
        })
    }

    /// The JSON `type` (`"unknown"` for undecodable values).
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Section { .. } => "section",
            Self::Divider { .. } => "divider",
            Self::Image { .. } => "image",
            Self::Actions { .. } => "actions",
            Self::Context { .. } => "context",
            Self::Input { .. } => "input",
            Self::Conditional { .. } => "conditional",
            Self::Preview(_) => "preview",
            Self::VideoConf { .. } => "video_conf",
            Self::Callout { .. } => "callout",
            Self::TabNavigation { .. } => "tab_navigation",
            Self::InfoCard { .. } => "info_card",
            Self::Unknown(_) => "unknown",
        }
    }

    pub fn meta(&self) -> Option<&BlockMeta> {
        match self {
            Self::Section { meta, .. }
            | Self::Divider { meta }
            | Self::Image { meta, .. }
            | Self::Actions { meta, .. }
            | Self::Context { meta, .. }
            | Self::Input { meta, .. }
            | Self::Conditional { meta, .. }
            | Self::VideoConf { meta, .. }
            | Self::Callout { meta, .. }
            | Self::TabNavigation { meta, .. }
            | Self::InfoCard { meta, .. } => Some(meta),
            Self::Preview(p) => Some(&p.meta),
            Self::Unknown(_) => None,
        }
    }

    /// Interactive elements of this block (not descending into conditionals),
    /// with `appId`/`blockId` inherited from the block.
    pub fn inherited_elements(&self) -> Vec<Element> {
        let Some(meta) = self.meta() else {
            return Vec::new();
        };
        let mut out: Vec<&Element> = Vec::new();
        match self {
            Self::Section { accessory, .. } | Self::Callout { accessory, .. } => {
                out.extend(accessory.as_deref());
            }
            Self::Actions { elements, .. } | Self::Context { elements, .. } => {
                out.extend(elements.iter());
            }
            Self::Input { element, .. } => out.push(element),
            Self::TabNavigation { tabs, .. } => out.extend(tabs.iter()),
            Self::InfoCard { rows, .. } => {
                out.extend(rows.iter().filter_map(|r| r.action.as_deref()));
            }
            _ => {}
        }
        out.into_iter()
            .filter(|e| e.actionable().is_some())
            .map(|e| e.inherited(meta))
            .collect()
    }
}

/// `blocks` with each `conditional` block replaced by its `render` list when
/// `when.engine` is absent or contains `engine`, else without it
/// (`resolveConditionalBlocks`).
pub fn resolved<'b>(
    blocks: &'b [LayoutBlock],
    engine: &str,
) -> impl Iterator<Item = &'b LayoutBlock> {
    blocks.iter().flat_map(move |b| match b {
        LayoutBlock::Conditional {
            engines, render, ..
        } => {
            let applies = engines
                .as_ref()
                .is_none_or(|e| e.iter().any(|x| x == engine));
            if applies { render.as_slice() } else { &[] }
        }
        other => std::slice::from_ref(other),
    })
}

/// A copy of what [`resolved`] gives.
pub fn resolve_conditionals(blocks: &[LayoutBlock], engine: &str) -> Vec<LayoutBlock> {
    resolved(blocks, engine).cloned().collect()
}

/// A UIKit surface: decides which block types render (§2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    Message,
    Modal,
    ContextualBar,
    Banner,
}

impl Surface {
    /// Whether this surface renders `block` (after conditional resolution).
    pub fn allows(self, block: &LayoutBlock) -> bool {
        use LayoutBlock as B;
        let common = matches!(
            block,
            B::Actions { .. }
                | B::Context { .. }
                | B::Divider { .. }
                | B::Image { .. }
                | B::Section { .. }
                | B::Preview(_)
        );
        common
            || match self {
                // `input` renders read-only in messages.
                Self::Message => matches!(
                    block,
                    B::VideoConf { .. } | B::Callout { .. } | B::InfoCard { .. } | B::Input { .. }
                ),
                Self::Modal => matches!(block, B::Input { .. } | B::Callout { .. }),
                Self::ContextualBar => matches!(
                    block,
                    B::Input { .. } | B::Callout { .. } | B::TabNavigation { .. }
                ),
                Self::Banner => matches!(block, B::Input { .. } | B::InfoCard { .. }),
            }
    }

    /// The blocks of `blocks` this surface renders: conditionals resolved for
    /// [`ENGINE`], disallowed and unknown blocks dropped, capped at the
    /// surface's [`Limits`] block count.
    pub fn renderable(self, blocks: &[LayoutBlock]) -> Vec<LayoutBlock> {
        let cap = match self {
            Self::Message => Limits::MESSAGE.blocks,
            _ => Limits::VIEW.blocks,
        };
        resolved(blocks, ENGINE)
            .filter(|b| self.allows(b))
            .take(cap)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::uikit::{decode_blocks, decode_view_blocks};
    use serde_json::json;

    fn opts(from: usize, n: usize) -> Vec<Value> {
        (from..from + n)
            .map(|i| json!({"text": format!("Option {i}"), "value": format!("v{i}")}))
            .collect()
    }

    /// The options of a select with those of its groups.
    fn counted(e: &Element) -> (usize, usize) {
        match e {
            Element::StaticSelect {
                options, groups, ..
            }
            | Element::MultiStaticSelect {
                options, groups, ..
            } => (
                options.len() + groups.iter().map(|g| g.options.len()).sum::<usize>(),
                groups.len(),
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn option_groups_count_together() {
        for kind in ["static_select", "multi_static_select"] {
            let groups: Vec<Value> = (0..30)
                .map(|g| json!({"label": "G", "options": opts(g * 100, 100)}))
                .collect();
            let v = json!({"type": kind, "options": opts(9_000, 50), "optionGroups": groups});
            assert_eq!(
                counted(&Element::from_value(&v)),
                (MAX_OPTIONS, 10),
                "{kind}"
            );
            let view = Element::from_value_with(&v, Limits::VIEW);
            assert_eq!(counted(&view), (3_050, 30), "{kind}");
            // Groups without options count too.
            let v = json!({"type": kind, "optionGroups": vec![json!({}); 5_000]});
            assert_eq!(
                counted(&Element::from_value(&v)),
                (0, MAX_OPTIONS),
                "{kind}"
            );
            // 600 time zones by region, or 300 members, stay whole.
            let zones: Vec<Value> = (0..10)
                .map(|g| json!({"label": "Region", "options": opts(g * 60, 60)}))
                .collect();
            let v = json!({"type": kind, "optionGroups": zones});
            assert_eq!(counted(&Element::from_value(&v)), (600, 10), "{kind}");
        }
    }

    #[test]
    fn initial_values_are_options_once() {
        let many: Vec<String> = (0..5_000).map(|i| format!("v{}", i % 4)).collect();
        let initial = |v: &Value| Element::from_value(v).initial_value();
        let v = json!({"type": "multi_static_select", "options": opts(0, 2),
            "optionGroups": [{"options": opts(2, 1)}], "initialValue": many});
        assert_eq!(initial(&v), Some(json!(["v0", "v1", "v2"])));
        let picked: Vec<Value> = many.iter().map(|v| json!({"value": v})).collect();
        for kind in ["checkbox", "toggle_switch", "multi_static_select"] {
            let v = json!({"type": kind, "options": opts(0, 3), "initialOptions": picked});
            assert_eq!(initial(&v), Some(json!(["v0", "v1", "v2"])), "{kind}");
            // The order is the app's; none is not the same as an empty list.
            let v = json!({"type": kind, "options": opts(0, 3),
                "initialOptions": [{"value": "v2"}, {"value": "v0"}]});
            assert_eq!(initial(&v), Some(json!(["v2", "v0"])), "{kind}");
            let v = json!({"type": kind, "options": opts(0, 3)});
            assert_eq!(initial(&v), None, "{kind}");
        }
        // One the list was too long to show stays selected.
        let last = format!("v{}", MAX_OPTIONS + 199);
        for lists in [
            json!({"options": opts(0, MAX_OPTIONS + 200)}),
            json!({"options": opts(0, 5), "optionGroups": [
                {"options": opts(5, MAX_OPTIONS)}, {"options": opts(MAX_OPTIONS + 5, 195)}]}),
        ] {
            let mut v = json!({"type": "multi_static_select", "initialValue": ["v5", last, "x"]});
            for (k, l) in lists.as_object().unwrap() {
                v[k] = l.clone();
            }
            let e = Element::from_value(&v);
            assert_eq!(e.initial_value(), Some(json!(["v5", last])));
            assert_eq!(counted(&e).0, MAX_OPTIONS);
            assert!(e.actionable().unwrap().options_cut);
        }
        let e = Element::from_value(&json!({"type": "checkbox", "options": opts(0, MAX_OPTIONS)}));
        assert!(!e.actionable().unwrap().options_cut);
        // A view's state goes back to its app as the app gave it.
        let v = json!({"type": "multi_static_select", "initialValue": ["b", "b", "gone"]});
        assert_eq!(
            Element::from_value_with(&v, Limits::VIEW).initial_value(),
            Some(json!(["b", "b", "gone"]))
        );
    }

    #[test]
    fn long_ids_make_an_element_inert() {
        let long = "i".repeat(MAX_ID_BYTES + 1);
        let fits = "i".repeat(MAX_ID_BYTES);
        let inert = |block: Value, element: Value| {
            let mut b = json!({"type": "actions", "elements": [element]});
            for (k, v) in block.as_object().unwrap() {
                b[k] = v.clone();
            }
            let e = decode_blocks(&json!([b]))[0].inherited_elements().remove(0);
            let a = e.actionable().unwrap().clone();
            for id in [a.app_id, a.block_id, Some(a.action_id)]
                .into_iter()
                .flatten()
            {
                assert!(
                    id.is_empty() || id == "own" || id == "blk" || id == fits,
                    "{id}"
                );
            }
            a.inert
        };
        let button = |k: &str, v: &str| {
            let mut e = json!({"type": "button"});
            e[k] = json!(v);
            e
        };
        for k in ["appId", "blockId", "actionId"] {
            assert!(inert(json!({"blockId": "blk"}), button(k, &long)), "{k}");
            assert!(!inert(json!({"blockId": "blk"}), button(k, &fits)), "{k}");
        }
        for k in ["appId", "blockId"] {
            let mut block = json!({});
            block[k] = json!(long);
            assert!(inert(block.clone(), button("actionId", "own")), "{k}");
            // An element with ids of its own does not need the block's.
            let own = json!({"type": "button", "appId": "own", "blockId": "own"});
            assert!(!inert(block, own), "{k}");
        }
        let view = decode_view_blocks(&json!([
            {"type": "actions", "blockId": long, "elements": [button("actionId", &long)]}
        ]));
        let e = view[0].inherited_elements().remove(0);
        assert_eq!(e.action_id(), Some(long.as_str()));
        assert!(!e.actionable().unwrap().inert);
    }

    #[test]
    fn confirmations_and_previews_are_cut() {
        let long = "x".repeat(100_000);
        let v = json!({"type": "button", "confirm": {"title": long, "text": long,
            "confirm": long, "deny": {"type": "plain_text", "text": "No",
                "i18n": {"key": "deny", "args": {"name": long}}}}});
        let c = Element::from_value(&v)
            .actionable()
            .unwrap()
            .confirm
            .clone();
        let c = c.unwrap();
        assert_eq!(c.title.text.chars().count(), MAX_CONFIRM_LABEL);
        assert_eq!(c.confirm.text.chars().count(), MAX_CONFIRM_LABEL);
        assert_eq!(c.text.text.chars().count(), MAX_CONFIRM_TEXT);
        assert!(c.text.text.ends_with('…'));
        assert_eq!((c.deny.text.as_str(), c.deny.i18n), ("No", None));
        // One that fits is kept as it is, its translation too.
        let whole = json!({"title": "ы".repeat(MAX_CONFIRM_LABEL),
            "text": {"type": "mrkdwn", "text": "*Sure?*",
                "i18n": {"key": "sure", "args": {"name": "Ann"}}}});
        let v = json!({"type": "button", "confirm": whole});
        for lim in [Limits::MESSAGE, Limits::VIEW] {
            let e = Element::from_value_with(&v, lim);
            let c = e.actionable().unwrap().confirm.clone().unwrap();
            assert_eq!(c.title.text.chars().count(), MAX_CONFIRM_LABEL);
            assert_eq!(c.text, TextObject::from_value(&whole["text"]).unwrap());
        }
        let blocks = decode_blocks(&json!([
            {"type": "preview", "title": vec!["t"; 5_000], "description": vec!["d"; 5_000]}
        ]));
        let LayoutBlock::Preview(p) = &blocks[0] else {
            panic!()
        };
        assert_eq!(p.title.len(), MAX_PREVIEW_LINES);
        assert_eq!(p.description.len(), MAX_PREVIEW_LINES);
    }
}
