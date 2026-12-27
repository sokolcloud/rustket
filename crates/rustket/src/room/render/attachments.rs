//! Attachments (images, files, audio/video, quotes, integration cards) and
//! link previews.

use crate::i18n::t;
use chrono::Local;
use iced::widget::{Column, button, column, container, image, progress_bar, row, space};
use iced::{Alignment, Color, ContentFit, Element, Length, Padding, Theme, border};
use rocketchat::ServerUrl;
use rocketchat::models::{AttachmentField, Message, MessageAttachment, MessageUrl};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_bold, font_semibold,
    radius_md, radius_sm, tokens,
};
use rustket_ui::widget::{
    AvatarShape, AvatarSource, TooltipPosition, avatar, ellipsis, prose, text,
    text::{Text, Wrapping, is_blank},
    tooltip,
};

use rustket_core::deeplink::quoted_id;
use rustket_core::links::{Link, host_of, leads};

use super::fold::{self, Budget, Shown};
use super::md::{Cx, blocks_for, format_date_with, mrkdwn_paragraph, quote};
use super::preview::preview_handle;
use super::{FileRef, ImageRef, Picture, RenderCtx, RenderMsg, RenderState, Transfer, safe_url};

use crate::images::is_server_avatar;

type El = Element<'static, RenderMsg>;

fn clean(s: &str) -> String {
    rustket_ui::widget::shown_label(s).into_owned()
}

/// Largest image box in the timeline.
const MAX_W: f32 = 360.0;
const MAX_H: f32 = 300.0;
/// Deepest nesting of quoted attachments.
const MAX_NESTING: usize = 3;
/// Index offset of link previews in the collapse state.
const PREVIEW_BASE: usize = 10_000;
/// Spoiler indices from one card to the next (the message text counts from
/// 0): more than one tree or text holds.
const SPOILER_BASE: usize = 100_000;

/// The attachments of `msg`, each a part of the row `budget`: what does
/// not fit is cut with "Show more", or hidden once the budget is spent. A
/// card whose text the gate cut is followed by its note.
pub(super) fn attachments(msg: &Message, rc: &RenderCtx<'_>, budget: &mut Budget) -> Vec<El> {
    let Some(list) = &msg.attachments else {
        return Vec::new();
    };
    let cx = Cx::new(rc, &msg.id, Some(msg));
    let mut counter = 0;
    let mut out = Vec::new();
    for (i, a) in list.iter().enumerate() {
        let key = fold::expand_attachment(i);
        let level = rc.state.level(&msg.id, key);
        let Shown::Upto(chars) = budget.next(level) else {
            // Collapse toggles of the attachments after it keep their index.
            counter += cards(a, 0);
            continue;
        };
        cx.start_part(chars, level == 0);
        let Some(el) = attachment(a, msg, &cx, &mut counter, 0) else {
            budget.hide();
            continue;
        };
        let spent = cx.spent_of(chars);
        budget.spend(spent.used);
        out.push(super::part_controls(
            el, &msg.id, key, level, false, spent.cut, rc,
        ));
        out.extend(super::marks::attachment_text_cut(msg, i));
    }
    out
}

/// Cards [`attachment`] counts for `a` and its nested attachments.
fn cards(a: &MessageAttachment, depth: usize) -> usize {
    let nested = if depth + 1 < MAX_NESTING {
        a.attachments
            .iter()
            .flatten()
            .map(|n| cards(n, depth + 1))
            .sum()
    } else {
        0
    };
    1 + nested
}

/// The pictures of `msg` that open in the viewer, in their order: none inside
/// a quote or a system message and none behind a collapsed attachment. Counts
/// as [`card`] does.
pub(crate) fn pictures(msg: &Message, server: &ServerUrl, state: &RenderState) -> Vec<Picture> {
    let mut out = Vec::new();
    let hidden = || crate::e2e::view::placeholder::<()>(msg).is_some();
    if msg.attachments.is_none() || msg.is_system() || hidden() {
        return out;
    }
    let mut counter = 0;
    for a in msg.attachments.iter().flatten() {
        pictures_of(a, msg, server, state, &mut counter, 0, &mut out);
    }
    out
}

fn pictures_of(
    a: &MessageAttachment,
    msg: &Message,
    server: &ServerUrl,
    state: &RenderState,
    counter: &mut usize,
    depth: usize,
    out: &mut Vec<Picture>,
) {
    let idx = *counter;
    *counter += 1;
    if a.kind.as_deref() == Some("removed-file") {
        return;
    }
    if a.is_quote() {
        *counter += cards(a, depth) - 1;
        return;
    }
    let collapsed = a.collapsed.unwrap_or(false) != state.is_toggled(&msg.id, idx);
    if a.image_url.is_some() {
        if !collapsed {
            out.push(Picture {
                image: image_ref(a, &msg.id, server),
                size: a.image_size.or(a.size),
                ts: msg.ts.map(|t| t.timestamp_millis()),
            });
        }
        return;
    }
    if is_file_card(a) {
        return;
    }
    if collapsed && a.title.as_deref().is_some_and(|t| !t.is_empty()) {
        *counter += cards(a, depth) - 1;
        return;
    }
    if depth + 1 < MAX_NESTING {
        for n in a.attachments.iter().flatten() {
            pictures_of(n, msg, server, state, counter, depth + 1, out);
        }
    }
}

