//! Element widgets (docs/uikit.md §2.4). Each is a function of the element,
//! its current value, its loading/error state and the surface scratch; the
//! value it sends is exactly what the web sends.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::i18n::t;
use chrono::{Datelike, NaiveDate};
use iced::widget::{
    Column, button, checkbox, column, container, mouse_area, row, scrollable, space, text_editor,
    text_input, toggler,
};
use iced::{Alignment, Element, Length, Theme, border};
use rocketchat::uikit::{
    Actionable, Element as El, Icon as UiIcon, OptionGroup, TextObject, UiOption,
};
use rustket_core::room_list::Avatar;
use rustket_core::uikit::Permit;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold, radius_md, radius_sm,
    tokens,
};
use rustket_ui::widget::{
    AvatarShape, ButtonKind, ButtonSize, MenuEntry, MenuItem, Placement, TooltipPosition,
    action_button, avatar, ellipsis, icon_button_with, multiline, popover, scrolling_menu,
    shown_label, text, tooltip,
};
use serde_json::Value;

use super::render::{Ctx, Env, square_image};
use super::{Link, Shared, Typed, UiKitMsg, link, text as tx};
use crate::room::render::fold::BLOCK_COST;

/// Multiline inputs of the modal (`text_editor` contents by scratch key).
pub type Editors = HashMap<String, text_editor::Content>;

/// Width of a select / picker that does not grow.
const FIELD_WIDTH: f32 = 220.0;
/// Most height of an open list of options; a longer one scrolls.
const LIST_HEIGHT: f32 = 320.0;
/// Most points of a linear scale.
const MAX_SCALE_POINTS: i64 = rocketchat::uikit::blocks::MAX_SCALE_POINTS;
/// What a point of a linear scale takes from a message's budget.
const SCALE_POINT_COST: usize = 10;
/// Most characters of a select's trigger, which shows one line of them.
const TRIGGER_CHARS: usize = 512;
/// Most characters of an icon button's label in its tooltip.
const TIP_CHARS: usize = 255;

type W = Element<'static, UiKitMsg>;

fn width(grow: bool) -> Length {
    if grow {
        Length::Fill
    } else {
        Length::Fixed(FIELD_WIDTH)
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// What the options of `a` share; `None`: it takes no input.
fn shared(env: &Env<'_>, a: &Actionable, ctx: Ctx) -> Option<Arc<Shared>> {
    env.enabled(a, ctx).then(|| {
        Arc::new(Shared {
            req: env.req(a, None),
            emit: env.emits(a, ctx),
            confirm: a.confirm.clone(),
        })
    })
}

/// Picking `value` from the list that shares `from`.
fn pick(from: Option<&Arc<Shared>>, value: impl Into<String>) -> Option<UiKitMsg> {
    from.map(|from| UiKitMsg::Pick {
        from: from.clone(),
        value: value.into(),
        url: None,
    })
}

/// Toggling `option` in the selection `shown`; `whole`: an action carries the
/// new selection, not the option.
fn toggle(
    from: Option<&Arc<Shared>>,
    shown: &Arc<Vec<String>>,
    option: &str,
    whole: bool,
) -> Option<UiKitMsg> {
    from.map(|from| UiKitMsg::Toggle {
        from: from.clone(),
        shown: shown.clone(),
        option: option.to_owned(),
        whole,
    })
}

/// Says that a list has more options than were decoded.
fn cut_note(a: &Actionable, shown: usize) -> Option<String> {
    a.options_cut
        .then(|| t!("uikit.options_cut", count = shown).into_owned())
}

fn note(s: String) -> W {
    container(text(s).size(TEXT_CAPTION).style(style::text_hint))
        .padding([SPACE_1, SPACE_2])
        .into()
}

/// The message a change of `a` publishes: an emitting change needs the trust
/// rule's blessing; a store-only one always goes through.
fn change(env: &Env<'_>, a: &Actionable, ctx: Ctx, value: Option<Value>) -> Option<UiKitMsg> {
    if !env.enabled(a, ctx) {
        return None;
    }
    Some(UiKitMsg::Change {
        req: env.req(a, value),
        emit: env.emits(a, ctx),
        confirm: a.confirm.clone().map(Box::new),
    })
}

/// One element; `None` for elements this context does not render.
pub fn element<'e>(
    env: &Env<'_>,
    editors: Option<&'e Editors>,
    e: &El,
    ctx: Ctx,
    grow: bool,
) -> Option<Element<'e, UiKitMsg>> {
    if !env.charge(BLOCK_COST) {
        return None;
    }
    let w: W = match e {
        El::Button {
            a,
            text: label,
            url,
            value,
            style: st,
            ..
        } => button_el(
            env,
            a,
            label,
            url.as_deref(),
            value.as_deref(),
            st.as_deref(),
            ctx,
        ),
        El::Overflow { a, options } => overflow(env, a, options, ctx),
        El::StaticSelect {
            a,
            placeholder,
            options,
            groups,
            ..
        } => select(env, e, a, placeholder.as_ref(), options, groups, ctx, grow),
        El::MultiStaticSelect {
            a,
            placeholder,
            options,
            groups,
            ..
        } => multi_select(env, e, a, placeholder.as_ref(), options, groups, ctx, grow),
        El::UsersSelect {
            a,
            placeholder,
            multi,
        } => people_select(env, e, a, placeholder.as_ref(), *multi, true, ctx, grow),
        // The web renders no placeholder for channel selects (§2.1).
        El::ChannelsSelect { a, multi, .. } => {
            people_select(env, e, a, None, *multi, false, ctx, grow)
        }
        El::DatePicker { a, placeholder, .. } => {
            date_picker(env, e, a, placeholder.as_ref(), ctx, grow)
        }
        El::TimePicker { a, placeholder, .. } => {
            time_picker(env, e, a, placeholder.as_ref(), ctx, grow)
        }
        El::PlainTextInput {
            a,
            placeholder,
            multiline,
            ..
        } => {
            if *multiline && let Some(content) = editors.and_then(|m| m.get(&env.key(a))) {
                return Some(editor(env, a, content, placeholder.as_ref(), ctx));
            }
            text_field(env, e, a, placeholder.as_ref(), *multiline, ctx)
        }
        El::LinearScale {
            a,
            min,
            max,
            pre,
            post,
            ..
        } => linear_scale(env, e, a, *min, *max, pre.as_ref(), post.as_ref(), ctx),
        El::Checkbox { a, options, .. } => checks(env, e, a, options, ctx, false),
        El::ToggleSwitch { a, options, .. } => checks(env, e, a, options, ctx, true),
        El::RadioButton { a, options, .. } => radios(env, e, a, options, ctx),
        El::Image {
            image_url,
            alt_text,
        } => match ctx {
            Ctx::Section => square_image(env, image_url, alt_text, 88.0),
            _ => return None,
        },
        El::Icon(i) => icon(i),
        El::IconButton {
            a,
            icon: i,
            url,
            value,
            ..
        } => icon_button_el(env, e, a, i, url.as_deref(), value.as_deref(), ctx),
        El::ConversationsSelect { .. } | El::Tab { .. } | El::Text(_) | El::Unknown(_) => {
            return None;
        }
    };
    // Half a label can say something else than the whole one: an element that
    // does not fit is left out. A list shows its options up to there.
    let list = matches!(
        e,
        El::Checkbox { .. } | El::ToggleSwitch { .. } | El::RadioButton { .. }
    );
    (list || !env.is_cut()).then_some(w)
}

