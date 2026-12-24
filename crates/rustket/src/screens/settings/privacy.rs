//! Privacy & storage tab: where login tokens and E2E keys are kept (and
//! whether they may go to a file), what the profile shares, hidden words,
//! the offline cache, the image cache and the diagnostic log file.

use crate::i18n::t;
use iced::widget::{container, row};
use iced::{Alignment, Element, Length};
use rustket_core::secrets::SecretBackend;
use rustket_ui::theme::{SPACE_3, TEXT_BODY};
use rustket_ui::widget::{BannerKind, banner, secondary_button, text};

use super::widgets::{action_row, caption, field, section, segmented, switch, switch_with};
use super::{
    IMAGE_CACHE_CHOICES, Message, SECRET_STORE_CARD, STORAGE_CARD, Settings, SettingsView,
};

pub(super) fn view<'a>(s: &'a Settings, v: &SettingsView<'a>) -> Vec<Element<'a, Message>> {
    vec![
        secret_store_card(v),
        profile_card(v),
        super::hidden_words::card(s, v),
        storage_card(v),
    ]
}

/// What Rustket publishes to the user's profile (the local time zone).
fn profile_card<'a>(v: &SettingsView<'a>) -> Element<'a, Message> {
    section(
        t!("settings.profile_sharing").into_owned(),
        vec![switch(
            t!("settings.share_utc_offset").into_owned(),
            Some(t!("settings.share_utc_offset_help").into_owned()),
            v.config.ui.share_utc_offset,
            Some(Message::SetShareUtcOffset as fn(bool) -> Message),
        )],
    )
}

/// The secret store in use (the file and the no-directory fallbacks warn)
/// and the "never store secrets in a file" switch.
fn secret_store_card<'a>(v: &SettingsView<'a>) -> Element<'a, Message> {
    let line = |s: std::borrow::Cow<'_, str>| -> Element<'a, Message> {
        text(s.into_owned())
            .size(TEXT_BODY)
            .width(Length::Fill)
            .into()
    };
    let status: Element<'a, Message> = match v.secret_backend {
        Some(SecretBackend::Keyring) => line(t!("settings.secret_store_keyring")),
        Some(SecretBackend::File) => banner(BannerKind::Warning, t!("app.keyring_file"), None),
        // "By policy" is the memory-only preference; when the enterprise
        // policy forces it, say so instead of "as you chose".
        Some(SecretBackend::MemoryByPolicy)
            if v.policy
                .locks(rustket_core::policy::LockedPref::SecretsMemoryOnly) =>
        {
            banner(BannerKind::Info, t!("policy.secret_store_memory"), None)
        }
        Some(SecretBackend::MemoryByPolicy) => banner(
            BannerKind::Info,
            t!("settings.secret_store_memory_policy"),
            None,
        ),
        Some(SecretBackend::MemoryForced) => banner(
            BannerKind::Warning,
            t!("settings.secrets_keychain_memory"),
            None,
        ),
        Some(SecretBackend::Memory) if v.secrets_system => {
            banner(BannerKind::Warning, t!("settings.secrets_memory"), None)
        }
        Some(SecretBackend::Memory) => line(t!("settings.secret_store_session")),
        None => text(t!("settings.secret_store_loading"))
            .size(TEXT_BODY)
            .style(rustket_ui::style::text_secondary)
            .width(Length::Fill)
            .into(),
    };
    let ready = v.secret_backend.is_some() && !v.secrets_switching;
    let toggle = switch_with(
        t!("settings.secrets_memory_only").into_owned(),
        Some(t!("settings.secrets_memory_only_help").into_owned()),
        v.config.ui.secrets_memory_only,
        ready.then_some(Message::SetSecretsMemoryOnly as fn(bool) -> Message),
        v.managed(rustket_core::policy::LockedPref::SecretsMemoryOnly),
    );
    // The Mac App Store flavor never writes the file: nothing to choose.
    let rows = if cfg!(feature = "mas") {
        vec![status]
    } else {
        vec![status, toggle]
    };
    container(section(t!("settings.secret_store").into_owned(), rows))
        .id(SECRET_STORE_CARD)
        .into()
}

fn storage_card<'a>(v: &SettingsView<'a>) -> Element<'a, Message> {
    let ui = &v.config.ui;
    let mut rows = crate::cache::view::with_storage_row(
        v.offline_cache,
        Message::ClearOfflineCache,
        vec![
            action_row(
                t!("settings.image_cache").into_owned(),
                caption(t!("settings.image_cache_help").into_owned()).into(),
                t!("settings.clear_cache").into_owned(),
                Some(Message::ClearImageCache),
            ),
            field(
                t!("settings.cache_limit").into_owned(),
                Some(cache_limit_help(ui.image_cache_mb)),
                segmented(
                    &ui.image_cache_mb,
                    cache_choices(ui.image_cache_mb),
                    Message::SetImageCacheMb,
                ),
            ),
        ],
    );
    rows.push(switch(
        t!("settings.log_file").into_owned(),
        Some(t!("settings.log_file_help").into_owned()),
        ui.log_file,
        Some(Message::SetLogFile as fn(bool) -> Message),
    ));
    rows.push(log_folder_row());
    container(section(t!("settings.storage").into_owned(), rows))
        .id(STORAGE_CARD)
        .into()
}

/// Where the log is kept, with "Show log folder" (shown whether or not the
/// file is kept: the button creates the folder).
fn log_folder_row<'a>() -> Element<'a, Message> {
    let path = crate::logging::default_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    row![
        caption(path)
            .wrapping(rustket_ui::widget::text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        secondary_button(
            t!("settings.show_log_folder").into_owned(),
            Some(Message::OpenLogFolder)
        ),
    ]
    .spacing(SPACE_3)
    .align_y(Alignment::Center)
    .into()
}

/// "100 MB", "1 GB" … (decimal units, like the cap: [`crate::images::MB`]).
pub fn size_label(mb: u64) -> String {
    if mb >= 1000 && mb.is_multiple_of(1000) {
        t!("settings.size_gb", n = mb / 1000).into_owned()
    } else {
        t!("settings.size_mb", n = mb).into_owned()
    }
}

/// The cap choices, with a configured value outside them kept as its own.
pub(super) fn cache_choices(current: u32) -> Vec<(u32, String)> {
    let mut v: Vec<u32> = IMAGE_CACHE_CHOICES.to_vec();
    if !v.contains(&current) {
        v.push(current);
        v.sort_unstable();
    }
    v.into_iter()
        .map(|mb| (mb, size_label(u64::from(mb))))
        .collect()
}

fn cache_limit_help(cap_mb: u32) -> String {
    let help = t!("settings.cache_limit_help").into_owned();
    match crate::images::disk_usage() {
        Some(bytes) => format!(
            "{help}\n{}",
            t!(
                "settings.cache_used",
                used = size_label(bytes.div_ceil(crate::images::MB)),
                limit = size_label(u64::from(cap_mb))
            )
        ),
        None => help,
    }
}