/// What a press on the picture of `a` opens.
fn image_ref(a: &MessageAttachment, mid: &str, server: &ServerUrl) -> ImageRef {
    let preview = server.absolute(a.image_url.as_deref().unwrap_or_default());
    // The lightbox shows the original upload (`title_link`) when there is one.
    let url = a
        .title_link
        .as_deref()
        .filter(|_| a.kind.as_deref() == Some("file"))
        .map_or_else(|| preview.clone(), |l| server.absolute(l));
    let title = a.title.clone().or_else(|| a.image_alt.clone());
    ImageRef {
        mid: mid.to_owned(),
        url,
        preview,
        title: title.unwrap_or_default(),
        mime: a.image_type.clone(),
    }
}

/// The name the card of `a` shows ([`card`]). It is shown whole: a file's name
/// cut before its end would name another kind of file.
fn shown_name<'m>(a: &'m MessageAttachment, msg: &'m Message) -> &'m str {
    let is_file = a.kind.as_deref() == Some("file");
    let name = if a.kind.as_deref() == Some("removed-file") {
        None
    } else if a.is_quote() {
        a.author_name.as_deref()
    } else if a.image_url.is_some() {
        a.title.as_deref().filter(|_| is_file)
    } else if is_file_card(a) {
        a.title
            .as_deref()
            .or(msg.file.as_ref().map(|f| f.name.as_str()))
    } else {
        a.author_name.as_deref()
    };
    name.unwrap_or_default()
}

fn is_file_card(a: &MessageAttachment) -> bool {
    a.audio_url.is_some()
        || a.video_url.is_some()
        || (a.kind.as_deref() == Some("file") && a.title_link.is_some())
}

/// The card of `a`; `None` (its index counted all the same) when the budget
/// has too little left for it.
fn attachment(
    a: &MessageAttachment,
    msg: &Message,
    cx: &Cx<'_, '_>,
    counter: &mut usize,
    depth: usize,
) -> Option<El> {
    let removed = a.kind.as_deref() == Some("removed-file");
    let picture = !removed && !a.is_quote() && a.image_url.is_some();
    let name = shown_name(a, msg).chars().count();
    let paid = if picture {
        let url = cx
            .rc
            .server
            .absolute(a.image_url.as_deref().unwrap_or_default());
        // A preview of its own is one more picture.
        if a.image_preview.is_none() && cx.has_picture(&url) {
            cx.charge(fold::CARD_COST + name)
        } else {
            cx.charge_picture(url, name)
        }
    } else {
        cx.charge(fold::CARD_COST + name)
    };
    if !paid {
        *counter += cards(a, depth);
        return None;
    }
    Some(card(a, msg, cx, counter, depth))
}

fn card(
    a: &MessageAttachment,
    msg: &Message,
    cx: &Cx<'_, '_>,
    counter: &mut usize,
    depth: usize,
) -> El {
    let idx = *counter;
    *counter += 1;
    // Spoilers and code blocks of its own: those of the cards after it keep
    // their index, whatever part of this one is shown.
    cx.number_from(SPOILER_BASE * (idx + 1));
    if a.kind.as_deref() == Some("removed-file") {
        return text(t!("room_render.file_removed").into_owned())
            .size(TEXT_SMALL)
            .style(style::text_hint)
            .into();
    }
    if a.is_quote() {
        return quote_card(a, msg, cx, counter, depth);
    }
    let collapsed = a.collapsed.unwrap_or(false) != cx.rc.state.is_toggled(cx.mid, idx);
    let mut col: Column<'static, RenderMsg> = column![].spacing(SPACE_1);
    let is_file = a.kind.as_deref() == Some("file");
    // Upload messages: description above the media.
    if is_file && let Some(d) = description(a, cx) {
        col = col.push(d);
    }
    if a.image_url.is_some() {
        if is_file {
            col = col.push(media_title(a, idx, collapsed, cx));
        }
        if !collapsed {
            col = col.push(image_attachment(a, cx));
        }
        // 8.x stores an upload's description as `image_alt` (markdown text).
        if is_file
            && a.description.is_none()
            && a.description_md.is_none()
            && let Some(alt) = a
                .image_alt
                .as_deref()
                .filter(|t| !t.trim().is_empty() && Some(*t) != a.title.as_deref())
        {
            col = col.push(mrkdwn_paragraph(alt, cx, TEXT_BODY, false));
        }
        return col.into();
    }
    if is_file_card(a) {
        col = col.push(file_card(a, msg, cx));
        return col.into();
    }
    col = col.push(generic_card(a, msg, cx, counter, depth, idx, collapsed));
    col.into()
}