fn button_el(
    env: &Env<'_>,
    a: &Actionable,
    label: &TextObject,
    url: Option<&str>,
    value: Option<&str>,
    st: Option<&str>,
    ctx: Ctx,
) -> W {
    let link = url.and_then(link);
    let on = press(env, a, ctx, link.as_ref(), url.is_some(), value);
    let kind = match st {
        Some("primary") => ButtonKind::Primary,
        Some("danger") => ButtonKind::Danger,
        _ => ButtonKind::Secondary,
    };
    let mut b = action_button(kind, tx::label(env, label, None), on)
        .size(ButtonSize::Small)
        .loading(env.loading(a));
    if link.is_some() {
        b = b.icon(Icon::ExternalLink);
    }
    let tip = with_app(env, a, ctx, link.map(|l| l.host).unwrap_or_default());
    tipped(b.into(), tip)
}

/// `tip` of a button and, in a message, the app that gets the click: the
/// label is the word of whoever wrote the message.
pub(super) fn with_app(env: &Env<'_>, a: &Actionable, ctx: Ctx, tip: String) -> String {
    let sends = env.msg.is_some()
        && !env.disabled
        && !a.inert
        && env.emits(a, ctx)
        && env.permit(a, false) == Permit::Emit;
    let app = env.req(a, None).app_id.filter(|_| sends);
    let Some(app) = app else {
        return tip;
    };
    let app = super::controller::ask::app_label(env.rc.workspace, &app);
    let to = t!("uikit.goes_to", app = app.as_str());
    if tip.is_empty() {
        to.into_owned()
    } else {
        format!("{tip}\n{to}")
    }
}

fn tipped(el: W, tip: String) -> W {
    if tip.is_empty() {
        el
    } else {
        tooltip(el, tip, TooltipPosition::Top)
    }
}

/// What pressing a button / icon button publishes (§2.4, §3.2): a URL
/// button sends no `value`, a button without `value` sends `""`.
fn press(
    env: &Env<'_>,
    a: &Actionable,
    ctx: Ctx,
    link: Option<&Link>,
    has_url: bool,
    value: Option<&str>,
) -> Option<UiKitMsg> {
    if env.disabled || a.inert || env.loading(a) {
        return None;
    }
    let value = (!has_url).then(|| Value::String(value.unwrap_or_default().to_owned()));
    let open = link.map(Link::open);
    if !env.emits(a, ctx) {
        // Context-block buttons only touch view state (nothing in messages).
        return match (&env.state, open) {
            (_, Some(o)) => Some(o),
            (Some(_), None) => Some(UiKitMsg::Change {
                req: env.req(a, value),
                emit: false,
                confirm: None,
            }),
            (None, None) => None,
        };
    }
    match env.permit(a, link.is_some()) {
        Permit::Emit => {
            let mut req = env.req(a, value);
            req.url = link.map(|l| l.url.to_string());
            Some(UiKitMsg::Change {
                req,
                emit: true,
                confirm: a.confirm.clone().map(Box::new),
            })
        }
        Permit::OpenUrlOnly => open,
        Permit::Local | Permit::Disabled => None,
    }
}

