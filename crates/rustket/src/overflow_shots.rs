//! Pictures of the views fixed for texts drawn over their neighbours:
//! each site with ordinary content and with long content at the width where
//! it overflowed.

use std::path::Path;

use iced::widget::{column, row, space};
use iced::{Element, Length};
use rustket_ui::widget as w;
use rustket_ui::widget::text;

use crate::tree_probe::{long_contents, shoot};

fn latin() -> String {
    long_contents()[0].1.clone()
}

fn cyrillic() -> String {
    long_contents()[1].1.clone()
}

/// Writes `<site>-ordinary.png` and `<site>-long.png` for every site into
/// `$RUSTKET_SHOT_DIR`. Switches the process-wide locale to English: run
/// it alone (`cargo test -p rustket --lib overflow_pictures -- --ignored`).
#[test]
#[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
fn overflow_pictures() {
    struct EnglishAfter;
    impl Drop for EnglishAfter {
        fn drop(&mut self) {
            rust_i18n::set_locale("en");
        }
    }
    let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let _english = EnglishAfter;
    rust_i18n::set_locale("en");
    ui_sites(&dir);
    crate::room::composer::bar_overflow_shot(&dir);
    crate::dialogs::quick_switcher::overflow_shot(&dir);
    crate::room::upload::overflow_shot(&dir);
    crate::screens::directory::overflow_shot(&dir);
    crate::search::view::overflow_shot(&dir);
    crate::drafts::view::overflow_shot(&dir);
    crate::omnichannel::canned::overflow_shot(&dir);
    crate::omnichannel::panel::history::overflow_shot(&dir);
    crate::room::composer::autocomplete::overflow_shot(&dir);
    crate::room::render::md_overflow_shot(&dir);
    crate::room::overflow_shot(&dir);
}

/// The design-system sites, built from rustket-ui's public API.
fn ui_sites(dir: &Path) {
    let message = |author: &str, login: &str| -> Element<'static, ()> {
        let mut p =
            w::MessageRowProps::new(space().width(36).height(36), author, "12:22 PM", text("ok"));
        p.author_badges = vec![
            w::chip("Bot", w::ChipKind::Primary),
            w::ellipsis(format!("@{login}"))
                .size(rustket_ui::theme::TEXT_CAPTION)
                .width(Length::Shrink)
                .into(),
        ];
        (p.edited, p.pinned, p.starred, p.is_pending) = (true, true, true, true);
        w::message_row(p)
    };
    shoot(
        message("Mikhail Shalenko", "m.shalenko"),
        300.0,
        80.0,
        dir,
        "s4-ordinary.png",
    );
    shoot(
        message(&cyrillic(), &latin()),
        300.0,
        80.0,
        dir,
        "s4-long.png",
    );

    let headers = |title: String| -> Element<'static, ()> {
        let status = || -> Element<'static, ()> { w::dot(w::BadgeKind::Mention, 8.0) };
        column![
            w::section_header_full(title.clone(), false, Some(12), Some(3), Some(status()), ()),
            w::section_header_rc(title, true, Some(12), None, Some(status()), true, ()),
        ]
        .into()
    };
    shoot(
        headers("Backend team".into()),
        200.0,
        80.0,
        dir,
        "s7-ordinary.png",
    );
    shoot(headers(cyrillic()), 200.0, 80.0, dir, "s7-long.png");

    let chips = |tag: String| -> Element<'static, ()> {
        row![
            w::chip(tag, w::ChipKind::Neutral),
            w::chip("Bot", w::ChipKind::Primary),
            w::chip("Admin", w::ChipKind::Danger),
        ]
        .spacing(4)
        .into()
    };
    shoot(chips("vip".into()), 200.0, 30.0, dir, "s10-ordinary.png");
    shoot(chips(latin()), 200.0, 30.0, dir, "s10-long.png");

    for (name, title, body) in [
        (
            "c2-ordinary.png",
            "Download finished".to_owned(),
            "/home/user/Downloads/report.pdf".to_owned(),
        ),
        ("c2-long.png", latin(), latin()),
    ] {
        let list = [w::Toast::<()>::new(1, w::BannerKind::Success, title, body)];
        shoot(
            w::toasts(
                space().width(Length::Fill).height(Length::Fill),
                &list,
                |_| (),
            ),
            480.0,
            480.0,
            dir,
            name,
        );
    }

    let strip = |message: String| -> Element<'static, ()> {
        w::status_strip(
            w::BannerKind::Warning,
            message,
            None,
            Some(("Retry".to_owned(), ())),
        )
    };
    shoot(
        strip("Cannot connect. Reconnecting (attempt 3)…".into()),
        600.0,
        140.0,
        dir,
        "c4-ordinary.png",
    );
    shoot(strip(latin()), 600.0, 140.0, dir, "c4-long.png");
}
