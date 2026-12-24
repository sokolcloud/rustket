//! Formatting helpers for times, dates, counts and one-line text previews.

use crate::i18n::t;
use chrono::{DateTime, Datelike, Local, TimeZone};
use rocketchat::RcDate;

/// Sidebar time: `14:05` today, `Yesterday`, weekday within a week, else date.
pub fn short_time(ts: RcDate, now: DateTime<Local>, clock_24h: bool) -> String {
    let Some(local) = Local.timestamp_millis_opt(ts.timestamp_millis()).single() else {
        return String::new();
    };
    // `date_naive()` panics when the local time leaves chrono's range.
    let Some(day) = rocketchat::date::local_date(&local) else {
        return String::new();
    };
    let days = now.date_naive().signed_duration_since(day).num_days();
    if days <= 0 {
        if clock_24h {
            local.format("%H:%M").to_string()
        } else {
            local.format("%-I:%M %p").to_string()
        }
    } else if days == 1 {
        t!("app.yesterday").into_owned()
    } else if days < 7 {
        t!(format!(
            "app.weekday_{}",
            local.weekday().num_days_from_monday()
        ))
        .into_owned()
    } else if local.year() == now.year() {
        localized(&local, "app.date_short_fmt")
    } else {
        full_date(&local)
    }
}

/// A point in time near now, for reminders and due dates: `14:05` today,
/// `Tomorrow 09:00`, the weekday within a week either way, else the date
/// and time.
pub fn moment(at_ms: i64, now: DateTime<Local>, clock_24h: bool) -> String {
    let Some(local) = Local.timestamp_millis_opt(at_ms).single() else {
        return String::new();
    };
    let Some(day) = rocketchat::date::local_date(&local) else {
        return String::new();
    };
    let time = if clock_24h {
        local.format("%H:%M").to_string()
    } else {
        local.format("%-I:%M %p").to_string()
    };
    let days = day.signed_duration_since(now.date_naive()).num_days();
    match days {
        0 => time,
        1 => t!("later.at_tomorrow", time = time).into_owned(),
        -1 => format!("{} {time}", t!("app.yesterday")),
        -6..=6 => format!(
            "{} {time}",
            t!(format!(
                "app.weekday_{}",
                local.weekday().num_days_from_monday()
            ))
        ),
        _ if local.year() == now.year() => {
            format!("{} {time}", localized(&local, "app.date_short_fmt"))
        }
        _ => format!("{} {time}", full_date(&local)),
    }
}

/// When something ends (a status that clears): the time alone today, else
/// the date and time (`Nov 28 00:00`, with the year when it is not this
/// one), never a weekday that leaves the date to guess.
pub fn date_time(at_ms: i64, now: DateTime<Local>, clock_24h: bool) -> String {
    let Some(local) = Local.timestamp_millis_opt(at_ms).single() else {
        return String::new();
    };
    let Some(day) = rocketchat::date::local_date(&local) else {
        return String::new();
    };
    let time = if clock_24h {
        local.format("%H:%M").to_string()
    } else {
        local.format("%-I:%M %p").to_string()
    };
    if day == now.date_naive() {
        time
    } else if local.year() == now.year() {
        format!("{} {time}", localized(&local, "app.date_short_fmt"))
    } else {
        format!("{} {time}", full_date(&local))
    }
}

/// Date with the year in the UI locale (`Nov 8, 2026` / `08.11.2026`).
pub fn full_date(local: &DateTime<Local>) -> String {
    localized(local, "app.date_full_fmt")
}

/// `local` formatted with the chrono format stored under `key`.
fn localized(local: &DateTime<Local>, key: &str) -> String {
    localized_in(local, key, &rust_i18n::locale())
}

fn localized_in(local: &DateTime<Local>, key: &str, locale: &str) -> String {
    use std::fmt::Write as _;
    let fmt = t!(key, locale = locale);
    let mut out = String::new();
    // A broken translation must not panic in `to_string`.
    if write!(out, "{}", local.format(&fmt)).is_err() {
        out = local.format("%Y-%m-%d").to_string();
    }
    out
}

/// One line of plain text from a markdown text (room topic or
/// announcement): markup removed, spoilers masked, `<t:…>` timestamps in
/// local time, line breaks collapsed.
pub fn md_one_line(text: &str, clock_24h: bool) -> String {
    one_line(crate::e2e::markdown::parse(text), clock_24h)
}