/// The items of an open overflow menu.
pub(super) fn overflow_entries(
    env: &Env<'_>,
    a: &Actionable,
    options: &[UiOption],
    ctx: Ctx,
) -> Vec<MenuEntry<UiKitMsg>> {
    let from = shared(env, a, ctx);
    options
        .iter()
        .map(|o| {
            let link = o.url.as_deref().and_then(link);
            let on = from.as_ref().map(|from| UiKitMsg::Pick {
                from: from.clone(),
                value: o.value.clone(),
                url: link.as_ref().map(|l| l.url.clone()),
            });
            let item = MenuItem::new(tx::option(env, &o.text), UiKitMsg::Popover(None))
                .disabled(on.is_none());
            let item = match on {
                Some(on) => MenuItem {
                    on_select: on,
                    ..item
                },
                None => item,
            };
            match link {
                Some(l) => item.icon(Icon::ExternalLink).detail(l.host).into(),
                None => item.into(),
            }
        })
        .collect()
}

fn overflow(env: &Env<'_>, a: &Actionable, options: &[UiOption], ctx: Ctx) -> W {
    let key = env.key(a);
    let open = env.opens(&key);
    let enabled = env.enabled(a, ctx);
    let menu = if open {
        scrolling_menu(
            cut_note(a, options.len()),
            &overflow_entries(env, a, options, ctx),
            LIST_HEIGHT,
        )
    } else {
        space().into()
    };
    let trigger = icon_button_with(
        Icon::EllipsisVertical,
        enabled.then(|| UiKitMsg::Popover((!open).then(|| key.clone()))),
        t!("uikit.more").into_owned(),
        open,
        28.0,
    );
    popover(
        trigger,
        menu,
        open,
        Placement::BelowEnd,
        UiKitMsg::Popover(None),
    )
}

/// The trigger of a select: current text (or placeholder) and a chevron.
fn select_trigger(
    env: &Env<'_>,
    label: Option<String>,
    placeholder: Option<&TextObject>,
    error: bool,
    on: Option<UiKitMsg>,
    grow: bool,
) -> W {
    let shown = label.is_some();
    let label = match (label, placeholder) {
        (Some(l), _) => env.take(&l).to_owned(),
        (None, Some(p)) => tx::line(env, p, None),
        (None, None) => String::new(),
    };
    let content = row![
        ellipsis(label)
            .size(TEXT_BODY)
            .width(Length::Fill)
            .style(move |th: &Theme| Some(if shown {
                tokens(th).text_primary
            } else {
                tokens(th).text_hint
            })),
        icon::sized(Icon::ChevronDown, 14.0),
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    button(content)
        .width(width(grow))
        .padding([6, 10])
        .style(move |th: &Theme, st| {
            let mut s = style::button_secondary(th, st);
            if error {
                s.border = s.border.color(tokens(th).danger);
            }
            s
        })
        .on_press_maybe(on)
        .into()
}

/// The options of a select with those of its groups.
fn all_options<'o>(
    options: &'o [UiOption],
    groups: &'o [OptionGroup],
) -> impl Iterator<Item = &'o UiOption> {
    options
        .iter()
        .chain(groups.iter().flat_map(|g| g.options.iter()))
}

/// The labels of the selected options, as much of them as a trigger can show.
fn selected_labels(
    env: &Env<'_>,
    options: &[UiOption],
    groups: &[OptionGroup],
    selected: &[String],
) -> Option<String> {
    let mut by_value: HashMap<&str, &UiOption> = HashMap::new();
    for o in all_options(options, groups) {
        by_value.entry(&o.value).or_insert(o);
    }
    let mut out: Option<String> = None;
    let mut chars = 0;
    for o in selected.iter().filter_map(|v| by_value.get(v.as_str())) {
        let s = out.get_or_insert_default();
        if chars > 0 {
            s.push_str(", ");
        }
        let label = tx::option(env, &o.text);
        s.push_str(&label);
        chars += label.chars().count() + 2;
        if chars > TRIGGER_CHARS {
            break;
        }
    }
    out
}

/// The filterable option list of an open select.
fn option_list(
    env: &Env<'_>,
    a: &Actionable,
    options: &[UiOption],
    groups: &[OptionGroup],
    selected: &BTreeSet<&str>,
    pick: impl Fn(&str) -> Option<UiKitMsg>,
) -> W {
    let filter = env.scratch().filter.to_lowercase();
    let mut list: Column<'static, UiKitMsg> = column![].spacing(0);
    let mut any = false;
    let mut push = |list: Column<'static, UiKitMsg>, o: &UiOption| -> Column<'static, UiKitMsg> {
        let label = tx::option(env, &o.text);
        if !filter.is_empty() && !label.to_lowercase().contains(&filter) {
            return list;
        }
        any = true;
        let is_sel = selected.contains(o.value.as_str());
        let mut r = row![ellipsis(label).size(TEXT_BODY).width(Length::Fill)]
            .spacing(SPACE_2)
            .align_y(Alignment::Center);
        if is_sel {
            r = r.push(icon::sized(Icon::Check, 14.0));
        }
        list.push(
            button(r)
                .width(Length::Fill)
                .padding([6, 8])
                .style(style::button_menu_item(false))
                .on_press_maybe(pick(&o.value)),
        )
    };
    for o in options {
        list = push(list, o);
    }
    for g in groups {
        list = list.push(
            container(
                text(tx::option(env, &g.label))
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
            )
            .padding([SPACE_1, SPACE_2]),
        );
        for o in &g.options {
            list = push(list, o);
        }
    }
    if !any {
        list = list.push(
            container(
                text(t!("uikit.no_options").into_owned())
                    .size(TEXT_SMALL)
                    .style(style::text_hint),
            )
            .padding(SPACE_2),
        );
    }
    // Above the list, which takes the height that is left.
    let cut = cut_note(a, all_options(options, groups).count()).map(note);
    let filter_field = text_input(&t!("uikit.filter"), &env.scratch().filter)
        .on_input(UiKitMsg::Filter)
        .size(TEXT_SMALL)
        .padding([4, 8])
        .style(style::text_input);
    container(
        column![filter_field]
            .push(cut)
            .push(
                scrollable(list)
                    .height(Length::Shrink)
                    .style(style::scrollable),
            )
            .spacing(SPACE_1),
    )
    .padding(SPACE_1)
    .width(FIELD_WIDTH + 40.0)
    .max_height(LIST_HEIGHT)
    .style(style::container_popover)
    .into()
}