fn description(a: &MessageAttachment, cx: &Cx<'_, '_>) -> Option<El> {
    match (&a.description_md, &a.description) {
        (Some(md), _) if !md.is_empty() => Some(blocks_for(md, cx)),
        (_, Some(d)) if !d.trim().is_empty() => Some(mrkdwn_paragraph(d, cx, TEXT_BODY, false)),
        _ => None,
    }
}

/// The name of a file as it is shown: as its sender gave it, on one line and
/// without what would turn its end around; a word for one of which nothing is
/// seen. What is written to the disk has a name of its own
/// (`rustket_core::files::safe_file_name`).
pub(crate) fn file_label(name: &str) -> String {
    if is_blank(name) {
        return t!("room_render.file").into_owned();
    }
    rustket_ui::widget::shown_name(name).into_owned()
}

/// File name line above an image with a collapse toggle.
fn media_title(a: &MessageAttachment, idx: usize, collapsed: bool, cx: &Cx<'_, '_>) -> El {
    let name = a.title.as_deref().map(file_label).unwrap_or_default();
    let mut r = row![
        ellipsis(name)
            .size(TEXT_CAPTION)
            .style(|theme: &Theme| Some(tokens(theme).text_secondary))
            .width(Length::Shrink),
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    if let Some(size) = a.image_size.or(a.size) {
        r = r.push(
            text(format!("({})", human_size(size)))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        );
    }
    r = r.push(collapse_button(cx, idx, collapsed));
    r.into()
}

fn collapse_button(cx: &Cx<'_, '_>, idx: usize, collapsed: bool) -> El {
    if !cx.rc.interactive {
        return space().width(0).into();
    }
    let mid = cx.mid;
    let (i, label) = if collapsed {
        (Icon::ChevronRight, t!("room_render.expand"))
    } else {
        (Icon::ChevronDown, t!("room_render.collapse"))
    };
    tooltip(
        button(icon::sized(i, 14.0))
            .padding(2)
            .style(style::button_icon)
            .on_press(RenderMsg::ToggleCollapsed(mid.to_owned(), idx)),
        label.into_owned(),
        TooltipPosition::Top,
    )
}

/// Fits `w`×`h` into the timeline image box.
pub(crate) fn fit_size(w: f32, h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (max_w.min(240.0), max_h.min(180.0));
    }
    let scale = (max_w / w).min(max_h / h).min(1.0);
    ((w * scale).max(16.0), (h * scale).max(16.0))
}