/// [`md_one_line`] of the first `chars` characters of `text`; a spoiler cut
/// open stays masked.
pub fn md_one_line_start(text: &str, chars: usize, clock_24h: bool) -> String {
    one_line(crate::e2e::markdown::parse_start(text, chars), clock_24h)
}

fn one_line(root: rocketchat::models::md::Root, clock_24h: bool) -> String {
    use rocketchat::models::md::{Block, Inline};
    fn walk(i: &Inline, out: &mut String, clock_24h: bool) {
        match i {
            Inline::Spoiler { .. } => out.push_str("•••"),
            Inline::Bold { value } | Inline::Italic { value } | Inline::Strike { value } => {
                value.iter().for_each(|i| walk(i, out, clock_24h));
            }
            Inline::Timestamp { value, .. } => {
                out.push_str(&crate::room::render::format_timestamp(value, clock_24h));
            }
            other => other.plain_text(out),
        }
    }
    let inline = |i: &Inline, out: &mut String| walk(i, out, clock_24h);
    let mut out = String::new();
    for b in root {
        let start = out.len();
        if !out.is_empty() {
            out.push(' ');
        }
        match &b {
            Block::Paragraph { value } | Block::Heading { value, .. } => {
                value.iter().for_each(|i| inline(i, &mut out));
            }
            Block::Quote { value } => value.iter().for_each(|b| {
                if let Block::Paragraph { value } = b {
                    value.iter().for_each(|i| inline(i, &mut out));
                    out.push(' ');
                }
            }),
            Block::LineBreak => {}
            other => other.plain_text(&mut out),
        }
        if out[start..].trim().is_empty() {
            out.truncate(start);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Clamp a counter for badges.
pub fn count_u32(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(y: i32, m: u32, d: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, 12, 0, 0).single().unwrap()
    }

    /// Older sidebar dates follow the locale: `08.11` is read as August 11
    /// in English.
    #[test]
    fn dates_follow_the_locale() {
        // The global locale is shared with parallel tests: pass it explicitly.
        let d = at(2025, 11, 8);
        let both = |key: &str| (localized_in(&d, key, "en"), localized_in(&d, key, "ru"));
        assert_eq!(both("app.date_short_fmt"), ("Nov 8".into(), "08.11".into()));
        assert_eq!(
            both("app.date_full_fmt"),
            ("Nov 8, 2025".into(), "08.11.2025".into())
        );
        let now = at(2026, 11, 20);
        let old = RcDate::from_millis(d.timestamp_millis()).unwrap();
        let shown = short_time(old, now, true);
        assert!(shown == "Nov 8, 2025" || shown == "08.11.2025", "{shown}");
    }

    /// Dates the parser now rejects, built directly. With a non-UTC local
    /// timezone their local date is out of chrono's range.
    #[test]
    fn short_time_survives_dates_at_chrono_limits() {
        let now = at(2026, 11, 20);
        for ms in [8_210_266_876_799_000_i64, -8_334_601_228_800_000] {
            let d = RcDate(DateTime::from_timestamp_millis(ms).unwrap());
            let _ = short_time(d, now, true);
            let _ = short_time(d, now, false);
        }
    }

    #[test]
    fn date_time_always_names_the_date() {
        let now = at(2026, 11, 26);
        let later = |d: u32, h: u32| {
            Local
                .with_ymd_and_hms(2026, 11, d, h, 0, 0)
                .single()
                .unwrap()
                .timestamp_millis()
        };
        assert_eq!(date_time(later(26, 18), now, true), "18:00");
        assert_eq!(date_time(later(26, 18), now, false), "6:00 PM");
        // Two days ahead: the date, not "Sat".
        let shown = date_time(later(28, 0), now, true);
        assert!(shown.ends_with(" 00:00") && shown.contains("28"), "{shown}");
        let next_year = Local
            .with_ymd_and_hms(2027, 1, 2, 9, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert!(date_time(next_year, now, true).contains("2027"));
    }

    #[test]
    fn markdown_one_liners() {
        assert_eq!(
            md_one_line(
                "Release **0.2** is _frozen_\n\nsee ||secret|| [notes](https://x.org)",
                true
            ),
            "Release 0.2 is frozen see ••• notes"
        );
        assert_eq!(md_one_line("# Title\n> quoted", true), "Title quoted");
        assert_eq!(md_one_line("  ", true), "");
        let line = md_one_line("Freeze at <t:1767225600:f>", true);
        assert!(
            !line.contains("1767225600") && line.contains(" 202"),
            "{line}"
        );
    }
}
