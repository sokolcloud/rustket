//! The offline connection strip and the Settings → Storage row.

use crate::i18n::t;
use chrono::{Local, TimeZone};
use iced::widget::{column, row};
use iced::{Alignment, Element, Length};
use rocketchat::models::md::TimestampValue;
use rustket_core::workspace::ConnectionState;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_3, TEXT_BODY, TEXT_CAPTION};
use rustket_ui::widget::{BannerKind, secondary_button, spinner, status_strip, text};

use crate::workspace::ServerState;

/// "14:05" today, otherwise the localized long date and time.
fn saved_label(saved_at: Option<i64>, clock_24h: bool) -> Option<String> {
    let ms = saved_at?;
    let at = Local.timestamp_millis_opt(ms).single()?;
    let today = rocketchat::date::local_date(&at) == Some(Local::now().date_naive());
    let v = TimestampValue {
        timestamp: (ms / 1000).to_string(),
        format: Some(if today { "t" } else { "f" }.into()),
    };
    Some(crate::room::render::format_timestamp(&v, clock_24h))
}

/// The connection strip while the workspace shows cached data (the saved
/// state before the first sync, or cached messages of the shown room while
/// the server is unreachable). It replaces the plain connection strip
/// (`None`: that one is shown instead).
pub fn strip<'a, M: Clone + 'a>(
    s: &'a ServerState,
    clock_24h: bool,
    retry: M,
) -> Option<Element<'a, M>> {
    let ws = &s.workspace;
    let connected = *ws.connection() == ConnectionState::Connected;
    let room_cached = s
        .active_room
        .as_deref()
        .and_then(|r| ws.timeline(r))
        .is_some_and(|t| t.shows_cached());
    if !ws.from_cache() && (connected || !room_cached) {
        return None;
    }
    let when = saved_label(s.cache.saved_at(), clock_24h);
    let updating = || match &when {
        Some(w) => t!("cache.updating_from", time = w),
        None => t!("cache.updating"),
    };
    let offline = || match &when {
        Some(w) => t!("cache.offline_from", time = w),
        None => t!("cache.offline"),
    };
    let retry = Some((t!("connection.retry").into_owned(), retry));
    match ws.connection() {
        // A failed sync or start keeps its own strip (with its error).
        ConnectionState::Connected if s.sync_error.is_some() => None,
        ConnectionState::Disconnected if s.start_error.is_some() => None,
        ConnectionState::LoggedOut => None,
        ConnectionState::Connected | ConnectionState::Connecting => Some(status_strip(
            BannerKind::Info,
            updating(),
            Some(spinner(12.0)),
            None,
        )),
        ConnectionState::Reconnecting { attempt, reason } => Some(status_strip(
            BannerKind::Warning,
            match crate::error::reconnect_reason(*attempt, reason.as_ref(), &s.url) {
                Some(reason) => {
                    t!("cache.offline_reason", reason = reason, offline = offline()).into_owned()
                }
                None => offline().into_owned(),
            },
            // Nothing runs until the next attempt.
            Some(icon::sized(Icon::Clock, 14.0).into()),
            retry,
        )),
        ConnectionState::Disconnected => {
            Some(status_strip(BannerKind::Warning, offline(), None, retry))
        }
    }
}

/// Settings → Storage rows with the offline cache row first (when it is
/// enabled: `Some((bytes on disk, clearing))`).
pub fn with_storage_row<'a, M: Clone + 'a>(
    cache: Option<(Option<u64>, bool)>,
    on_clear: M,
    mut rows: Vec<Element<'a, M>>,
) -> Vec<Element<'a, M>> {
    if let Some((size, clearing)) = cache {
        rows.insert(0, storage_row(size, clearing, on_clear));
    }
    rows
}