fn image_attachment(a: &MessageAttachment, cx: &Cx<'_, '_>) -> El {
    let rc = cx.rc;
    let thumb = rc
        .server
        .absolute(a.image_url.as_deref().unwrap_or_default());
    let loaded = rc.images.get(rc.server_id, &thumb);
    let (w, h) = match (a.image_dimensions, loaded) {
        (Some(d), _) if d.width > 0 && d.height > 0 => (d.width as f32, d.height as f32),
        (_, Some(l)) => (l.width as f32, l.height as f32),
        _ => (0.0, 0.0),
    };
    let (bw, bh) = fit_size(w, h, MAX_W, MAX_H);
    // The preview is not decoded once the picture is there.
    let preview = if loaded.is_none() {
        a.image_preview.as_deref().and_then(preview_handle)
    } else {
        None
    };
    let content: El = match (loaded, preview) {
        (Some(l), _) => image(l.handle.clone())
            .width(bw)
            .height(bh)
            .content_fit(ContentFit::Contain)
            .border_radius(radius_md())
            .into(),
        (None, Some(p)) => image(p)
            .width(bw)
            .height(bh)
            .content_fit(ContentFit::Cover)
            .opacity(0.7_f32)
            .border_radius(radius_md())
            .into(),
        (None, None) => container(icon::sized(Icon::Image, 32.0).style(style::text_hint))
            .center_x(bw)
            .center_y(bh)
            .style(|theme: &Theme| container::Style {
                background: Some(tokens(theme).surface_sunken.into()),
                border: border::rounded(radius_md()),
                ..container::Style::default()
            })
            .into(),
    };
    button(content)
        .padding(0)
        .style(style::button_bare)
        .on_press_maybe(
            rc.interactive
                .then(|| RenderMsg::OpenImage(image_ref(a, cx.mid, rc.server))),
        )
        .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Media {
    Audio,
    Video,
    File,
}

/// Icon for a file by MIME type / extension.
pub(crate) fn file_icon(mime: Option<&str>, name: &str) -> Icon {
    let mime = mime.unwrap_or_default();
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if mime.starts_with("image/") {
        Icon::FileImage
    } else if mime.starts_with("audio/") {
        Icon::FileMusic
    } else if mime.starts_with("video/") {
        Icon::FileVideo
    } else if mime.contains("zip")
        || mime.contains("compressed")
        || mime.contains("tar")
        || matches!(
            ext.as_str(),
            "zip" | "gz" | "tgz" | "7z" | "rar" | "xz" | "bz2" | "zst"
        )
    {
        Icon::FileArchive
    } else if mime.contains("spreadsheet")
        || mime.contains("excel")
        || matches!(ext.as_str(), "csv" | "xls" | "xlsx" | "ods")
    {
        Icon::FileSpreadsheet
    } else if mime.starts_with("text/")
        || mime == "application/pdf"
        || mime.contains("document")
        || matches!(
            ext.as_str(),
            "txt" | "md" | "pdf" | "doc" | "docx" | "odt" | "rtf"
        )
    {
        Icon::FileText
    } else if mime.contains("json")
        || mime.contains("javascript")
        || mime.contains("xml")
        || matches!(
            ext.as_str(),
            "rs" | "js"
                | "ts"
                | "py"
                | "c"
                | "h"
                | "cpp"
                | "go"
                | "java"
                | "sh"
                | "toml"
                | "yml"
                | "yaml"
        )
    {
        Icon::FileCode
    } else {
        Icon::File
    }
}

pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

/// The extension a card shows of the file `name`: that of the name the file
/// is saved under, when it is one (1 to 10 letters or digits).
fn extension(name: &str) -> Option<String> {
    let name = rustket_core::files::safe_file_name(name);
    let (_, ext) = name.rsplit_once('.')?;
    let short = (1..=10).contains(&ext.chars().count());
    (short && ext.chars().all(char::is_alphanumeric)).then(|| ext.to_uppercase())
}

fn file_card(a: &MessageAttachment, msg: &Message, cx: &Cx<'_, '_>) -> El {
    let rc = cx.rc;
    let (media, url, mime, size) = if let Some(u) = &a.audio_url {
        (Media::Audio, u.clone(), a.audio_type.clone(), a.audio_size)
    } else if let Some(u) = &a.video_url {
        (Media::Video, u.clone(), a.video_type.clone(), a.video_size)
    } else {
        (
            Media::File,
            a.title_link.clone().unwrap_or_default(),
            a.format
                .clone()
                .or_else(|| msg.file.as_ref().and_then(|f| f.mime.clone())),
            a.size.or_else(|| msg.file.as_ref().and_then(|f| f.size)),
        )
    };
    let url = rc.server.absolute(&url);
    let name = a
        .title
        .clone()
        .or_else(|| msg.file.as_ref().map(|f| f.name.clone()))
        .unwrap_or_else(|| t!("room_render.file").into_owned());
    let file = FileRef {
        mid: cx.mid.to_owned(),
        url: url.clone(),
        name: name.clone(),
        size,
        mime: mime.clone(),
    };
    let glyph = match media {
        Media::Audio => Icon::FileMusic,
        Media::Video => Icon::FileVideo,
        Media::File => file_icon(mime.as_deref(), &name),
    };
    // The file keeps the name the server gave; this one is only shown.
    let name = file_label(&name);
    let mut info = column![
        ellipsis(name.clone())
            .size(TEXT_BODY)
            .font(font_semibold())
            .width(Length::Fill)
    ]
    .spacing(2)
    .width(Length::Fill);
    let mut meta = Vec::new();
    if let Some(s) = size {
        meta.push(human_size(s));
    }
    meta.extend(extension(&name));
    let transfer = rc.state.transfer(cx.mid, &url);
    match transfer {
        Some(Transfer::Running { received, total }) => {
            let total = total.or(size).unwrap_or(0);
            let frac = if total > 0 {
                (*received as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            info = info.push(progress_bar(0.0..=1.0, frac).girth(4));
            info = info.push(
                text(
                    t!(
                        "room_render.downloading",
                        received = human_size(*received),
                        total = if total > 0 {
                            human_size(total)
                        } else {
                            "?".into()
                        }
                    )
                    .into_owned(),
                )
                .size(TEXT_CAPTION)
                .style(style::text_hint),
            );
        }
        Some(Transfer::Failed(e)) => {
            info = info.push(
                text(t!("room_render.download_failed", error = e.as_str()).into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_danger),
            );
        }
        _ => {
            info = info.push(
                text(meta.join(" · "))
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
            );
        }
    }
    let mut actions = row![].spacing(SPACE_1).align_y(Alignment::Center);
    let on = |m: RenderMsg| rc.interactive.then_some(m);
    if media != Media::File {
        actions = actions.push(small_icon_button(
            Icon::Play,
            t!("room_render.play").into_owned(),
            (!matches!(transfer, Some(Transfer::Running { .. })))
                .then(|| RenderMsg::Play(file.clone()))
                .and_then(on),
        ));
    }
    match transfer {
        Some(Transfer::Done(path)) => {
            actions = actions.push(small_icon_button(
                Icon::FolderOpen,
                t!("room_render.open_file").into_owned(),
                on(RenderMsg::OpenFile(path.clone())),
            ));
        }
        Some(Transfer::Running { .. }) => {}
        _ => {
            actions = actions.push(small_icon_button(
                Icon::Download,
                t!("room_render.download").into_owned(),
                on(RenderMsg::Download(file.clone())),
            ));
        }
    }
    let card = row![
        container(icon::sized(glyph, 24.0).style(style::text_secondary))
            .center_x(40)
            .center_y(40)
            .style(|theme: &Theme| container::Style {
                background: Some(tokens(theme).surface_sunken.into()),
                border: border::rounded(radius_sm()),
                ..container::Style::default()
            }),
        info,
        actions,
    ]
    .spacing(SPACE_3)
    .align_y(Alignment::Center);
    let mut col = column![
        container(card)
            .padding(SPACE_2)
            .max_width(420)
            .style(style::container_card)
    ]
    .spacing(SPACE_1);
    if a.kind.as_deref() != Some("file")
        && let Some(d) = description(a, cx)
    {
        col = col.push(d);
    }
    col.into()
}

fn small_icon_button(i: Icon, label: String, msg: Option<RenderMsg>) -> El {
    tooltip(
        button(container(icon::sized(i, 16.0)).center(28))
            .padding(0)
            .style(style::button_icon)
            .on_press_maybe(msg),
        label,
        TooltipPosition::Top,
    )
}

/// The avatar of a quote's or card's author. A picture from anywhere but the
/// server's own avatars costs what any picture costs, once in a row; without
/// room for it the initials are shown.
fn small_avatar(url: Option<&str>, name: &str, cx: &Cx<'_, '_>) -> El {
    let rc = cx.rc;
    let handle = url
        .filter(|u| !u.is_empty())
        .map(|u| rc.server.absolute(u))
        .filter(|u| is_server_avatar(rc.server, u) || charge_shared(u, cx))
        .and_then(|u| rc.images.get(rc.server_id, &u).map(|l| l.handle.clone()));
    avatar(
        AvatarSource::initials(name, name).with_image(handle),
        20.0,
        AvatarShape::Rounded,
    )
    .into()
}

/// Charges the picture at `url` unless the row has paid for it: one fetch and
/// one kept picture serve every place that shows it.
fn charge_shared(url: &str, cx: &Cx<'_, '_>) -> bool {
    cx.has_picture(url) || cx.charge_picture(url.to_owned(), 0)
}

/// The attachment's `text`: its `md` tree; without one, quoted and pinned
/// messages (whose `md` the server does not build) are parsed like the web
/// does, so spoilers stay hidden; other attachments (integrations) keep the
/// mrkdwn subset with `<url|label>` links.
fn text_body(a: &MessageAttachment, msg: &Message, cx: &Cx<'_, '_>) -> Option<El> {
    if let Some(md) = a.md.as_ref().filter(|md| !md.is_empty()) {
        return Some(blocks_for(md, cx));
    }
    let t = a.text.as_deref().filter(|t| !t.trim().is_empty())?;
    let pinned = matches!(
        msg.t.as_deref(),
        Some("message_pinned" | "message_pinned_e2e")
    );
    Some(if a.is_quote() || pinned {
        blocks_for(&cx.parse(t), cx)
    } else {
        mrkdwn_paragraph(t, cx, TEXT_BODY, false)
    })
}

/// A quoted message (`message_link`), possibly with nested quotes.
fn quote_card(
    a: &MessageAttachment,
    msg: &Message,
    cx: &Cx<'_, '_>,
    counter: &mut usize,
    depth: usize,
) -> El {
    let author = clean(a.author_name.as_deref().unwrap_or_default());
    let mut header = row![small_avatar(a.author_icon.as_deref(), &author, cx)]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
    header = header.push(
        ellipsis(author)
            .size(TEXT_SMALL)
            .font(font_bold())
            .width(Length::Shrink),
    );
    if let Some(ts) = a.ts {
        header = header.push(
            text(format_date_with(ts, "f", cx.rc.clock_24h, Local::now()))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        );
    }
    let mut col = column![header].spacing(SPACE_1);
    if let Some(body) = text_body(a, msg, cx) {
        col = col.push(body);
    }
    if let Some(nested) = &a.attachments {
        for n in nested {
            if depth + 1 >= MAX_NESTING {
                break;
            }
            if let Some(el) = attachment(n, msg, cx, counter, depth + 1) {
                col = col.push(el);
            }
        }
    }
    if let Some(link) = a.message_link.as_deref().and_then(safe_url)
        && let Some(host) = host_of(&link)
    {
        // Only a message of this server is jumped to; any other address is a
        // link like others.
        let site = cx.rc.workspace.settings().str("Site_Url");
        let jumps = quoted_id(cx.rc.server, site, &link).is_some();
        let label: El = if jumps {
            row![
                icon::sized(Icon::CornerUpLeft, 12.0),
                text(t!("room_render.jump_to_message").into_owned()).size(TEXT_CAPTION)
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center)
            .into()
        } else {
            text(host.clone())
                .size(TEXT_CAPTION)
                .wrapping(Wrapping::WordOrGlyph)
                .into()
        };
        if jumps || cx.charge(host.chars().count()) {
            col = col.push(
                button(label)
                    .padding(0)
                    .style(style::button_link)
                    .on_press(RenderMsg::OpenUrl(Link::beside_its_host(link))),
            );
        }
    }
    container(quote(col.into())).max_width(560).into()
}

/// A button of `words` (drawn by `label`) that opens `address`, with the host
/// beside them when they read as another place (`true` then). Without room for
/// the host in the row the words are not shown either.
fn link_button(
    words: String,
    address: String,
    label: impl Fn(String) -> Text<'static>,
    cx: &Cx<'_, '_>,
) -> Option<(El, bool)> {
    let link = Link::shown_as(&words, address, cx.home());
    let named = link.host().map(|h| format!("({h})"));
    let is_named = named.is_some();
    let content: El = match named {
        Some(host) => {
            if !cx.charge(host.chars().count()) {
                return None;
            }
            let first = leads(&words);
            let host = text(host)
                .size(TEXT_SMALL)
                .style(style::text_hint)
                .wrapping(Wrapping::WordOrGlyph);
            let line = match first {
                true => row![host, label(words)],
                false => row![label(words), host],
            };
            line.spacing(SPACE_1).wrap().into()
        }
        None => label(words).into(),
    };
    let button = button(content)
        .padding(0)
        .style(style::button_link)
        .on_press(RenderMsg::OpenUrl(link));
    Some((button.into(), is_named))
}

/// Colour bar colour of an integration attachment.
pub(crate) fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    match s.to_ascii_lowercase().as_str() {
        "good" | "green" => return Some(Color::from_rgb8(0x15, 0x8d, 0x65)),
        "warning" | "yellow" => return Some(Color::from_rgb8(0xf3, 0xbe, 0x08)),
        "danger" | "red" => return Some(Color::from_rgb8(0xec, 0x0d, 0x2a)),
        "blue" => return Some(Color::from_rgb8(0x15, 0x6f, 0xf5)),
        _ => {}
    }
    let hex = s.strip_prefix('#')?;
    let expand = |c: u8| c * 17;
    let v = |i: usize, len: usize| u8::from_str_radix(hex.get(i..i + len)?, 16).ok();
    match hex.len() {
        3 => Some(Color::from_rgb8(
            expand(v(0, 1)?),
            expand(v(1, 1)?),
            expand(v(2, 1)?),
        )),
        6 | 8 => Some(Color::from_rgb8(v(0, 2)?, v(2, 2)?, v(4, 2)?)),
        _ => None,
    }
}

fn bar(color: Option<Color>) -> El {
    container(space().width(4))
        .width(4)
        .height(Length::Fill)
        .style(move |theme: &Theme| container::Style {
            background: Some(color.unwrap_or(tokens(theme).border_strong).into()),
            border: border::rounded(radius_sm()),
            ..container::Style::default()
        })
        .into()
}

/// Integration / bot attachment card.
fn generic_card(
    a: &MessageAttachment,
    msg: &Message,
    cx: &Cx<'_, '_>,
    counter: &mut usize,
    depth: usize,
    idx: usize,
    collapsed: bool,
) -> El {
    let rc = cx.rc;
    let mut col = column![].spacing(SPACE_1).width(Length::Fill);
    if let Some(p) = a.pretext.as_deref().filter(|p| !p.trim().is_empty()) {
        col = col.push(mrkdwn_paragraph(p, cx, TEXT_BODY, false));
    }
    if let Some(name) = a.author_name.as_deref().filter(|n| !n.is_empty()) {
        let name = clean(name);
        let mut r = row![small_avatar(a.author_icon.as_deref(), &name, cx)]
            .spacing(SPACE_2)
            .align_y(Alignment::Center);
        let label = |name: String| {
            let label = text(name).size(TEXT_SMALL).font(font_semibold());
            label.wrapping(Wrapping::WordOrGlyph)
        };
        r = match a.author_link.as_deref().and_then(safe_url) {
            Some(l) => r.push(link_button(name, l, label, cx).map(|(b, _)| b)),
            None => r.push(label(name)),
        };
        col = col.push(r);
    }
    let has_title = a.title.as_deref().is_some_and(|t| !t.is_empty());
    if let Some(title) = a.title.as_deref().filter(|t| !t.is_empty()) {
        let title = clean(cx.take(title));
        let label = |title: String| {
            let label = text(title).size(TEXT_BODY).font(font_bold());
            label.wrapping(Wrapping::WordOrGlyph)
        };
        let title_el: Option<El> = match a
            .title_link
            .as_deref()
            .map(|l| rc.server.absolute(l))
            .and_then(|l| safe_url(&l))
        {
            // A host may take the whole width: the chevron comes first then.
            Some(l) => link_button(title, l, label, cx).map(|(b, named)| match named {
                true => container(b).width(Length::Fill).into(),
                false => b,
            }),
            None => Some(label(title).into()),
        };
        col = col.push(
            row![]
                .push(title_el)
                .push(collapse_button(cx, idx, collapsed))
                .spacing(SPACE_1)
                .align_y(Alignment::Center),
        );
    }
    if !(collapsed && has_title) {
        if let Some(body) = text_body(a, msg, cx) {
            col = col.push(body);
        }
        if let Some(fields) = &a.fields {
            col = col.push(fields_grid(fields, cx));
        }
        if a.image_url.is_some() {
            col = col.push(image_attachment(a, cx));
        } else if let Some(url) = a.thumb_url.as_deref().map(|u| rc.server.absolute(u))
            && charge_shared(&url, cx)
            && let Some(l) = rc.images.get(rc.server_id, &url)
        {
            col = col.push(
                image(l.handle.clone())
                    .width(80)
                    .height(80)
                    .content_fit(ContentFit::Cover),
            );
        }
        if let Some(nested) = &a.attachments {
            for n in nested {
                if depth + 1 >= MAX_NESTING {
                    break;
                }
                if let Some(el) = attachment(n, msg, cx, counter, depth + 1) {
                    col = col.push(el);
                }
            }
        }
    } else {
        // Collapse toggles of the cards after it keep their index.
        *counter += cards(a, depth) - 1;
    }
    let color = a.color.as_deref().and_then(parse_color);
    row![
        bar(color),
        container(col)
            .padding(Padding::ZERO.left(SPACE_2))
            .width(Length::Fill)
    ]
    .height(Length::Shrink)
    .into()
}

fn field_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn fields_grid(fields: &[AttachmentField], cx: &Cx<'_, '_>) -> El {
    let cell = |f: &AttachmentField| -> El {
        column![
            mrkdwn_paragraph(&clean(&f.title), cx, TEXT_SMALL, true),
            mrkdwn_paragraph(&field_value(&f.value), cx, TEXT_SMALL, false),
        ]
        .spacing(2)
        .width(Length::FillPortion(1))
        .into()
    };
    let mut col = column![].spacing(SPACE_2);
    let mut i = 0;
    while i < fields.len() && cx.charge(fold::BLOCK_COST) {
        let f = &fields[i];
        if f.short == Some(true)
            && fields.get(i + 1).is_some_and(|n| n.short == Some(true))
            && cx.charge(fold::BLOCK_COST)
        {
            col = col.push(row![cell(f), cell(&fields[i + 1])].spacing(SPACE_3));
            i += 2;
        } else {
            col = col.push(cell(f));
            i += 1;
        }
    }
    col.into()
}

/// A site's line in a preview longer than this may take more than a line.
const SITE_CHARS: usize = 60;

/// Most link previews shown under one message.
pub(crate) const MAX_LINK_PREVIEWS: usize = 10;

/// Link previews from `urls[].meta` (skipping `ignoreParse`), at most
/// [`MAX_LINK_PREVIEWS`], together one part of the row `budget`.
pub(super) fn link_previews(msg: &Message, rc: &RenderCtx<'_>, budget: &mut Budget) -> Vec<El> {
    let Some(urls) = &msg.urls else {
        return Vec::new();
    };
    let data: Vec<(usize, PreviewData)> = urls
        .iter()
        .enumerate()
        .filter(|(_, u)| u.ignore_parse != Some(true))
        .filter_map(|(i, u)| Some((i, preview_data(u)?)))
        .take(MAX_LINK_PREVIEWS)
        .collect();
    if data.is_empty() {
        return Vec::new();
    }
    let level = rc.state.level(&msg.id, fold::EXPAND_PREVIEWS);
    let Shown::Upto(chars) = budget.next(level) else {
        return Vec::new();
    };
    let cx = Cx::new(rc, &msg.id, Some(msg));
    cx.start_part(chars, level == 0);
    let mut out = Vec::new();
    for (i, d) in data {
        // A preview whose host has no room is left out.
        let host = host_of(&urls[i].url).map_or(0, |h| h.chars().count());
        if !cx.charge(fold::BLOCK_COST) || !cx.fits(host) {
            break;
        }
        out.push(link_preview(&urls[i], d, PREVIEW_BASE + i, &cx));
    }
    let spent = cx.spent_of(chars);
    budget.spend(spent.used);
    if let Some(c) = super::part_controls_line(&msg.id, fold::EXPAND_PREVIEWS, level, spent.cut, rc)
    {
        out.push(c);
    }
    out
}

pub(crate) use rustket_core::link_preview::{PreviewData, preview_data};

fn link_preview(u: &MessageUrl, d: PreviewData, idx: usize, cx: &Cx<'_, '_>) -> El {
    let rc = cx.rc;
    // The host stands above, before the name of the site.
    let target = safe_url(&u.url).map(Link::beside_its_host);
    let collapsed = rc.state.is_toggled(cx.mid, idx);
    let mut head = row![].spacing(SPACE_1).align_y(Alignment::Center);
    if let Some(site) = &d.site {
        let site = clean(cx.take(site));
        // As above: a line that may take the whole width.
        let width = match site.chars().count() > SITE_CHARS {
            true => Length::Fill,
            false => Length::Shrink,
        };
        head = head.push(
            text(site)
                .size(TEXT_CAPTION)
                .style(style::text_hint)
                .wrapping(Wrapping::WordOrGlyph)
                .width(width),
        );
    }
    head = head.push(collapse_button(cx, idx, collapsed));
    let mut col = column![head].spacing(SPACE_1).width(Length::Fill);
    if !collapsed {
        if let Some(title) = &d.title {
            let label: Text<'static> = text(clean(cx.take(title)))
                .size(TEXT_BODY)
                .font(font_semibold())
                .wrapping(Wrapping::WordOrGlyph);
            let title_el: El = match &target {
                Some(l) => button(label)
                    .padding(0)
                    .style(style::button_link)
                    .on_press(RenderMsg::OpenUrl(l.clone()))
                    .into(),
                None => label.into(),
            };
            col = col.push(title_el);
        }
        if let Some(desc) = &d.description {
            let short = super::char_prefix(desc, 300);
            col = col.push(
                prose(cx.take(short).to_owned())
                    .size(TEXT_SMALL)
                    .style(style::text_secondary),
            );
        }
        if let Some(img) = d.image.as_deref().and_then(safe_url)
            && charge_shared(&img, cx)
            && let Some(l) = rc.images.get(rc.server_id, &img)
        {
            let (w, h) = fit_size(l.width as f32, l.height as f32, MAX_W, 200.0);
            let pic = image(l.handle.clone())
                .width(w)
                .height(h)
                .content_fit(ContentFit::Contain)
                .border_radius(radius_sm());
            let pic_el: El = match &target {
                Some(t) => button(pic)
                    .padding(0)
                    .style(style::button_bare)
                    .on_press(RenderMsg::OpenUrl(t.clone()))
                    .into(),
                None => pic.into(),
            };
            col = col.push(pic_el);
        }
    }
    container(
        row![
            bar(None),
            container(col)
                .padding(Padding::ZERO.left(SPACE_2))
                .width(Length::Fill)
        ]
        .height(Length::Shrink),
    )
    .max_width(480)
    .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_fit() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(25 * 1024 * 1024), "25 MB");
        assert_eq!(fit_size(1600.0, 1200.0, 360.0, 300.0), (360.0, 270.0));
        assert_eq!(fit_size(100.0, 50.0, 360.0, 300.0), (100.0, 50.0));
        assert_eq!(fit_size(0.0, 0.0, 360.0, 300.0), (240.0, 180.0));
    }

    /// A card shows the extension the saved file has, and only a short one.
    #[test]
    fn extensions_are_short_words() {
        for (name, ext) in [
            ("report.pdf", Some("PDF")),
            ("a.tar.gz", Some("GZ")),
            ("song.mp3", Some("MP3")),
            ("a.документ", Some("ДОКУМЕНТ")),
            ("a.0123456789", Some("0123456789")),
            ("a.0123456789a", None),
            ("Notes of 3. December", None),
            ("a.p\u{2029}df", Some("PDF")),
            ("a.p d", None),
            ("noext", None),
            ("a.", None),
            (".profile", None),
        ] {
            assert_eq!(extension(name).as_deref(), ext, "{name:?}");
        }
    }

    #[test]
    fn icons_and_colors() {
        assert_eq!(
            char::from(file_icon(Some("application/zip"), "a.zip")),
            char::from(Icon::FileArchive)
        );
        assert_eq!(
            char::from(file_icon(None, "notes.md")),
            char::from(Icon::FileText)
        );
        assert_eq!(
            char::from(file_icon(Some("audio/ogg"), "x")),
            char::from(Icon::FileMusic)
        );
        assert_eq!(
            char::from(file_icon(None, "main.rs")),
            char::from(Icon::FileCode)
        );
        assert_eq!(char::from(file_icon(None, "blob")), char::from(Icon::File));
        assert_eq!(parse_color("#ff0000"), Some(Color::from_rgb8(255, 0, 0)));
        assert_eq!(parse_color("#0f0"), Some(Color::from_rgb8(0, 255, 0)));
        assert!(parse_color("good").is_some());
        assert_eq!(parse_color("nope"), None);
    }
}
