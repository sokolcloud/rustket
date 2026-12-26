//! The "Proxy" card of the settings, and the dialog of "Add a workspace" with the same content.

use std::sync::Arc;

use iced::widget::{column, container, row, space};
use iced::{Element, Length};
use rocketchat::proxy::{Entry, Installed, Origin, Rules, Unsupported};
use rustket_core::config::{ProxyMode, ProxyPrefs};
use rustket_core::secrets::SecretBackend;
use rustket_ui::theme::{SPACE_2, SPACE_3, TEXT_BODY};
use rustket_ui::widget::{dialog, primary_button, secondary_button, text, text_field};

use super::paste::{list_paste, tidy};
use super::{Field, Form, Kept, Message, Saved, sends_in_clear, show};
use crate::i18n::t;
use crate::screens::settings::widgets::{caption, section, segmented};

/// The ids of a field: the whole of it with label and text, and its input.
fn ids(field: Field) -> (&'static str, &'static str) {
    match field {
        Field::Address => ("proxy-address-field", "proxy-address"),
        Field::Bypass => ("proxy-bypass-field", "proxy-bypass"),
        Field::User => ("proxy-user-field", "proxy-user"),
        Field::Password => ("proxy-password-field", "proxy-password"),
    }
}

/// Focuses `field` and brings it into view with what is said under it.
pub fn show_field<M: Send + 'static>(field: Field) -> iced::Task<M> {
    let (whole, input) = ids(field);
    show::show(whole, input)
}

/// What the card shows beside the fields.
pub struct Data<'a> {
    pub prefs: &'a ProxyPrefs,
    pub saved: &'a Saved,
    /// Where passwords are kept; `None` until the store is open.
    pub store: Option<SecretBackend>,
    pub kept: Kept,
    /// The rules in force.
    pub installed: Arc<Installed>,
    /// The system's settings could not be read.
    pub unread: bool,
}

/// The card; `form`: the fields once something was touched.
pub fn card<'a>(form: Option<&'a Form>, d: &Data<'a>) -> Element<'a, Message> {
    let mut body = column![body(form, d)].spacing(SPACE_3);
    if mode(form, d) == ProxyMode::Manual {
        body = body.push(row![
            space().width(Length::Fill),
            primary_button(t!("settings.proxy_save"), Some(Message::Save)),
        ]);
    }
    section(t!("settings.proxy").into_owned(), vec![body.into()])
}

/// The dialog, with `close` for its closing buttons.
pub fn as_dialog<'a, M: Clone + 'a>(
    form: &'a Form,
    d: &Data<'a>,
    to: fn(Message) -> M,
    close: M,
) -> Element<'a, M> {
    let actions = if form.mode == ProxyMode::Manual {
        vec![
            secondary_button(t!("app.cancel"), Some(close.clone())).into(),
            primary_button(t!("settings.proxy_save"), Some(to(Message::Save))).into(),
        ]
    } else {
        vec![secondary_button(t!("app.close"), Some(close.clone())).into()]
    };
    dialog(
        t!("settings.proxy"),
        body(Some(form), d).map(to),
        actions,
        Some(close),
    )
}

fn mode(form: Option<&Form>, d: &Data<'_>) -> ProxyMode {
    form.map_or(d.prefs.mode, |f| f.mode)
}

fn body<'a>(form: Option<&'a Form>, d: &Data<'a>) -> Element<'a, Message> {
    let mode = mode(form, d);
    let choices = segmented(
        &mode,
        vec![
            (ProxyMode::System, t!("settings.proxy_system").into_owned()),
            (ProxyMode::None, t!("settings.proxy_none").into_owned()),
            (ProxyMode::Manual, t!("settings.proxy_manual").into_owned()),
        ],
        Message::Mode,
    );
    let below = match mode {
        ProxyMode::System => line(system_line(&d.installed.rules, d.unread)),
        ProxyMode::None => line(t!("settings.proxy_none_help").into_owned()),
        ProxyMode::Manual => fields(form, d),
    };
    let mut col = column![choices, below].spacing(SPACE_3);
    if mode != ProxyMode::Manual && matches!(d.saved, Saved::Password(_) | Saved::Unreadable) {
        col = col.push(
            row![
                line(t!("settings.proxy_password_unused").into_owned()),
                secondary_button(
                    t!("settings.proxy_password_delete"),
                    Some(Message::DeletePassword)
                ),
            ]
            .spacing(SPACE_3)
            .align_y(iced::Alignment::Center),
        );
    }
    col.into()
}