#[allow(clippy::too_many_arguments)]
fn select(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    options: &[UiOption],
    groups: &[OptionGroup],
    ctx: Ctx,
    grow: bool,
) -> W {
    let key = env.key(a);
    let open = env.opens(&key);
    let current = string(env.value(e).as_ref());
    let label = all_options(options, groups)
        .find(|o| current.as_deref() == Some(o.value.as_str()))
        .map(|o| tx::option(env, &o.text));
    let trigger = select_trigger(
        env,
        label,
        placeholder,
        env.error(&a.action_id).is_some(),
        env.enabled(a, ctx)
            .then(|| UiKitMsg::Popover((!open).then(|| key.clone()))),
        grow,
    );
    let popup = if open {
        let selected: BTreeSet<&str> = current.as_deref().into_iter().collect();
        let from = shared(env, a, ctx);
        option_list(env, a, options, groups, &selected, |v| {
            pick(from.as_ref(), v)
        })
    } else {
        space().into()
    };
    popover(
        trigger,
        popup,
        open,
        Placement::BelowStart,
        UiKitMsg::Popover(None),
    )
}

#[allow(clippy::too_many_arguments)]
fn multi_select(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    options: &[UiOption],
    groups: &[OptionGroup],
    ctx: Ctx,
    grow: bool,
) -> W {
    // The `#multi` suffix keeps the list open while toggling.
    let key = format!("{}#multi", env.key(a));
    let open = env.opens(&key);
    let current = strings(env.value(e).as_ref());
    let trigger = select_trigger(
        env,
        selected_labels(env, options, groups, &current),
        placeholder,
        env.error(&a.action_id).is_some(),
        env.enabled(a, ctx)
            .then(|| UiKitMsg::Popover((!open).then(|| key.clone()))),
        grow,
    );
    let popup = if open {
        let shown = Arc::new(current);
        let selected: BTreeSet<&str> = shown.iter().map(String::as_str).collect();
        let from = shared(env, a, ctx);
        option_list(env, a, options, groups, &selected, |v| {
            toggle(from.as_ref(), &shown, v, true)
        })
    } else {
        space().into()
    };
    popover(
        trigger,
        popup,
        open,
        Placement::BelowStart,
        UiKitMsg::Popover(None),
    )
}

fn small_avatar(env: &Env<'_>, av: &Avatar, name: &str) -> W {
    let src = env
        .rc
        .images
        .avatar(env.rc.server_id, env.rc.server, av, name);
    avatar(src, 20.0, AvatarShape::Rounded).into()
}

fn chip_x(label: String, on: Option<UiKitMsg>) -> W {
    container(
        row![
            text(label).size(TEXT_SMALL),
            button(icon::sized(Icon::X, 12.0))
                .padding(0)
                .style(style::button_bare)
                .on_press_maybe(on),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center),
    )
    .padding([2, 6])
    .style(|th: &Theme| {
        let t = tokens(th);
        container::Style {
            background: Some(t.surface_sunken.into()),
            border: border::rounded(radius_sm()).width(1).color(t.border),
            ..container::Style::default()
        }
    })
    .into()
}