/// Settings → Storage: size of the offline cache and its "Clear" button.
pub fn storage_row<'a, M: Clone + 'a>(
    size: Option<u64>,
    clearing: bool,
    on_clear: M,
) -> Element<'a, M> {
    let help = match size {
        Some(n) => t!(
            "cache.settings_help_size",
            size = crate::room::upload::human_size(n)
        ),
        None => t!("cache.settings_help"),
    };
    row![
        column![
            text(t!("cache.settings_title")).size(TEXT_BODY),
            text(help).size(TEXT_CAPTION).style(style::text_secondary),
        ]
        .spacing(SPACE_1)
        .width(Length::Fill),
        secondary_button(t!("cache.settings_clear"), (!clearing).then_some(on_clear)),
    ]
    .spacing(SPACE_3)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While cached data is shown, the strip says why the workspace cannot
    /// connect from the second failed attempt on, before the offline text.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn offline_strip_shows_the_reason_from_the_second_attempt() {
        let entry = rustket_core::config::ServerEntry {
            id: rustket_core::ServerId("s-cache-strip".into()),
            url: "http://localhost:3000".into(),
            ..Default::default()
        };
        let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
        assert!(s.workspace.apply_cached(rustket_core::cache::CachedState {
            me: Some(rocketchat::models::User {
                id: "me".into(),
                ..Default::default()
            }),
            ..Default::default()
        }));
        let failure = rocketchat::ConnectFailure::of(&rocketchat::Error::Status {
            status: 404,
            body: "SECRET".into(),
        });
        let shown = crate::error::connect_text(&failure, &s.url);
        let offline = t!("cache.offline").into_owned();
        for (attempt, want) in [(1, false), (2, true)] {
            s.workspace.apply_connection(ConnectionState::Reconnecting {
                attempt,
                reason: Some(failure.clone()),
            });
            let texts = crate::tree_probe::texts(strip(&s, true, ()).unwrap());
            let line = texts.iter().find(|t| t.contains(&offline));
            assert!(line.is_some(), "attempt {attempt}: {texts:?}");
            assert_eq!(line.unwrap().contains(&shown), want, "{texts:?}");
            assert!(!texts.iter().any(|t| t.contains("SECRET")), "{texts:?}");
            // Waiting, it draws no frames.
            assert!(crate::tree_probe::at_rest(strip(&s, true, ()).unwrap()));
        }
    }

    /// Rows kept while a room is loaded again were not saved on this device:
    /// the plain connection strip is shown.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn kept_rows_are_not_called_saved() {
        let entry = rustket_core::config::ServerEntry {
            id: rustket_core::ServerId("s-kept-strip".into()),
            url: "http://localhost:3000".into(),
            ..Default::default()
        };
        let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
        let m = rocketchat::models::Message {
            id: "m1".into(),
            rid: "r1".into(),
            ts: rocketchat::RcDate::from_millis(1_000),
            ..Default::default()
        };
        s.active_room = Some("r1".into());
        s.workspace.open_room("r1");
        s.workspace.apply_message(m);
        s.workspace.reset_room_timelines("r1");
        assert!(s.workspace.timeline("r1").unwrap().has_seeded());
        s.workspace.apply_connection(ConnectionState::Reconnecting {
            attempt: 1,
            reason: None,
        });
        assert!(strip(&s, true, ()).is_none());
    }

    #[test]
    fn saved_label_formats() {
        let now = Local::now().timestamp_millis();
        let today = saved_label(Some(now), true).unwrap_or_default();
        assert_eq!(today.len(), 5, "{today}");
        let then = now - 400 * 86_400_000;
        let old = saved_label(Some(then), true).unwrap_or_default();
        let year = Local
            .timestamp_millis_opt(then)
            .single()
            .map(|d| d.format("%Y").to_string())
            .unwrap_or_default();
        assert!(old.contains(&year) && old.contains(':'), "{old}");
        assert_eq!(saved_label(None, true), None);
    }

    #[test]
    fn saved_label_survives_dates_at_chrono_limits() {
        for ms in [8_210_266_876_799_000_i64, -8_334_601_228_800_000] {
            let _ = saved_label(Some(ms), true);
        }
    }
}