/// A sentence that may hold an address without a place to break it.
fn line<'a>(s: String) -> Element<'a, Message> {
    text(s)
        .size(TEXT_BODY)
        .width(Length::Fill)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

fn fields<'a>(form: Option<&'a Form>, d: &Data<'a>) -> Element<'a, Message> {
    let p = d.prefs;
    let (address, bypass, user, password) = match form {
        Some(f) => (&*f.address, &*f.bypass, &*f.user, &*f.password),
        None => (&*p.address, &*p.bypass, &*p.user, ""),
    };
    let problem = |field| {
        form.and_then(|f| f.problem.as_ref())
            .filter(|p| p.field() == field)
            .map(super::Problem::text)
    };
    let keeps = match form {
        Some(f) => f.keeps(d.saved),
        None => Form::of(p).keeps(d.saved),
    };
    let whole = |field, content: Element<'a, Message>| container(content).id(ids(field).0);
    let mut secret = text_field(t!("settings.proxy_password"), password, Message::Password)
        .password(true)
        .error(problem(Field::Password))
        .id(ids(Field::Password).1)
        .on_submit(Message::Save);
    if keeps && password.is_empty() {
        secret = secret.help(t!("settings.proxy_password_kept"));
    } else if *d.saved == Saved::Unreadable && !user.is_empty() {
        secret = secret.help(t!("settings.proxy_password_unreadable"));
    } else if *d.saved != Saved::Unread && !user.trim().is_empty() && password.is_empty() {
        secret = secret.help(t!("settings.proxy_no_password"));
    }
    let address_field = text_field(t!("settings.proxy_address"), address, Message::Address)
        .placeholder("proxy.example.com:8080")
        .help(t!("settings.proxy_address_help"))
        .error(problem(Field::Address))
        .id(ids(Field::Address).1)
        .on_submit(Message::Save);
    let bypass_field = text_field(t!("settings.proxy_bypass"), bypass, |s| {
        Message::Bypass(tidy(s))
    })
    .placeholder("chat.example.com, 10.*")
    .help(t!("settings.proxy_bypass_help"))
    .error(problem(Field::Bypass))
    .id(ids(Field::Bypass).1)
    .on_submit(Message::Save);
    let user_field = text_field(t!("settings.proxy_user"), user, Message::User)
        .help(t!("settings.proxy_user_help"))
        .error(problem(Field::User))
        .id(ids(Field::User).1)
        .on_submit(Message::Save);
    let mut col = column![].spacing(SPACE_3);
    if p.mode != ProxyMode::Manual {
        col = col.push(line(t!("settings.proxy_not_in_use").into_owned()));
    }
    col = col
        .push(whole(Field::Address, address_field.into()))
        .push(whole(Field::Bypass, list_paste(bypass_field)))
        .push(whole(Field::User, user_field.into()))
        .push(whole(Field::Password, secret.into()));
    let mut notes = column![].spacing(SPACE_2);
    // Only where there is a password, or one is being entered.
    let unread = *d.saved == Saved::Unread && !p.user.is_empty();
    let known = !password.is_empty() || d.saved.secret().is_some();
    if known || unread {
        notes = notes.push(caption(store_line(d)));
    }
    if known && sends_in_clear(address) {
        notes = notes.push(caption(t!("settings.proxy_in_clear").into_owned()));
    }
    col = col.push(container(notes).width(Length::Fill));
    col.into()
}

/// Where the password is kept.
fn store_line(d: &Data<'_>) -> String {
    match d.store {
        _ if d.kept == Kept::Refused => t!("settings.proxy_store_memory"),
        // It may wait to be unlocked.
        _ if d.kept == Kept::Waiting => t!("settings.secret_store_loading"),
        None => t!("settings.secret_store_loading"),
        Some(SecretBackend::Keyring) => t!("settings.proxy_store_keyring"),
        Some(SecretBackend::File) => t!("settings.proxy_store_file"),
        Some(
            SecretBackend::Memory | SecretBackend::MemoryByPolicy | SecretBackend::MemoryForced,
        ) => t!("settings.proxy_store_memory"),
    }
    .into_owned()
}

/// What "As in the system" comes to.
fn system_line(rules: &Rules, unread: bool) -> String {
    describe(
        rules.http(),
        rules.https(),
        rules.origin(),
        rules.unsupported(),
        unread,
    )
}

pub(super) fn describe(
    http: &Entry,
    https: &Entry,
    origin: Origin,
    unsupported: Option<Unsupported>,
    unread: bool,
) -> String {
    if matches!((http, https), (Entry::Unusable, Entry::Unusable)) {
        return t!("settings.proxy_env_unusable").into_owned();
    }
    let used = match (http, https) {
        (Entry::Via(a), Entry::Via(b)) if a.to_string() == b.to_string() => a.to_string(),
        _ => [(https, "https"), (http, "http")]
            .iter()
            .filter_map(|(entry, scheme)| match entry {
                Entry::Via(via) => Some(format!("{via} ({scheme})")),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", "),
    };
    let left_out = match unsupported {
        _ if matches!(http, Entry::Unusable) => Some(t!("settings.proxy_env_unusable_http")),
        _ if matches!(https, Entry::Unusable) => Some(t!("settings.proxy_env_unusable_https")),
        Some(Unsupported::Automatic) => Some(t!("settings.proxy_script")),
        Some(Unsupported::Entry) => Some(t!("settings.proxy_unknown_kind")),
        None => None,
    };
    let used = if used.is_empty() {
        None
    } else if origin == Origin::Environment {
        Some(t!("settings.proxy_in_use_env", proxy = used))
    } else {
        Some(t!("settings.proxy_in_use", proxy = used))
    };
    match (used, left_out) {
        (Some(used), Some(left_out)) => format!("{used} {left_out}"),
        (Some(one), None) | (None, Some(one)) => one.into_owned(),
        (None, None) if unread => t!("settings.proxy_system_unread").into_owned(),
        (None, None) => t!("settings.proxy_system_none").into_owned(),
    }
}