/// Users / channels autocomplete (FORM context only, §2.5): values are
/// usernames / room ids.
#[allow(clippy::too_many_arguments)]
fn people_select(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    multi: bool,
    users: bool,
    ctx: Ctx,
    grow: bool,
) -> W {
    let key = env.key(a);
    let s = env.scratch();
    let enabled = env.enabled(a, ctx);
    let current = strings(env.value(e).as_ref());
    let label_of = |v: &str| {
        s.labels
            .get(&format!("{key}|{v}"))
            .cloned()
            .unwrap_or_else(|| v.to_owned())
    };
    let query = s.texts.get(&key).cloned().unwrap_or_default();
    let field = text_input(
        &shown_label(placeholder.map_or("", |p| env.take(tx::clip(&p.text)))),
        &query,
    )
    .on_input_maybe(enabled.then(|| {
        let req = env.req(a, None);
        move |text| UiKitMsg::Query {
            req: req.clone(),
            text,
            users,
        }
    }))
    .size(TEXT_BODY)
    .padding([6, 10])
    .width(width(grow))
    .style(if env.error(&a.action_id).is_some() {
        style::text_input_error
    } else {
        style::text_input
    });
    let suggestions = s
        .suggestions
        .get(&key)
        .filter(|_| env.opens(&key))
        .cloned()
        .unwrap_or_default();
    let open = !suggestions.is_empty();
    let mut list: Column<'static, UiKitMsg> = column![].spacing(0);
    for sug in suggestions {
        let value = if multi {
            let mut next = current.clone();
            if !next.contains(&sug.value) {
                next.push(sug.value.clone());
            }
            Value::Array(next.into_iter().map(Value::String).collect())
        } else {
            Value::String(sug.value.clone())
        };
        let mut r = row![].spacing(SPACE_2).align_y(Alignment::Center);
        if let Some(av) = &sug.avatar {
            r = r.push(small_avatar(env, av, &sug.label));
        }
        r = r.push(ellipsis(sug.label.clone()).size(TEXT_BODY));
        if let Some(d) = &sug.detail {
            r = r.push(text(d.clone()).size(TEXT_CAPTION).style(style::text_hint));
        }
        list = list.push(
            button(r)
                .width(Length::Fill)
                .padding([6, 8])
                .style(style::button_menu_item(false))
                .on_press_maybe(change(env, a, ctx, Some(value))),
        );
    }
    let popup = container(scrollable(list).style(style::scrollable))
        .padding(SPACE_1)
        .width(FIELD_WIDTH + 40.0)
        .max_height(280)
        .style(style::container_popover);
    let mut col = column![popover(
        field,
        popup,
        open,
        Placement::BelowStart,
        UiKitMsg::Popover(None)
    )]
    .spacing(SPACE_1);
    if !current.is_empty() {
        let mut chips = row![].spacing(SPACE_1);
        for v in &current {
            let rest: Vec<Value> = current
                .iter()
                .filter(|x| *x != v)
                .cloned()
                .map(Value::String)
                .collect();
            let remove = multi
                .then(|| change(env, a, ctx, Some(Value::Array(rest))))
                .flatten();
            let label = label_of(v);
            let el: W = if multi {
                chip_x(label, remove)
            } else {
                let av = if users {
                    Avatar::User {
                        username: v.clone(),
                    }
                } else {
                    Avatar::Room {
                        rid: v.clone(),
                        etag: None,
                    }
                };
                row![small_avatar(env, &av, &label), text(label).size(TEXT_SMALL)]
                    .spacing(SPACE_1)
                    .align_y(Alignment::Center)
                    .into()
            };
            chips = chips.push(el);
        }
        col = col.push(chips.wrap());
    }
    col.into()
}

/// Empty, or text that parses as a value of `kind`.
fn typed_valid(text: &str, kind: Typed) -> bool {
    text.trim().is_empty()
        || match kind {
            Typed::Date => parse_date(text).is_some(),
            Typed::Month => true,
            _ => parse_time(text).is_some(),
        }
}

/// Valid, or a beginning of a valid value of `kind` (still being typed): only
/// text that cannot become valid is marked as an error.
pub(super) fn typed_plausible(text: &str, kind: Typed) -> bool {
    if typed_valid(text, kind) {
        return true;
    }
    let templates: &[&str] = match kind {
        Typed::Date => &["2000-01-01", "2000-01-10"],
        Typed::Month => return true,
        _ => &["00:00"],
    };
    let text = text.trim();
    templates.iter().any(|t| {
        t.get(text.len()..)
            .filter(|rest| !rest.is_empty())
            .is_some_and(|rest| typed_valid(&format!("{text}{rest}"), kind))
    })
}

/// What the text field `key` shows: the reader's own text, else `value`. Only
/// a value the message brought is taken from its budget.
fn field_text(env: &Env<'_>, key: &str, value: Option<String>) -> String {
    let s = env.scratch();
    if let Some(typed) = s.texts.get(key) {
        return typed.clone();
    }
    let value = value.unwrap_or_default();
    if s.values.contains_key(key) {
        return value;
    }
    env.take(&value).to_owned()
}

/// A text field that turns valid typed text into a value (date / time).
#[allow(clippy::too_many_arguments)]
fn typed_field(
    env: &Env<'_>,
    a: &Actionable,
    current: Option<String>,
    placeholder: String,
    kind: Typed,
    ctx: Ctx,
    grow: bool,
    picker: (Icon, String, Option<W>),
) -> W {
    let key = env.key(a);
    let shown = field_text(env, &key, current);
    let enabled = env.enabled(a, ctx);
    let emit = env.emits(a, ctx);
    let field = text_input(&placeholder, &shown)
        .on_input_maybe(enabled.then(|| {
            let req = env.req(a, None);
            move |text| UiKitMsg::Typing {
                req: req.clone(),
                text,
                emit,
                kind,
            }
        }))
        .size(TEXT_BODY)
        .padding([6, 10])
        .width(Length::Fill)
        .style(
            if env.error(&a.action_id).is_some() || !typed_plausible(&shown, kind) {
                style::text_input_error
            } else {
                style::text_input
            },
        );
    let (ic, pkey, popup) = picker;
    let open = popup.is_some();
    let toggle = icon_button_with(
        ic,
        enabled.then(|| UiKitMsg::Popover((!open).then(|| pkey.clone()))),
        String::new(),
        open,
        30.0,
    );
    let r = row![
        field,
        popover(
            toggle,
            popup.unwrap_or_else(|| space().into()),
            open,
            Placement::BelowEnd,
            UiKitMsg::Popover(None)
        )
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    container(r).width(width(grow)).into()
}

fn date_picker(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    ctx: Ctx,
    grow: bool,
) -> W {
    let current = string(env.value(e).as_ref());
    let key = env.key(a);
    let month_key = format!("{key}#month");
    let picked = current
        .as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    let month = env
        .scratch()
        .texts
        .get(&month_key)
        .and_then(|m| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok())
        .or_else(|| picked.and_then(|d| d.with_day(1)))
        .unwrap_or_else(|| {
            let today = chrono::Local::now().date_naive();
            today.with_day(1).unwrap_or(today)
        });
    let placeholder = placeholder
        .map(|p| tx::line(env, p, None))
        .unwrap_or_else(|| "YYYY-MM-DD".into());
    let popup_key = format!("{key}#cal");
    let popup = env
        .opens(&popup_key)
        .then(|| calendar(env, a, ctx, month, picked));
    typed_field(
        env,
        a,
        current,
        placeholder,
        Typed::Date,
        ctx,
        grow,
        (Icon::Calendar, popup_key, popup),
    )
}

/// Month grid of a date picker.
fn calendar(
    env: &Env<'_>,
    a: &Actionable,
    ctx: Ctx,
    month: NaiveDate,
    picked: Option<NaiveDate>,
) -> W {
    let nav = |m: Option<NaiveDate>, ic: Icon| -> W {
        let msg = m.map(|m| UiKitMsg::Typing {
            req: env.req(a, None),
            text: m.format("%Y-%m").to_string(),
            emit: false,
            kind: Typed::Month,
        });
        icon_button_with(ic, msg, String::new(), false, 26.0)
    };
    let prev = month.checked_sub_months(chrono::Months::new(1));
    let next = month.checked_add_months(chrono::Months::new(1));
    let head = row![
        nav(prev, Icon::ChevronLeft),
        text(month_title(month))
            .size(TEXT_SMALL)
            .font(font_semibold())
            .width(Length::Fill)
            .align_x(Alignment::Center),
        nav(next, Icon::ChevronRight),
    ]
    .align_y(Alignment::Center);
    let weekdays = t!("uikit.weekdays");
    let header: Vec<W> = weekdays
        .split_whitespace()
        .map(|d| {
            text(d.to_owned())
                .size(TEXT_CAPTION)
                .style(style::text_hint)
                .width(30)
                .align_x(Alignment::Center)
                .into()
        })
        .collect();
    let from = shared(env, a, ctx);
    let mut grid = column![row(header).spacing(2)].spacing(2);
    let offset = month.weekday().num_days_from_monday();
    let mut day = month;
    let mut cells: Vec<W> = (0..offset)
        .map(|_| space().width(30).height(26).into())
        .collect();
    while day.month() == month.month() {
        let d = day;
        let sel = picked == Some(d);
        let label = text(d.day().to_string())
            .size(TEXT_SMALL)
            .align_x(Alignment::Center);
        cells.push(
            button(container(label).center_x(Length::Fill))
                .width(30)
                .height(26)
                .padding([4, 0])
                .style(if sel {
                    style::button_primary
                } else {
                    style::button_ghost
                })
                .on_press_maybe(pick(from.as_ref(), d.format("%Y-%m-%d").to_string()))
                .into(),
        );
        match day.succ_opt() {
            Some(n) => day = n,
            None => break,
        }
    }
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        let week: Vec<W> = cells.by_ref().take(7).collect();
        grid = grid.push(row(week).spacing(2));
    }
    // Seven 30 px columns 2 px apart.
    container(
        column![head, grid]
            .spacing(SPACE_1)
            .width(7.0 * 30.0 + 6.0 * 2.0),
    )
    .padding(SPACE_2)
    .style(style::container_popover)
    .into()
}

/// "November 2026" in the UI language.
fn month_title(month: NaiveDate) -> String {
    let names = t!("uikit.months");
    let index = usize::try_from(month.month0()).unwrap_or_default();
    match names.split_whitespace().nth(index) {
        Some(name) => format!("{name} {}", month.year()),
        None => month.format("%Y-%m").to_string(),
    }
}

/// The hours and minutes of a time picker.
fn clock(env: &Env<'_>, a: &Actionable, ctx: Ctx, current: Option<&str>) -> W {
    let (h, m) = current.and_then(parse_time).unwrap_or((0, 0));
    let from = shared(env, a, ctx);
    let cell = |label: String, value: String, sel: bool| -> W {
        button(text(label).size(TEXT_SMALL))
            .width(34)
            .padding([3, 6])
            .style(if sel {
                style::button_primary
            } else {
                style::button_ghost
            })
            .on_press_maybe(pick(from.as_ref(), value))
            .into()
    };
    let has = current.is_some();
    let hours: Vec<W> = (0..24)
        .map(|x| cell(format!("{x:02}"), format!("{x:02}:{m:02}"), has && x == h))
        .collect();
    let minutes: Vec<W> = (0..12)
        .map(|i| i * 5)
        .map(|x| cell(format!(":{x:02}"), format!("{h:02}:{x:02}"), has && x == m))
        .collect();
    let grid = |cells: Vec<W>| -> W {
        let mut col = column![].spacing(2);
        let mut it = cells.into_iter().peekable();
        while it.peek().is_some() {
            col = col.push(row(it.by_ref().take(6).collect::<Vec<_>>()).spacing(2));
        }
        col.into()
    };
    container(column![grid(hours), grid(minutes)].spacing(SPACE_2))
        .padding(SPACE_2)
        .style(style::container_popover)
        .into()
}

fn time_picker(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    ctx: Ctx,
    grow: bool,
) -> W {
    let current = string(env.value(e).as_ref());
    let key = env.key(a);
    let popup_key = format!("{key}#time");
    let popup = env
        .opens(&popup_key)
        .then(|| clock(env, a, ctx, current.as_deref()));
    let placeholder = placeholder
        .map(|p| tx::line(env, p, None))
        .unwrap_or_else(|| "HH:MM".into());
    typed_field(
        env,
        a,
        current,
        placeholder,
        Typed::Time,
        ctx,
        grow,
        (Icon::Clock, popup_key, popup),
    )
}

/// `HH:MM` (24 h) → (hour, minute).
pub fn parse_time(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.trim().split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// A valid `YYYY-MM-DD`.
pub fn parse_date(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 10)
        .then(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .flatten()
        .map(|d| d.format("%Y-%m-%d").to_string())
}

fn dispatches(a: &Actionable, ctx: Ctx) -> bool {
    a.dispatches_on_character() || matches!(ctx, Ctx::Action | Ctx::Section)
}

fn text_field(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    placeholder: Option<&TextObject>,
    multiline: bool,
    ctx: Ctx,
) -> W {
    let key = env.key(a);
    let value = if env.state.is_some() {
        string(env.value(e).as_ref()).unwrap_or_default()
    } else {
        field_text(env, &key, string(env.value(e).as_ref()))
    };
    let dispatch = dispatches(a, ctx);
    // Typing never waits for the app (`on_character_entered` inputs are not
    // disabled while a request runs).
    let enabled = !env.disabled && !a.inert;
    let req = env.req(a, None);
    let mut field = text_input(
        &placeholder
            .map(|p| tx::line(env, p, None))
            .unwrap_or_default(),
        &value,
    )
    .id(iced::widget::Id::from(key))
    .on_input_maybe(enabled.then_some(move |text| {
        UiKitMsg::Text {
            req: req.clone(),
            dispatch,
        }
        .with_text(text)
    }))
    .size(TEXT_BODY)
    .padding(if multiline { [10, 10] } else { [6, 10] })
    .style(if env.error(&a.action_id).is_some() {
        style::text_input_error
    } else {
        style::text_input
    });
    if env.submits && !multiline {
        field = field.on_submit(UiKitMsg::Submit(env.surface.clone()));
    }
    field.into()
}

impl UiKitMsg {
    /// A `Text` message with the typed text as its value.
    fn with_text(mut self, text: String) -> Self {
        if let UiKitMsg::Text { req, .. } = &mut self {
            req.value = Some(Value::String(text));
        }
        self
    }
}

fn editor<'e>(
    env: &Env<'_>,
    a: &Actionable,
    content: &'e text_editor::Content,
    placeholder: Option<&TextObject>,
    ctx: Ctx,
) -> Element<'e, UiKitMsg> {
    let req = env.req(a, None);
    let dispatch = dispatches(a, ctx);
    let enabled = !env.disabled;
    let mut ed = multiline(content)
        .placeholder(
            placeholder
                .map(|p| tx::label(env, p, None))
                .unwrap_or_default(),
        )
        .height(Length::Fixed(132.0))
        .padding(10)
        .size(TEXT_BODY);
    if enabled {
        ed = ed.on_action(move |action| UiKitMsg::Editor {
            req: req.clone(),
            dispatch,
            action,
        });
    }
    ed.into()
}

#[allow(clippy::too_many_arguments)]
fn linear_scale(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    min: i64,
    max: i64,
    pre: Option<&TextObject>,
    post: Option<&TextObject>,
    ctx: Ctx,
) -> W {
    let current = string(env.value(e).as_ref()).and_then(|s| s.parse::<i64>().ok());
    let top = max.max(min).min(min.saturating_add(MAX_SCALE_POINTS - 1));
    let error = env.error(&a.action_id).is_some();
    let mut points = row![].spacing(SPACE_1);
    let from = shared(env, a, ctx);
    for n in min..=top {
        if !env.charge(SCALE_POINT_COST) {
            break;
        }
        let sel = current == Some(n);
        points = points.push(
            button(text(n.to_string()).size(TEXT_SMALL))
                .padding([4, 8])
                .style(move |th: &Theme, st| {
                    let mut s = if sel {
                        style::button_primary(th, st)
                    } else {
                        style::button_secondary(th, st)
                    };
                    if error && !sel {
                        s.border = s.border.color(tokens(th).danger);
                    }
                    s
                })
                .on_press_maybe(pick(from.as_ref(), n.to_string())),
        );
    }
    let mut r = row![].spacing(SPACE_2).align_y(Alignment::Center);
    if let Some(p) = pre {
        r = r.push(
            text(tx::label(env, p, None))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        );
    }
    r = r.push(points.wrap());
    if let Some(p) = post {
        r = r.push(
            text(tx::label(env, p, None))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        );
    }
    r.into()
}

/// Checkbox or toggle-switch list: the option label may be mrkdwn.
fn checks(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    options: &[UiOption],
    ctx: Ctx,
    switch: bool,
) -> W {
    let shown = Arc::new(strings(env.value(e).as_ref()));
    let selected: BTreeSet<&str> = shown.iter().map(String::as_str).collect();
    let from = shared(env, a, ctx);
    let mut col = column![].spacing(SPACE_1);
    for o in options {
        let label = tx::body(env, &o.text, None);
        if env.is_cut() {
            break;
        }
        let checked = selected.contains(o.value.as_str());
        let msg = toggle(from.as_ref(), &shown, &o.value, false);
        let control: W = if switch {
            let m = msg.clone();
            toggler(checked)
                .size(18)
                .on_toggle_maybe(m.map(|m| move |_| m.clone()))
                .style(style::toggler)
                .into()
        } else {
            let m = msg.clone();
            checkbox(checked)
                .size(16)
                .on_toggle_maybe(m.map(|m| move |_| m.clone()))
                .style(style::checkbox)
                .into()
        };
        let label = mouse_area(label);
        let label = match msg {
            Some(m) => label.on_press(m),
            None => label,
        };
        col = col.push(
            row![control, label]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
        );
    }
    end_list(env, a, col, options.len())
}

/// A list of all its options says when the app had more.
fn end_list(env: &Env<'_>, a: &Actionable, col: Column<'static, UiKitMsg>, n: usize) -> W {
    let cut = cut_note(a, n).filter(|_| !env.is_cut());
    col.push(cut.map(note)).into()
}

fn radios(env: &Env<'_>, e: &El, a: &Actionable, options: &[UiOption], ctx: Ctx) -> W {
    let current = string(env.value(e).as_ref());
    let from = shared(env, a, ctx);
    let mut col = column![].spacing(SPACE_1);
    for o in options {
        let label = tx::body(env, &o.text, None);
        if env.is_cut() {
            break;
        }
        let sel = current.as_deref() == Some(o.value.as_str());
        let r = row![
            icon::sized(if sel { Icon::CircleDot } else { Icon::Circle }, 16.0),
            label,
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        col = col.push(
            button(r)
                .padding([2, 0])
                .style(style::button_bare)
                .on_press_maybe(pick(from.as_ref(), o.value.as_str())),
        );
    }
    end_list(env, a, col, options.len())
}

fn glyph(name: &str) -> Icon {
    match name {
        "phone" => Icon::Phone,
        "phone-off" => Icon::PhoneOff,
        "phone-issue" => Icon::PhoneMissed,
        "clock" => Icon::Clock,
        "arrow-forward" => Icon::ArrowRight,
        "info" => Icon::Info,
        "phone-question-mark" => Icon::CircleQuestionMark,
        _ => Icon::Circle,
    }
}

/// `icon` element: 20 px, coloured by variant; `framed` draws a tinted box.
pub fn icon(i: &UiIcon) -> W {
    let variant = i.variant.clone();
    let color = move |th: &Theme| {
        let t = tokens(th);
        match variant.as_str() {
            "danger" => t.danger,
            "warning" => t.warning_fg,
            "secondary" => t.text_secondary,
            _ => t.text_primary,
        }
    };
    let c2 = color.clone();
    let g = icon::sized(glyph(&i.icon), 20.0).style(move |th: &Theme| text::Style {
        color: Some(c2(th)),
    });
    if !i.framed {
        return g.into();
    }
    let v = i.variant.clone();
    container(g)
        .padding(SPACE_1)
        .style(move |th: &Theme| {
            let t = tokens(th);
            let bg = match v.as_str() {
                "danger" => t.error_bg,
                "warning" => t.warning_bg,
                _ => t.surface_sunken,
            };
            container::Style {
                background: Some(bg.into()),
                border: border::rounded(radius_md()),
                ..container::Style::default()
            }
        })
        .into()
}

/// The tooltip of icon button `e`, the only text it has: a link names its
/// host whatever the label says.
pub(super) fn icon_button_tip(e: &El) -> String {
    let El::IconButton { label, url, .. } = e else {
        return String::new();
    };
    let label = label
        .as_deref()
        .map(|l| tx::one_line(l, TIP_CHARS))
        .unwrap_or_default();
    match url.as_deref().and_then(link) {
        Some(l) if label.is_empty() => l.host,
        Some(l) => format!("{label} ({})", l.host),
        None => label,
    }
}

fn icon_button_el(
    env: &Env<'_>,
    e: &El,
    a: &Actionable,
    i: &UiIcon,
    url: Option<&str>,
    value: Option<&str>,
    ctx: Ctx,
) -> W {
    let link = url.and_then(link);
    let on = press(env, a, ctx, link.as_ref(), url.is_some(), value);
    // Danger-coloured unless the icon says `default`, or it is a link.
    let danger = url.is_none() && i.variant != "default";
    let g = icon::sized(glyph(&i.icon), 16.0).style(move |th: &Theme| text::Style {
        color: Some(if danger {
            tokens(th).danger
        } else {
            tokens(th).text_primary
        }),
    });
    let b: W = button(container(g).center(Length::Fill))
        .width(28)
        .height(28)
        .padding(0)
        .style(style::button_icon)
        .on_press_maybe(on)
        .into();
    tipped(b, with_app(env, a, ctx, icon_button_tip(e)))
}
