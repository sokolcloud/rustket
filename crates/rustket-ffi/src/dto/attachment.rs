//! A message's attachments as a host shows them (the desktop's
//! `room/render/attachments.rs` without its widgets): images, files, quoted
//! messages, integration cards, link previews and removed files. Nested
//! attachments (a quote's own quote or picture) are flattened in order with a
//! `depth`, as rich text flattens quotes, so that no record refers to itself.

use std::cell::Cell;

use rocketchat::ServerUrl;
use rocketchat::models::{Message, MessageAttachment, MessageUrl};
use rustket_core::deeplink::quoted_id;
use rustket_core::e2e::files;
use rustket_core::files::clean_file_name;
use rustket_core::link_preview::preview_data;
use rustket_core::links::{Home, host_of, named_host};

use rocketchat::models::md;

use super::rich::{MAX_URL_LEN, RichContext, RichText, TextSource, attachment_text, safe_url};
use super::text::{MAX_ID_LEN, MAX_LABEL, cut_at, is_blank_text, label, line, shown_label};

/// How deep attachments nest as the desktop shows them: a message's own
/// (depth 0), a quote's attachments (1) and theirs (2).
pub(crate) const MAX_DEPTH: u8 = 2;

/// The most attachment rows one message gives (link previews included): a
/// message from a hostile integration could carry thousands, and every
/// snapshot copies every row.
pub(crate) const MAX_ATTACHMENTS: usize = 32;

/// The largest image side, in pixels, that a size given by the server is
/// taken for (the desktop decodes nothing larger); outside 1..=this the size
/// is `None`.
pub(crate) const MAX_SIDE: u32 = 10_000;

/// One attachment of a message, in the order the desktop shows them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Attachment {
    /// 0 for the message's own; 1 (and 2) for the attachments of the quote
    /// or card above it at depth 0 (1): draw them inside it.
    pub depth: u8,
    /// What it shows.
    pub content: AttachmentContent,
    /// An end-to-end encrypted file of a message shown decrypted (an
    /// `Image` or a `File`): its addresses are opaque and open only through
    /// this account's `Account.fetch_asset` (an image, decrypted in memory)
    /// and `Account.download` (decrypted to the disk, its hash checked);
    /// show the file as encrypted. Name, type and size come from the
    /// decrypted message.
    #[uniffi(default = false)]
    pub encrypted: bool,
}

/// What an attachment shows. Every address is absolute and carries no
/// credentials or user info; those of `Image` and `File` (and a quote's
/// avatar) are this server's file routes, loaded with `Account.fetch_asset`;
/// `Card.link` and `LinkPreview.url` may lead anywhere. Names and labels are
/// on one line, without bidi controls, and never empty (`None` instead)
/// except `Quote.author`. What a message's attachments weigh together with
/// its text is bounded (the guide's "Rooms", the sizes of a row): a text
/// past the bound is cut and ends with a `…` span; an attachment that does
/// not fit even without its text is left out with the ones after it. The
/// message's own attachments left out (past the 32nd row or the weight) are
/// counted in `MessageRow.more_attachments`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AttachmentContent {
    /// A picture uploaded to the server.
    Image {
        /// The picture to show in the timeline: the server's thumbnail
        /// (`image_url`; at most 480×360 by default) or, for a picture the
        /// server made none for, the picture itself.
        url: String,
        /// The original for a full-screen view (`title_link` of an upload,
        /// else `url`). It may be larger than `fetch_asset` takes.
        full_url: String,
        /// The size of `url` in pixels (`image_dimensions`) when the server
        /// gives it, to reserve the place before the picture arrives: draw a
        /// placeholder of this shape. `None` without it or when a side is 0
        /// or above 10000.
        width: Option<u32>,
        height: Option<u32>,
        /// The type the server stored for `url` (`image_type`), e.g.
        /// `image/png`; the original behind `full_url` may be of another type
        /// (an SVG behind a PNG thumbnail). Decide how to decode by the
        /// `content_type` `fetch_asset` returns: never hand an SVG to a
        /// decoder that would render it.
        mime: Option<String>,
        /// The original's size in bytes (`image_size`).
        size: Option<u64>,
        /// The file name (`title`), safe to show.
        name: Option<String>,
        /// The uploader's description (`descriptionMd`, else `description`,
        /// else `image_alt`, which Rocket.Chat 8 uses for it; a text without
        /// a tree is parsed as Rocket.Chat markdown). Only for an upload.
        caption: Option<RichText>,
    },
    /// Any other uploaded file; audio and video too (`media`).
    File {
        /// The file (`audio_url`, `video_url`, else `title_link`).
        url: String,
        /// The file name (`title`, else the message's file), safe to show.
        name: Option<String>,
        /// The type the server stored (`audio_type`, `video_type`, else the
        /// message's file record).
        mime: Option<String>,
        /// Bytes (`audio_size`, `video_size`, `size`, else the file record).
        size: Option<u64>,
        media: FileMedia,
        /// The uploader's description (`descriptionMd`, else `description`
        /// parsed as Rocket.Chat markdown).
        caption: Option<RichText>,
    },
    /// A quoted message (a quote reply or a forward). Its own attachments
    /// follow it one level deeper.
    Quote {
        /// Who wrote it, as the server named them (`author_name`); empty
        /// when the server named nobody: draw no name then.
        author: String,
        /// Their avatar (`author_icon`), when it is this server's.
        avatar_url: Option<String>,
        /// When it was written (Unix milliseconds).
        ts_ms: Option<i64>,
        /// Its text (`md`, else `text` parsed as Rocket.Chat markdown);
        /// `None` when it has none (a quoted picture).
        text: Option<RichText>,
        /// The id of the quoted message when its link (`message_link`) is a
        /// permalink of this server. It names a message of this server in
        /// any room (a forward, or anything a member put into a quote), one
        /// the user may not see, or none at all: on a tap ask
        /// `Room.quote_target(row, message_id)` for its room first; without
        /// an answer it is a message of this room (`locate`, `reveal`).
        message_id: Option<String>,
        /// The host the quote's link leads to when it is no message of this
        /// server (`message_id` is `None`): nothing says then that the quoted
        /// words were ever written here. Show it with the author, whole.
        #[uniffi(default = None)]
        link_host: Option<String>,
    },
    /// An integration's card (or a picture or file of another server):
    /// what of it is plain. Its pictures and fields are not given (yet).
    /// Every field may be `None`: a card with nothing in it draws nothing
    /// itself (its nested attachments, which follow it, still show).
    Card {
        /// Its title (`title`), on one line.
        title: Option<String>,
        /// Where the title leads (`http`, `https` or `mailto` only, user
        /// info removed); `None` for an address longer than 8 KiB.
        link: Option<String>,
        /// Who it is from (`author_name`), on one line.
        author: Option<String>,
        /// `pretext` above `md` or `text`, as plain lines (an integration's
        /// markup is not parsed).
        text: Option<RichText>,
        /// The host `link` leads to, when the title reads as another place
        /// (`rustket_core::links`): show it with the title, where a long
        /// title does not push it out.
        #[uniffi(default = None)]
        link_host: Option<String>,
    },
    /// The server's preview of a link in the text (`urls[].meta`). Its
    /// picture, on another host, is not given (yet).
    LinkPreview {
        /// The link (`http`, `https` or `mailto` only, user info removed).
        url: String,
        title: Option<String>,
        /// At most 300 characters.
        description: Option<String>,
        /// The host the link opens, then the site's name:
        /// `example.org · Example`. Shown on one line, its start stays.
        site: Option<String>,
    },
    /// A file that was removed (pruned or deleted): show a placeholder.
    Removed,
}

/// What kind of file a `File` attachment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FileMedia {
    /// A recording or song (`audio_url`): a host may offer to play it.
    Audio,
    /// A video (`video_url`): a host may offer to play it.
    Video,
    /// Any other file: offer to open or save it.
    Other,
}

/// What building the attachments needs besides the message.
pub(crate) struct AttachmentContext<'a> {
    pub url: &'a ServerUrl,
    /// The `Site_Url` setting, which permalinks may name instead of `url`.
    pub site: Option<&'a str>,
    pub rich: RichContext<'a>,
    /// The message is end-to-end encrypted and shown decrypted by the
    /// account's own `Shown`: only then are the marked addresses of its
    /// encrypted files (`rustket_core::e2e::files`) given.
    pub decrypted: bool,
}

/// An attachment built without its text, and the texts that go into it.
pub(crate) struct Shell<'a> {
    row: Attachment,
    texts: Vec<TextSource<'a>>,
}

/// The attachments of `m` and then its link previews, without their texts
/// (see [`fill`]): at most [`MAX_ATTACHMENTS`] rows, weighing (as UniFFI
/// writes them) at most `room` together, and what they weigh. The first
/// that does not fit is left out with every one after it, as past the
/// 32nd, and is not built. Also how many of `m.attachments` got no row:
/// past the 32nd row or the weight `room`. The inline preview the server
/// embeds in an image (`image_preview`) is never copied: a host draws a
/// placeholder of the right shape from the pixel size.
pub(crate) fn shells<'a>(
    m: &'a Message,
    cx: &AttachmentContext<'_>,
    room: usize,
) -> (Vec<Shell<'a>>, usize, usize) {
    let mut c = Collect {
        room,
        used: 0,
        full: false,
        out: Vec::new(),
    };
    let own = m.attachments.as_deref().unwrap_or_default();
    let mut listed = 0;
    for a in own {
        if c.done() {
            break;
        }
        let before = c.out.len();
        attachment(a, m, 0, cx, &mut c);
        listed += usize::from(c.out.len() > before);
    }
    for u in preview_candidates(m) {
        if c.done() {
            break;
        }
        if let Some(content) = link_preview(u) {
            c.take(
                Attachment {
                    depth: 0,
                    content,
                    encrypted: false,
                },
                Vec::new(),
            );
        }
    }
    (c.out, c.used, own.len() - listed)
}

/// The meta keys of a link preview's title and description, as the core's
/// `preview_data` picks them.
const PREVIEW_TEXT_KEYS: &[&str] = rocketchat::bound::PREVIEW_META_KEYS.split_at(8).0;

/// The `urls[]` entries of `m` that may give a link preview: among the first
/// [`MAX_ATTACHMENTS`] entries (a member can store thousands through REST),
/// those not marked `ignoreParse` whose meta has a title or a description
/// that is not blank. Only these are parsed: an entry with only a picture
/// gives no preview here.
fn preview_candidates(m: &Message) -> impl Iterator<Item = &MessageUrl> {
    m.urls
        .iter()
        .flatten()
        .take(MAX_ATTACHMENTS)
        .filter(|u| u.ignore_parse != Some(true))
        .filter(|u| {
            PREVIEW_TEXT_KEYS
                .iter()
                .any(|k| u.meta_str(k).is_some_and(|s| !is_blank_text(s)))
        })
}

/// The attachments of `shells` with their texts, in order: each text takes
/// its weight from `budget` (at most [`super::rich::MAX_TEXT_WEIGHT`]), is
/// cut past it and ends with `…`, and is `None` when no room is left.
pub(crate) fn fill(
    shells: Vec<Shell<'_>>,
    cx: &RichContext<'_>,
    budget: &Cell<usize>,
) -> Vec<Attachment> {
    shells
        .into_iter()
        .map(|Shell { mut row, texts }| {
            let text = texts
                .iter()
                .filter_map(|t| attachment_text(t, cx, budget))
                .reduce(|mut first, next| {
                    // The text's list of blocks is written once.
                    budget.set(budget.get() + 4);
                    first.blocks.extend(next.blocks);
                    first
                });
            match &mut row.content {
                AttachmentContent::Image { caption: t, .. }
                | AttachmentContent::File { caption: t, .. }
                | AttachmentContent::Quote { text: t, .. }
                | AttachmentContent::Card { text: t, .. } => *t = text,
                AttachmentContent::LinkPreview { .. } | AttachmentContent::Removed => {}
            }
            row
        })
        .collect()
}

/// [`shells`] and [`fill`] in one: the attachments of `m` weighing, texts
/// included, at most what is left of `budget`, which they take it from.
#[cfg(test)]
pub(crate) fn attachments(
    m: &Message,
    cx: &AttachmentContext<'_>,
    budget: &Cell<usize>,
) -> Vec<Attachment> {
    let (shells, used, _) = shells(m, cx, budget.get());
    budget.set(budget.get() - used);
    fill(shells, &cx.rich, budget)
}

/// The shells collected so far and the room they have.
struct Collect<'a> {
    room: usize,
    used: usize,
    /// One did not fit: nothing more is taken.
    full: bool,
    out: Vec<Shell<'a>>,
}

impl<'a> Collect<'a> {
    fn done(&self) -> bool {
        self.full || self.out.len() >= MAX_ATTACHMENTS
    }

    /// Adds `row` when it fits; when it does not, nothing more fits.
    fn take(&mut self, row: Attachment, texts: Vec<TextSource<'a>>) -> bool {
        if self.done() {
            return false;
        }
        let w = attachment_weight(&row);
        if self.used + w > self.room {
            self.full = true;
            return false;
        }
        self.used += w;
        self.out.push(Shell { row, texts });
        true
    }
}

fn attachment<'a>(
    a: &'a MessageAttachment,
    m: &'a Message,
    depth: u8,
    cx: &AttachmentContext<'_>,
    c: &mut Collect<'a>,
) {
    if c.done() {
        return;
    }
    let (content, texts) = content_of(a, m, depth, cx);
    let nests = nests(&content);
    let encrypted = match &content {
        AttachmentContent::Image { url, .. } | AttachmentContent::File { url, .. } => {
            files::is_marked(url)
        }
        _ => false,
    };
    let row = Attachment {
        depth,
        content,
        encrypted,
    };
    if !c.take(row, texts) {
        return;
    }
    if nests && depth < MAX_DEPTH {
        for n in a.attachments.iter().flatten() {
            if c.done() {
                break;
            }
            attachment(n, m, depth + 1, cx, c);
        }
    }
}

/// What attachment `a` (of `m`, at `depth`) shows, without its texts.
fn content_of<'a>(
    a: &'a MessageAttachment,
    m: &'a Message,
    depth: u8,
    cx: &AttachmentContext<'_>,
) -> Unfilled<'a> {
    let is_file = a.kind.as_deref() == Some("file");
    if a.kind.as_deref() == Some("removed-file") {
        (AttachmentContent::Removed, Vec::new())
    } else if a.is_quote() {
        quote(a, cx)
    } else if let Some(image) = a.image_url.as_deref() {
        image_content(a, image, is_file, depth, cx).unwrap_or_else(|| card(a, cx))
    } else if a.audio_url.is_some() || a.video_url.is_some() || (is_file && a.title_link.is_some())
    {
        file_content(a, m, depth, cx).unwrap_or_else(|| card(a, cx))
    } else {
        card(a, cx)
    }
}

/// Quotes and cards show their nested attachments (the desktop's
/// `quote_card` and `generic_card`).
fn nests(content: &AttachmentContent) -> bool {
    matches!(
        content,
        AttachmentContent::Quote { .. } | AttachmentContent::Card { .. }
    )
}

/// The link (`message_link`) of the quote among `m`'s attachments whose
/// `message_id` is `quoted`, found as the row's attachments are walked
/// ([`shells`]: nested in quotes and cards down to [`MAX_DEPTH`], at most
/// [`MAX_ATTACHMENTS`] of them looked at). `None` when there is none.
pub(crate) fn quote_link<'a>(
    m: &'a Message,
    cx: &AttachmentContext<'_>,
    quoted: &str,
) -> Option<&'a str> {
    fn walk<'a>(
        list: &'a [MessageAttachment],
        m: &'a Message,
        depth: u8,
        cx: &AttachmentContext<'_>,
        quoted: &str,
        seen: &mut usize,
    ) -> Option<&'a str> {
        for a in list {
            if *seen >= MAX_ATTACHMENTS {
                return None;
            }
            *seen += 1;
            let (content, _) = content_of(a, m, depth, cx);
            if let AttachmentContent::Quote {
                message_id: Some(id),
                ..
            } = &content
                && id == quoted
            {
                return a.message_link.as_deref();
            }
            if nests(&content) && depth < MAX_DEPTH {
                let nested = a.attachments.as_deref().unwrap_or_default();
                if let Some(l) = walk(nested, m, depth + 1, cx, quoted, seen) {
                    return Some(l);
                }
            }
        }
        None
    }
    let own = m.attachments.as_deref().unwrap_or_default();
    walk(own, m, 0, cx, quoted, &mut 0)
}

/// The bytes UniFFI writes for an attachment: exactly what it weighs.
pub(crate) fn attachment_weight(a: &Attachment) -> usize {
    use super::rich::weight;
    let s = |s: &str| 4 + s.len();
    let os = |o: &Option<String>| 1 + o.as_deref().map_or(0, s);
    let rich = |r: &Option<RichText>| 1 + r.as_ref().map_or(0, weight);
    let fields = match &a.content {
        AttachmentContent::Image {
            url,
            full_url,
            width,
            height,
            mime,
            size,
            name,
            caption,
        } => {
            s(url)
                + s(full_url)
                + 1
                + width.map_or(0, |_| 4)
                + 1
                + height.map_or(0, |_| 4)
                + os(mime)
                + 1
                + size.map_or(0, |_| 8)
                + os(name)
                + rich(caption)
        }
        AttachmentContent::File {
            url,
            name,
            mime,
            size,
            media: _,
            caption,
        } => s(url) + os(name) + os(mime) + 1 + size.map_or(0, |_| 8) + 4 + rich(caption),
        AttachmentContent::Quote {
            author,
            avatar_url,
            ts_ms,
            text,
            message_id,
            link_host,
        } => {
            s(author)
                + os(avatar_url)
                + 1
                + ts_ms.map_or(0, |_| 8)
                + rich(text)
                + os(message_id)
                + os(link_host)
        }
        AttachmentContent::Card {
            title,
            link,
            link_host,
            author,
            text,
        } => os(title) + os(link) + os(link_host) + os(author) + rich(text),
        AttachmentContent::LinkPreview {
            url,
            title,
            description,
            site,
        } => s(url) + os(title) + os(description) + os(site),
        AttachmentContent::Removed => 0,
    };
    1 + 4 + fields + 1
}

/// `raw` (relative or absolute) as this server's file or image address
/// without credentials; `None` for any other address, for one longer than
/// [`MAX_URL_LEN`], and for an encrypted file's marked address (only
/// [`own_asset_marked`] keeps one).
pub(crate) fn own_asset(url: &ServerUrl, raw: &str) -> Option<String> {
    own_asset_marked(url, raw).filter(|u| !files::is_marked(u))
}

/// [`own_asset`] keeping a marked address: only for the files of a message
/// this account shows decrypted ([`file_asset`]) and the decrypted entries
/// of a files list.
pub(crate) fn own_asset_marked(url: &ServerUrl, raw: &str) -> Option<String> {
    if raw.len() > MAX_URL_LEN {
        return None;
    }
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    crate::account::rooms::asset_url(url, &url.absolute(raw)).ok()
}

/// [`own_asset`] of an attachment's file at `depth`: a marked address (an
/// encrypted file's) only at the top of a message shown decrypted
/// ([`AttachmentContext::decrypted`]), where its decrypted payload's own
/// attachments are; the pass marks no nested one. Only an address `raw` that
/// carries the mark as the pass writes it: parsing an address drops tabs and
/// line breaks, so one marked only afterwards was not marked by the pass.
fn file_asset(cx: &AttachmentContext<'_>, depth: u8, raw: &str) -> Option<String> {
    let marked = cx.decrypted && depth == 0 && files::is_marked(raw);
    own_asset_marked(cx.url, raw).filter(|u| marked || !files::is_marked(u))
}

/// An attachment's content without its text, and the texts that go into it
/// (in order, one after another).
type Unfilled<'a> = (AttachmentContent, Vec<TextSource<'a>>);

fn image_content<'a>(
    a: &'a MessageAttachment,
    image: &str,
    is_file: bool,
    depth: u8,
    cx: &AttachmentContext<'_>,
) -> Option<Unfilled<'a>> {
    let url = file_asset(cx, depth, image)?;
    let full_url = a
        .title_link
        .as_deref()
        .filter(|_| is_file)
        .and_then(|l| file_asset(cx, depth, l))
        .unwrap_or_else(|| url.clone());
    let (width, height) = match a.image_dimensions {
        Some(d) if (1..=MAX_SIDE).contains(&d.width) && (1..=MAX_SIDE).contains(&d.height) => {
            (Some(d.width), Some(d.height))
        }
        _ => (None, None),
    };
    // Only an upload's (the desktop's `attachment`); 8.x stores its
    // description as `image_alt`, shown when it has no description at all
    // and it is not the title.
    let caption = if !is_file {
        None
    } else if a.description.is_some() || a.description_md.is_some() {
        description(a)
    } else {
        a.image_alt
            .as_deref()
            .filter(|t| !is_blank_text(t) && Some(*t) != a.title.as_deref())
            .map(|alt| text_of(None, Some(alt), true))
    };
    Some((
        AttachmentContent::Image {
            url,
            full_url,
            width,
            height,
            mime: a.image_type.as_deref().and_then(clean_mime),
            size: a.image_size.or(a.size),
            name: a.title.as_deref().and_then(file_name),
            caption: None,
        },
        caption.into_iter().collect(),
    ))
}

fn text_of<'a>(md: Option<&'a md::Root>, text: Option<&'a str>, parse: bool) -> TextSource<'a> {
    TextSource {
        md,
        text,
        parse,
        links: Vec::new(),
    }
}

fn file_content<'a>(
    a: &'a MessageAttachment,
    m: &'a Message,
    depth: u8,
    cx: &AttachmentContext<'_>,
) -> Option<Unfilled<'a>> {
    // The message's record of this file: by id; a message's own file
    // without an id is its only file. A quoted file's id is the quoted
    // message's, which this message's records never name. A longer id than
    // an id may be names no record (and is compared with none).
    let id = a.file_id.as_deref().filter(|id| id.len() <= MAX_ID_LEN);
    let record = m
        .files
        .iter()
        .flatten()
        .find(|f| id.is_some_and(|id| id == f.id))
        .or_else(|| {
            m.file
                .as_ref()
                .filter(|_| depth == 0 && a.file_id.is_none())
        });
    // Types are read, not copied, until `clean_mime` has bounded them.
    let (media, raw, mime, size) = if let Some(u) = &a.audio_url {
        (FileMedia::Audio, u, a.audio_type.as_deref(), a.audio_size)
    } else if let Some(u) = &a.video_url {
        (FileMedia::Video, u, a.video_type.as_deref(), a.video_size)
    } else {
        (
            FileMedia::Other,
            a.title_link.as_ref()?,
            record.and_then(|f| f.mime.as_deref()),
            a.size,
        )
    };
    Some((
        AttachmentContent::File {
            url: file_asset(cx, depth, raw)?,
            name: a
                .title
                .as_deref()
                .or(record.map(|f| f.name.as_str()))
                .and_then(file_name),
            mime: mime
                .or_else(|| record.and_then(|f| f.mime.as_deref()))
                .and_then(clean_mime),
            size: size.or_else(|| record.and_then(|f| f.size)),
            media,
            caption: None,
        },
        description(a).into_iter().collect(),
    ))
}

/// The uploader's description: `descriptionMd`, else `description`.
fn description(a: &MessageAttachment) -> Option<TextSource<'_>> {
    match (&a.description_md, &a.description) {
        (Some(md), d) if !md.is_empty() => Some(text_of(Some(md), d.as_deref(), true)),
        (_, Some(d)) if !is_blank_text(d) => Some(text_of(None, Some(d), true)),
        _ => None,
    }
}

fn quote<'a>(a: &'a MessageAttachment, cx: &AttachmentContext<'_>) -> Unfilled<'a> {
    // The quote's own quote links (a quote of a quote) are shown by the
    // nested attachments, not as text. A longer link than a LINK target may
    // be is never one: it is not copied.
    let links: Vec<String> = a
        .attachments
        .iter()
        .flatten()
        .filter_map(|n| n.message_link.as_deref())
        .filter(|l| l.len() <= MAX_URL_LEN)
        .map(str::to_owned)
        .collect();
    let text = TextSource {
        links,
        ..text_of(
            a.md.as_ref().filter(|md| !md.is_empty()),
            a.text.as_deref(),
            true,
        )
    };
    let target = a.message_link.as_deref();
    let message_id = target.and_then(|l| quoted_id(cx.url, cx.site, l));
    let link_host = match message_id {
        Some(_) => None,
        None => target
            .filter(|l| l.len() <= MAX_URL_LEN)
            .and_then(link)
            .and_then(|l| host_of(&l)),
    };
    (
        AttachmentContent::Quote {
            author: a
                .author_name
                .as_deref()
                .map(|n| label(n, MAX_LABEL))
                .unwrap_or_default(),
            avatar_url: a.author_icon.as_deref().and_then(|i| own_asset(cx.url, i)),
            ts_ms: a.ts.map(|t| t.timestamp_millis()),
            text: None,
            message_id,
            link_host,
        },
        vec![text],
    )
}

fn card<'a>(a: &'a MessageAttachment, cx: &AttachmentContext<'_>) -> Unfilled<'a> {
    // The desktop's `generic_card`: `pretext` above the text.
    let pretext = a
        .pretext
        .as_deref()
        .filter(|p| !is_blank_text(p))
        .map(|p| text_of(None, Some(p), false));
    let body = text_of(
        a.md.as_ref().filter(|md| !md.is_empty()),
        a.text.as_deref(),
        false,
    );
    let title = a
        .title
        .as_deref()
        .map(|t| label(t, MAX_LABEL))
        .filter(|t| !t.is_empty());
    let link = a
        .title_link
        .as_deref()
        .filter(|l| l.len() <= MAX_URL_LEN && !files::is_marked(l))
        .and_then(|l| link(&cx.url.absolute(l)));
    (
        AttachmentContent::Card {
            link_host: title
                .as_deref()
                .zip(link.as_deref())
                .and_then(|(t, l)| named_host(t, l, &Home::new(cx.url, cx.site))),
            title,
            link,
            author: a
                .author_name
                .as_deref()
                .map(|n| label(n, MAX_LABEL))
                .filter(|t| !t.is_empty()),
            text: None,
        },
        pretext.into_iter().chain([body]).collect(),
    )
}

/// A link that leads elsewhere ([`safe_url`]) without user info, which
/// could show a trusted name before another host
/// (`https://bank.example@evil.example/`).
fn link(raw: &str) -> Option<String> {
    let safe = safe_url(raw)?;
    let mut u = url::Url::parse(&safe).ok()?;
    if u.username().is_empty() && u.password().is_none() {
        return Some(safe);
    }
    u.set_username("").ok()?;
    u.set_password(None).ok()?;
    Some(u.into())
}

fn link_preview(u: &MessageUrl) -> Option<AttachmentContent> {
    let url = link(&u.url)?;
    let d = preview_data(u)?;
    let description = d
        .description
        .map(|t| line(&t, MAX_LABEL))
        .filter(|t| !t.is_empty());
    let title = d
        .title
        .as_deref()
        .map(|t| label(t, MAX_LABEL))
        .filter(|t| !t.is_empty());
    if title.is_none() && description.is_none() {
        // Only a picture, which this version does not give.
        return None;
    }
    Some(AttachmentContent::LinkPreview {
        url,
        title,
        description,
        site: d
            .site
            .as_deref()
            .map(|t| label(t, MAX_LABEL))
            .filter(|t| !t.is_empty()),
    })
}

/// A name of a file: on one line, without bidi or other invisible
/// controls and separators (`rustket_core::files::clean_file_name`); `None`
/// when nothing is left.
fn file_name(raw: &str) -> Option<String> {
    // At most 200 characters are kept: no more than sixteen bytes of input
    // are read for each.
    let raw = cut_at(raw, 16 * 200);
    // `clean_file_name` gives `download` when nothing is left.
    let clean = clean_file_name(&shown_label(raw));
    (clean != "download" || raw.trim() == "download").then_some(clean)
}

/// A MIME type as `type/subtype` in lower case, from the characters MIME
/// tokens use; `None` for anything else.
pub(crate) fn clean_mime(s: &str) -> Option<String> {
    // Longer than any type with the white space a server may add around it.
    if s.len() > 2 * 127 {
        return None;
    }
    let s = s.trim();
    if s.len() > 127 {
        return None;
    }
    let s = s.to_ascii_lowercase();
    let token = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    let (kind, sub) = s.split_once('/')?;
    (s.len() <= 127 && token(kind) && token(sub)).then_some(s)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::dto::lowered;
    use crate::dto::rich::{MAX_TEXT_WEIGHT, weight};
    use rustket_core::emoji::EmojiRegistry;
    use serde_json::{Value, json};

    fn rows(m: Value, site: Option<&str>) -> Vec<Attachment> {
        rows_of(m, site, |v| serde_json::from_value(v).unwrap())
    }

    /// [`rows`] of a message built without the core's size gate (the
    /// inherent `Message::deserialize`): for the facade's own bounds, which
    /// the gate's smaller cuts would otherwise reach first.
    fn ungated_rows(m: Value, site: Option<&str>) -> Vec<Attachment> {
        rows_of(m, site, |v| Message::deserialize(v).unwrap())
    }

    fn rows_of(m: Value, site: Option<&str>, parse: impl Fn(Value) -> Message) -> Vec<Attachment> {
        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let emoji = EmojiRegistry::new();
        let cx = AttachmentContext {
            url: &url,
            site,
            rich: RichContext {
                emoji: &emoji,
                url: &url,
                site,
                real_names: false,
            },
            decrypted: false,
        };
        let mut v = json!({"_id": "m", "rid": "r", "msg": "", "u": {"_id": "u"}});
        for (k, x) in m.as_object().unwrap() {
            v[k] = x.clone();
        }
        attachments(&parse(v), &cx, &row_budget())
    }

    fn context() -> AttachmentContext<'static> {
        static URL: std::sync::LazyLock<ServerUrl> =
            std::sync::LazyLock::new(|| ServerUrl::parse("https://chat.example.com").unwrap());
        static EMOJI: std::sync::LazyLock<EmojiRegistry> =
            std::sync::LazyLock::new(EmojiRegistry::new);
        AttachmentContext {
            url: &URL,
            site: None,
            rich: RichContext {
                emoji: &EMOJI,
                url: &URL,
                site: None,
                real_names: false,
            },
            decrypted: false,
        }
    }

    fn row_budget() -> Cell<usize> {
        Cell::new(crate::dto::timeline::MAX_ROW_WEIGHT)
    }

    fn one(a: Value) -> AttachmentContent {
        let mut r = rows(json!({"attachments": [a]}), None);
        assert_eq!(r.len(), 1, "{r:?}");
        r.remove(0).content
    }

    /// A shown name keeps what only a disk would refuse.
    #[test]
    fn shown_names_keep_their_characters() {
        let name = |n| file_name(n).unwrap();
        assert_eq!(name("100%: ok?.png"), "100%: ok?.png");
        assert_eq!(name("../a\u{202E}gpj.exe"), "_agpj.exe");
        assert_eq!(file_name(" .. "), None);
    }

    /// What a hostile server or message could put into the records: other
    /// hosts, other schemes, credentials, names with separators and bidi
    /// controls, huge sizes, deep and wide nesting, huge captions.
    #[test]
    fn hostile_attachments_are_tamed() {
        // A picture of another host is no `Image` (no fetch, no address).
        assert_eq!(
            one(
                json!({"image_url": "https://evil.example/x.png", "title": "t",
                       "title_link": "javascript:alert(1)"})
            ),
            AttachmentContent::Card {
                title: Some("t".into()),
                link: None,
                author: None,
                text: None,
                link_host: None,
            }
        );
        // Credentials in a file address are dropped, user info refused.
        let AttachmentContent::Image { url, full_url, .. } = one(json!({
            "type": "file", "image_url": "/file-upload/a/x.png?rc_uid=u&rc_token=t",
            "title_link": "https://user:pw@chat.example.com/file-upload/a/x.png"}))
        else {
            panic!()
        };
        assert_eq!(url, "https://chat.example.com/file-upload/a/x.png");
        assert_eq!(full_url, url, "the original with user info is not used");
        // Another route of this server is not a file.
        assert!(matches!(
            one(json!({"type": "file", "title": "x", "title_link": "/api/v1/me"})),
            AttachmentContent::Card { .. }
        ));
        assert!(matches!(
            one(json!({"type": "file", "title_link": "file:///etc/passwd"})),
            AttachmentContent::Card { link: None, .. }
        ));
        // Names: separators, controls and bidi overrides.
        let AttachmentContent::File { name, .. } = one(json!({"type": "file",
            "title": "../../.ssh/invoice\u{202E}fdp.exe\n", "title_link": "/file-upload/a/b"}))
        else {
            panic!()
        };
        assert_eq!(name.as_deref(), Some("_.._.ssh_invoicefdp.exe_"));
        let AttachmentContent::File { name, .. } =
            one(json!({"type": "file", "title": "\u{202E} ", "title_link": "/file-upload/a/b"}))
        else {
            panic!()
        };
        assert_eq!(name, None);
        // A pixel size of a billion, a zero side, a MIME type with a parameter.
        for dims in [
            json!({"width": 1_000_000_000u64, "height": 10}),
            json!({"width": 0, "height": 10}),
        ] {
            let AttachmentContent::Image {
                width,
                height,
                mime,
                ..
            } = one(
                json!({"image_url": "/file-upload/a/x.png", "image_dimensions": dims,
                           "image_type": "image/svg+xml; charset=\"x\""}),
            )
            else {
                panic!()
            };
            assert_eq!((width, height, mime), (None, None, None));
        }
        // A quote nested twenty deep (`deepest_parsable_quote` goes as deep
        // as the parser lets a message go): three levels, as on the desktop.
        let mut deep =
            json!({"message_link": "https://chat.example.com/channel/x?msg=last", "text": "q"});
        for i in 0..20 {
            deep = json!({"message_link": format!("https://chat.example.com/channel/x?msg=m{i}"),
                          "text": "q", "attachments": [deep]});
        }
        let r = rows(json!({"attachments": [deep]}), None);
        assert_eq!(r.iter().map(|a| a.depth).collect::<Vec<_>>(), vec![0, 1, 2]);
        // A thousand attachments: the first ones only.
        let wide: Vec<Value> = (0..1000)
            .map(|i| json!({"title": format!("c{i}")}))
            .collect();
        assert_eq!(
            rows(json!({"attachments": wide}), None).len(),
            MAX_ATTACHMENTS
        );
        // A megabyte of caption: cut, plain, with the mark.
        let AttachmentContent::File { caption, .. } = one(json!({"type": "file",
            "title_link": "/file-upload/a/b", "description": "x".repeat(1 << 20)}))
        else {
            panic!()
        };
        let caption = caption.unwrap();
        assert!(weight(&caption) <= MAX_TEXT_WEIGHT);
        let shown = flat(&caption);
        assert!(shown.ends_with("x…"), "cut, then the mark");
        assert!(shown.len() > MAX_TEXT_WEIGHT - 64, "{}", shown.len());
        // A long label is cut.
        let AttachmentContent::Card { title, .. } = one(json!({"title": "t".repeat(5000)})) else {
            panic!()
        };
        assert_eq!(title.unwrap().chars().count(), MAX_LABEL);
    }

    /// The quoted id comes only from a permalink of this server (its address
    /// or `Site_Url`) and only in the form of an id.
    #[test]
    fn quoted_ids() {
        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let id = |link: &str, site: Option<&str>| quoted_id(&url, site, link);
        assert_eq!(
            id("https://chat.example.com/channel/x?msg=AbC_12-x", None).as_deref(),
            Some("AbC_12-x")
        );
        assert_eq!(id("https://evil.example/channel/x?msg=abc", None), None);
        assert_eq!(
            id(
                "https://evil.example/channel/x?msg=abc",
                Some("https://evil.example")
            )
            .as_deref(),
            Some("abc"),
            "the server names that address itself"
        );
        assert_eq!(
            id("https://chat.example.com/channel/x?msg=a%2Fb", None),
            None
        );
        assert_eq!(id("https://chat.example.com/channel/x", None), None);
        assert_eq!(id("https://chat.example.com/channel/x?msg=", None), None);
        assert_eq!(
            id("javascript:alert(1)//chat.example.com?msg=a", None),
            None
        );
    }

    /// A message nested as deep as the JSON parser lets it (its recursion
    /// limit of 128 levels: three per attachment) parses and is shown three
    /// levels deep, on a test thread's stack.
    #[test]
    fn deepest_parsable_quote() {
        let mut deep = String::from(r#"{"text":"q"}"#);
        for _ in 0..41 {
            deep = format!(
                r#"{{"text":"q","message_link":"https://chat.example.com/c/x?msg=a","attachments":[{deep}]}}"#
            );
        }
        let text =
            format!(r#"{{"_id":"m","rid":"r","msg":"","u":{{"_id":"u"}},"attachments":[{deep}]}}"#);
        let m: rocketchat::models::Message = serde_json::from_str(&text).unwrap();
        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let emoji = EmojiRegistry::new();
        let cx = AttachmentContext {
            url: &url,
            site: None,
            rich: RichContext {
                emoji: &emoji,
                url: &url,
                site: None,
                real_names: false,
            },
            decrypted: false,
        };
        assert_eq!(attachments(&m, &cx, &row_budget()).len(), 3);
        drop(m);
    }

    fn chars(r: &Option<RichText>) -> usize {
        r.as_ref().map_or(0, |r| {
            r.blocks
                .iter()
                .flat_map(|b| &b.spans)
                .map(|s| s.text.chars().count())
                .sum()
        })
    }

    /// The text of rich text, a line per block.
    fn flat(r: &RichText) -> String {
        r.blocks
            .iter()
            .map(|b| b.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn md(n: usize) -> Value {
        json!([{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "x".repeat(n)}]}])
    }

    /// The re-review's probe trees (N1): small on the wire, but rendered
    /// into many megabytes before the renderer was metered (a timestamp's
    /// fallback of 300 KB; 100 inline images without a label, each shown as
    /// its address of just under 8 KiB and linked to it, 1.6 MB; a link's
    /// target of just under 8 KiB copied into each of 2000 label spans,
    /// 16.2 MB), and two whose size is plain (empty lines, a long text).
    /// Targets stay under `MAX_URL_LEN`, so that they still link.
    fn amplifiers() -> Vec<(&'static str, Value)> {
        let leaf = |t: String| json!({"type": "PLAIN_TEXT", "value": t});
        let para = |v: Value| json!([{"type": "PARAGRAPH", "value": [v]}]);
        let target = crate::dto::rich::tests::long_target;
        let images: Vec<Value> = (0..100)
            .map(|_| {
                json!({"type": "IMAGE", "value": {
                    "src": leaf(target()), "label": leaf(String::new())}})
            })
            .collect();
        let label: Vec<Value> = (0..2000).map(|_| leaf("x".into())).collect();
        let breaks: Vec<Value> = (0..6000)
            .map(|_| json!({"type": "LINE_BREAK", "value": null}))
            .collect();
        vec![
            (
                "timestamp fallback",
                para(
                    json!({"type": "TIMESTAMP", "value": {"timestamp": "1", "format": "t"},
                    "fallback": leaf("T".repeat(300_000))}),
                ),
            ),
            (
                "image without a label",
                json!([{"type": "PARAGRAPH", "value": images}]),
            ),
            (
                "link target in every label span",
                para(json!({"type": "LINK", "value": {
                    "src": leaf(target()),
                    "label": label}})),
            ),
            ("empty lines", json!(breaks)),
            ("long text", md(1 << 19)),
        ]
    }

    /// The probes as a card's `md`, a quote's `md` and a `descriptionMd`:
    /// each text weighs at most `MAX_TEXT_WEIGHT` (exactly what UniFFI
    /// writes), and one that was cut ends with the mark. Before the meter
    /// the link probe gave 200 038 000 bytes of text and links.
    #[test]
    fn rendered_attachment_texts_are_bounded() {
        for (name, tree) in amplifiers() {
            let placed = [
                ("card", json!({"title": "t", "md": tree})),
                (
                    "quote",
                    json!({"text": "x", "md": tree,
                        "message_link": "https://chat.example.com/channel/x?msg=a"}),
                ),
                (
                    "descriptionMd",
                    json!({"type": "file", "title_link": "/file-upload/a/b", "descriptionMd": tree}),
                ),
            ];
            for (place, a) in placed {
                let rows = rows(json!({"attachments": [a]}), None);
                let text = match &rows[0].content {
                    AttachmentContent::Card { text, .. }
                    | AttachmentContent::Quote { text, .. }
                    | AttachmentContent::File { caption: text, .. } => text.clone(),
                    other => panic!("{other:?}"),
                };
                assert_eq!(lowered(rows[0].clone()), attachment_weight(&rows[0]));
                // Empty lines show nothing.
                let Some(text) = text else {
                    assert_eq!(name, "empty lines", "{place}");
                    continue;
                };
                let w = weight(&text);
                assert!(w <= MAX_TEXT_WEIGHT, "{name} as {place}: {w}");
                assert_eq!(lowered(text.clone()), w, "{name} as {place}");
                assert!(flat(&text).ends_with('…'), "{name} as {place}: cut");
                if name.starts_with("link") || name.starts_with("image") {
                    let links = text.blocks.iter().flat_map(|b| &b.spans);
                    assert!(links.filter(|s| s.link.is_some()).count() > 10);
                }
            }
        }
    }

    /// C1's message as a card's text: a target of 950 018 bytes under a
    /// label of 6600 empty bold nodes. The text is within its bound, shows
    /// the target cut, and links nowhere.
    #[test]
    fn a_card_with_a_huge_link_target_is_cheap() {
        let empty_bold: Vec<Value> = (0..6600)
            .map(|_| json!({"type": "BOLD", "value": []}))
            .collect();
        let tree = json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": crate::dto::rich::tests::target(950_018)},
            "label": empty_bold}}]}]);
        let AttachmentContent::Card { text, .. } = one(json!({"title": "c", "md": tree})) else {
            panic!()
        };
        let text = text.unwrap();
        let w = weight(&text);
        assert!(w <= MAX_TEXT_WEIGHT, "{w}");
        assert_eq!(lowered(text.clone()), w);
        let spans: Vec<_> = text.blocks.iter().flat_map(|b| &b.spans).collect();
        assert!(spans.iter().all(|s| s.link.is_none()));
        assert!(flat(&text).ends_with("l…"));
    }

    /// An address is length-tested before anything reads it: a card's link
    /// or a quote's permalink longer than [`MAX_URL_LEN`] is none, even when
    /// it is white space around a valid one (which trimming would keep);
    /// a card with a 15 MB link (`card_link_15m` of check 3) has no link.
    #[test]
    fn overlong_card_and_quote_links_are_refused_first() {
        let padded = |l: &str| format!("{l}{}", " ".repeat(MAX_URL_LEN));
        let card_link = |l: &str| match one(json!({"title": "c", "title_link": l})) {
            AttachmentContent::Card { link, .. } => link,
            other => panic!("{other:?}"),
        };
        let ok = "https://e.example/a";
        assert_eq!(card_link(ok), safe_url(ok));
        assert!(card_link(ok).is_some());
        assert_eq!(card_link(&padded(ok)), None);
        let huge = crate::dto::rich::tests::target(15_000_000);
        let content = one(json!({"title": "c", "title_link": huge}));
        let AttachmentContent::Card { link: None, .. } = &content else {
            panic!("{content:?}")
        };
        let bytes = lowered(Attachment {
            content,
            depth: 0,
            encrypted: false,
        });
        assert!(bytes < 64, "{bytes}");
        eprintln!("a card with a 15 MB link: {bytes} bytes");

        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let permalink = "https://chat.example.com/channel/x?msg=abc";
        assert_eq!(quoted_id(&url, None, permalink).as_deref(), Some("abc"));
        assert_eq!(quoted_id(&url, None, &padded(permalink)), None);
    }

    /// `quote_links_1m` of check 4: a card holding a quote whose nested
    /// attachments carry 1 MB permalinks. Those links are never quote links
    /// (longer than any LINK target), so they are not copied into the
    /// quote's text source; the row shows what it showed when they were.
    #[test]
    fn overlong_nested_permalinks_are_not_collected() {
        let long = format!(
            "https://other.example/channel/x?msg={}",
            "a".repeat(1_000_000)
        );
        let link = json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": "https://e.example/x"},
            "label": [{"type": "PLAIN_TEXT", "value": "x"}]}}]}]);
        let short = "https://other.example/channel/x?msg=abc";
        let quoted = json!({"message_link": short, "text": "q", "md": link,
        "attachments": [
            {"message_link": long, "text": "n"},
            {"message_link": short, "text": "n"},
        ]});
        let a: MessageAttachment = serde_json::from_value(quoted.clone()).unwrap();
        let (_, texts) = quote(&a, &context());
        assert_eq!(texts[0].links, vec![short.to_owned()]);

        let r = rows(
            json!({"attachments": [{"title": "c", "attachments": [quoted]}]}),
            None,
        );
        let shown: Vec<(u8, String)> = r
            .iter()
            .map(|a| {
                let text = match &a.content {
                    AttachmentContent::Card { text, .. }
                    | AttachmentContent::Quote { text, .. } => {
                        text.as_ref().map(flat).unwrap_or_default()
                    }
                    other => panic!("{other:?}"),
                };
                (a.depth, text)
            })
            .collect();
        let want = [(0, ""), (1, "x"), (2, "n"), (2, "n")].map(|(d, t)| (d, t.to_owned()));
        assert_eq!(shown, want);
        let AttachmentContent::Quote {
            text: Some(t),
            message_id: None,
            ..
        } = &r[1].content
        else {
            panic!("{:?}", r[1])
        };
        let span = &t.blocks[0].spans[0];
        assert_eq!(span.link.as_deref(), Some("https://e.example/x"));
        let bytes: usize = r.iter().cloned().map(lowered).sum();
        assert!(bytes < 1024, "{bytes}");
    }

    /// A file's record is found by an id of at most 255 bytes: a longer
    /// `fileId` names no record and is compared with none.
    #[test]
    fn overlong_file_ids_name_no_record() {
        let file = |id: &str| {
            let r = rows(
                json!({"attachments": [{"type": "file", "title_link": "/file-upload/f1/r.txt",
                    "fileId": id}],
                    "files": [{"_id": id, "name": "r.txt", "type": "text/plain", "size": 5}]}),
                None,
            );
            match &r[0].content {
                AttachmentContent::File {
                    name, mime, size, ..
                } => (name.clone(), mime.clone(), *size),
                other => panic!("{other:?}"),
            }
        };
        let id = "f".repeat(MAX_ID_LEN);
        let found = (
            Some("r.txt".to_owned()),
            Some("text/plain".to_owned()),
            Some(5),
        );
        assert_eq!(file(&id), found);
        assert_eq!(file(&format!("{id}f")), (None, None, None));
    }

    /// One message with 32 cards of the link probe, and one with 32 long
    /// texts: all its attachments together weigh at most the row's budget
    /// (`MAX_ROW_WEIGHT`). Before the meter: 1 600 304 456 bytes.
    #[test]
    fn one_messages_attachments_are_bounded() {
        let link = amplifiers().swap_remove(2).1;
        for tree in [link, md(6000)] {
            let wide: Vec<Value> = (0..32).map(|_| json!({"title": "c", "md": tree})).collect();
            let budget = row_budget();
            let r = attachments(
                &serde_json::from_value(json!({"_id": "m", "rid": "r", "msg": "",
                    "u": {"_id": "u"}, "attachments": wide}))
                .unwrap(),
                &context(),
                &budget,
            );
            let total: usize = r.iter().map(attachment_weight).sum();
            let measured: usize = r.iter().cloned().map(lowered).sum();
            assert_eq!(total, measured);
            assert!(total <= crate::dto::timeline::MAX_ROW_WEIGHT, "{total}");
            assert_eq!(budget.get(), crate::dto::timeline::MAX_ROW_WEIGHT - total);
            eprintln!("32 cards: {} rows, {total} bytes", r.len());
        }
        // 32 texts of 6000 characters fit whole.
        let wide: Vec<Value> = (0..32)
            .map(|_| json!({"title": "c", "md": md(6000)}))
            .collect();
        let lens: Vec<usize> = rows(json!({"attachments": wide}), None)
            .iter()
            .map(|a| match &a.content {
                AttachmentContent::Card { text, .. } => chars(text),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(lens, vec![6000; MAX_ATTACHMENTS]);
        // What is left after a long body: every card without its text fits
        // first (32 × 14 bytes); then the texts, in order, are whole, cut,
        // then left out.
        let budget = Cell::new(3000);
        let wide: Vec<Value> = (0..32)
            .map(|_| json!({"title": "c", "md": md(1000)}))
            .collect();
        let r = attachments(
            &serde_json::from_value(json!({"_id": "m", "rid": "r", "msg": "",
                "u": {"_id": "u"}, "attachments": wide}))
            .unwrap(),
            &context(),
            &budget,
        );
        let total: usize = r.iter().map(attachment_weight).sum();
        assert!(total <= 3000, "{total}");
        let texts: Vec<String> = r
            .iter()
            .map(|a| match &a.content {
                AttachmentContent::Card { text, .. } => text.as_ref().map(flat).unwrap_or_default(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts.len(), MAX_ATTACHMENTS);
        assert_eq!(texts[0], "x".repeat(1000));
        assert_eq!(texts[1], "x".repeat(1000));
        assert!(texts[2].ends_with("x…"), "{}", texts[2]);
        assert!(texts[3..].iter().all(String::is_empty), "{texts:?}");
        // A budget too small even for every card without a text: a prefix.
        let budget = Cell::new(100);
        let wide: Vec<Value> = (0..32)
            .map(|_| json!({"title": "c", "md": md(1000)}))
            .collect();
        let r = attachments(
            &serde_json::from_value(json!({"_id": "m", "rid": "r", "msg": "",
                "u": {"_id": "u"}, "attachments": wide}))
            .unwrap(),
            &context(),
            &budget,
        );
        assert_eq!(r.len(), 100 / 15);
        assert!(r.iter().map(attachment_weight).sum::<usize>() <= 100);
    }

    /// Texts that come as an `md` tree are bounded as `text` is (any member
    /// can put a tree of a megabyte on their own message's attachments).
    #[test]
    fn attachment_texts_are_bounded() {
        let AttachmentContent::Card { text, .. } = one(json!({"title": "t", "md": md(1 << 19)}))
        else {
            panic!()
        };
        assert!(weight(text.as_ref().unwrap()) <= MAX_TEXT_WEIGHT);
        assert!(flat(&text.unwrap()).ends_with("x…"));
        let AttachmentContent::Quote { text, .. } = one(json!({"text": "x", "md": md(20_000),
            "message_link": "https://chat.example.com/channel/x?msg=a"}))
        else {
            panic!()
        };
        assert_eq!(chars(&text), 20_000, "a quote's md, whole");
        // A short tree beside a long text: the tree is shown (a tree with a
        // node unknown here would show the text, also cut).
        let AttachmentContent::Card { text, .. } =
            one(json!({"text": "y".repeat(1 << 19), "md": md(3)}))
        else {
            panic!()
        };
        assert_eq!(chars(&text), 3);
        let unknown = json!([{"type": "HOLOGRAM"}]);
        let AttachmentContent::Card { text, .. } =
            one(json!({"text": "y".repeat(1 << 19), "md": unknown}))
        else {
            panic!()
        };
        assert!(weight(text.as_ref().unwrap()) <= MAX_TEXT_WEIGHT);
        assert!(flat(&text.unwrap()).ends_with("y…"));
    }

    /// A quote names the message of this server it leads to, or else the host.
    #[test]
    fn a_foreign_quote_names_its_host() {
        let long = format!("https://{}evil.example/x?msg=a", "a.".repeat(100));
        for (link, id, host) in [
            ("https://chat.example.com/channel/x?msg=a", Some("a"), None),
            (
                "https://chat.example.com.evil.example/channel/x?msg=a",
                None,
                Some("chat.example.com.evil.example"),
            ),
            (
                "https://chat.example.com@evil.example/channel/x?msg=a",
                None,
                Some("evil.example"),
            ),
            (
                "https://chat.example.com:8443/channel/x?msg=a",
                None,
                Some("chat.example.com:8443"),
            ),
            (
                "https://chat.example.com/home?msg=a",
                None,
                Some("chat.example.com"),
            ),
            ("javascript:alert(1)", None, None),
            ("/channel/x", None, None),
        ] {
            let a = one(json!({"message_link": link, "author_name": "alice", "text": "hi"}));
            let AttachmentContent::Quote {
                message_id,
                link_host,
                ..
            } = a
            else {
                panic!("{link}")
            };
            assert_eq!(
                (message_id.as_deref(), link_host.as_deref()),
                (id, host),
                "{link}"
            );
        }
        let AttachmentContent::Quote { link_host, .. } = one(json!({"message_link": long})) else {
            panic!()
        };
        let host = link_host.unwrap();
        assert!(
            host.chars().count() <= 100 && host.ends_with(".evil.example"),
            "{host}"
        );
        // It is a part of what the row weighs.
        let weighed = |link: &str| {
            let r = rows(
                json!({"attachments": [{"message_link": link, "text": "hi"}]}),
                None,
            );
            assert_eq!(attachment_weight(&r[0]), lowered(r[0].clone()));
            attachment_weight(&r[0])
        };
        assert!(weighed(&long) > weighed("https://a.example/") + 80);
    }

    /// An ordinary long message (the server's default limit, 5000
    /// characters, with the usual markup) quoted: its text comes whole, as
    /// the message itself renders without any limit.
    #[test]
    fn a_long_quote_is_unchanged() {
        let text = crate::dto::rich::tests::ordinary_long_text();
        let tree = rustket_core::markdown::parse(&text);
        let a = one(json!({"text": text, "md": tree,
            "message_link": "https://chat.example.com/channel/x?msg=a"}));
        let AttachmentContent::Quote {
            text: Some(quoted), ..
        } = a
        else {
            panic!("{a:?}")
        };
        let whole = crate::dto::rich::tests::unlimited(&text, Some(tree));
        assert_eq!(quoted, whole);
        assert!(!flat(&quoted).ends_with('…'));
        let w = weight(&quoted);
        assert!(w < crate::dto::timeline::ROW_ALLOWANCE, "{w}");
        eprintln!("a quote of 5000 characters: {w} bytes");
    }

    /// N2: a message with an upload of its own that quotes a pdf (captured:
    /// the web client sends a quote reply with a file as one message). The
    /// quoted file's record is not in the payload, so it has no type; it
    /// used to take the quoting message's own `image/png`.
    #[test]
    fn a_quoted_file_keeps_no_type_of_the_quoting_upload() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/f1/f1_quoted_file_with_own_upload.json");
        let m: Message = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let url = ServerUrl::parse("http://localhost:3000").unwrap();
        let emoji = EmojiRegistry::new();
        let cx = AttachmentContext {
            url: &url,
            site: None,
            rich: RichContext {
                emoji: &emoji,
                url: &url,
                site: None,
                real_names: false,
            },
            decrypted: false,
        };
        let r = attachments(&m, &cx, &row_budget());
        let kinds: Vec<(u8, &str)> = r
            .iter()
            .map(|a| {
                let k = match &a.content {
                    AttachmentContent::Image { .. } => "image",
                    AttachmentContent::Quote { .. } => "quote",
                    AttachmentContent::File { .. } => "file",
                    _ => "other",
                };
                (a.depth, k)
            })
            .collect();
        assert_eq!(kinds, [(0, "image"), (0, "quote"), (1, "file")]);
        let AttachmentContent::Image { mime, name, .. } = &r[0].content else {
            panic!()
        };
        assert_eq!(
            (mime.as_deref(), name.as_deref()),
            (Some("image/png"), Some("own.png"))
        );
        let AttachmentContent::File {
            name, mime, size, ..
        } = &r[2].content
        else {
            panic!()
        };
        assert_eq!(name.as_deref(), Some("report.pdf"));
        assert_eq!(mime, &None, "not the quoting message's own type");
        assert_eq!(*size, Some(125));
    }

    /// Captions as the desktop shows them: only an upload's; `image_alt`
    /// only without any description and when it is not the name; markdown
    /// parsed.
    #[test]
    fn captions_follow_the_desktop() {
        let image = |extra: Value| {
            let mut a = json!({"type": "file", "title": "p.png", "image_alt": "*alt*",
                "title_link": "/file-upload/a/p.png", "image_url": "/file-upload/a/p.png"});
            for (k, v) in extra.as_object().unwrap() {
                a[k] = v.clone();
            }
            let AttachmentContent::Image { caption, .. } = one(a) else {
                panic!()
            };
            caption.map(|c| {
                let bold = c.blocks.iter().flat_map(|b| &b.spans).any(|s| s.bold);
                (flat(&c), bold)
            })
        };
        assert_eq!(image(json!({})), Some(("alt".into(), true)));
        assert_eq!(image(json!({"description": ""})), None);
        assert_eq!(image(json!({"description": "  "})), None);
        assert_eq!(image(json!({"descriptionMd": []})), None);
        assert_eq!(
            image(json!({"description": "a **b**"})),
            Some(("a b".into(), true))
        );
        assert_eq!(image(json!({"image_alt": "p.png"})), None);
        // An integration's picture of this server: the picture only.
        assert_eq!(image(json!({"type": null, "description": "d"})), None);
    }

    /// A card shows `pretext` above its text, and its link without user
    /// info (which could show a trusted name before another host).
    #[test]
    fn cards() {
        let AttachmentContent::Card { text, link, .. } = one(json!({"title": "t",
            "pretext": "before", "text": "after",
            "title_link": "https://bank.example@evil.example/login"}))
        else {
            panic!()
        };
        assert_eq!(flat(&text.unwrap()), "before\nafter");
        assert_eq!(link.as_deref(), Some("https://evil.example/login"));
        // A title that reads as another place names the host.
        for (title, link, want) in [
            (
                "https://bank.example/login",
                "https://evil.example/x",
                Some("evil.example"),
            ),
            (
                "Log in at bank.example",
                "https://evil.example/x",
                Some("evil.example"),
            ),
            ("bank.example", "https://bank.example/x", None),
            ("Build #5 failed", "https://ci.example/5", None),
            ("report.pdf", "https://ci.example/5", None),
            ("chat.example.com", "/channel/general", None),
        ] {
            let AttachmentContent::Card { link_host, .. } =
                one(json!({"title": title, "title_link": link}))
            else {
                panic!()
            };
            assert_eq!(link_host.as_deref(), want, "{title}");
        }
        // A name below the account's own server, as well as one of a list.
        let own = json!({"attachments": [{"title": "wiki.acme.lcl",
            "title_link": "https://evil.example/x"}]});
        for (site, want) in [
            (Some("https://talk.acme.lcl"), Some("evil.example")),
            (None, None),
        ] {
            let AttachmentContent::Card { link_host, .. } = &rows(own.clone(), site)[0].content
            else {
                panic!()
            };
            assert_eq!(link_host.as_deref(), want);
        }
        let AttachmentContent::Card { text, .. } = one(json!({"pretext": "only"})) else {
            panic!()
        };
        assert_eq!(flat(&text.unwrap()), "only");
    }

    /// Link previews: only `http(s)`/`mailto` links, titled ones.
    #[test]
    fn link_previews() {
        let r = rows(
            json!({"urls": [
                {"url": "javascript:alert(1)", "meta": {"pageTitle": "x"}},
                {"url": "https://a.example/p", "meta": {"ogTitle": "A\u{202E}B", "ogDescription": "d".repeat(400)}},
                {"url": "https://b.example/", "meta": {"ogImage": "https://b.example/i.png"}},
                {"url": "https://c.example/", "meta": {"pageTitle": "C"}, "ignoreParse": true},
                {"url": "https://u:p@d.example/", "meta": {"pageTitle": "D"}}
            ]}),
            None,
        );
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(
            matches!(&r[1].content, AttachmentContent::LinkPreview { url, .. } if url == "https://d.example/"),
            "user info removed: {r:?}"
        );
        let AttachmentContent::LinkPreview {
            url,
            title,
            description,
            site,
        } = &r[0].content
        else {
            panic!()
        };
        assert_eq!(url, "https://a.example/p");
        assert_eq!(title.as_deref(), Some("AB"));
        assert_eq!(description.as_ref().unwrap().chars().count(), 300);
        assert_eq!(site.as_deref(), Some("a.example"));
        // A page's own name of its site stands after the host.
        let named = rows(
            json!({"urls": [{"url": "https://evil.example/p", "meta":
                {"ogTitle": "t", "ogSiteName": "bank.example"}}]}),
            None,
        );
        assert!(
            matches!(&named[0].content, AttachmentContent::LinkPreview { site, .. }
                if site.as_deref() == Some("evil.example · bank.example")),
            "{named:?}"
        );
    }

    /// Blank tests read at most `BLANK_READ` bytes: a value whose first
    /// that many bytes are white space is blank, and its row is the row of
    /// an empty value (F1 trimmed megabytes of white space at every publish).
    /// Built without the gate, which cuts some of these fields first.
    #[test]
    fn blank_tests_read_a_bounded_prefix() {
        use crate::dto::text::{BLANK_READ, is_blank_text, trim_start_bounded};
        let padded = format!("{}x", " ".repeat(BLANK_READ));
        assert!(is_blank_text(&padded));
        assert!(!is_blank_text(&format!("{}x", " ".repeat(BLANK_READ - 1))));
        assert_eq!(trim_start_bounded(&padded), "x");
        let far = format!("{}x", " ".repeat(BLANK_READ + 3));
        assert_eq!(trim_start_bounded(&far), "   x");
        let file = |field: &str, value: &str| {
            ungated_rows(
                json!({"attachments": [{"type": "file", "title": "f.txt",
                    "title_link": "/file-upload/f/f.txt", field: value}]}),
                None,
            )
        };
        assert_eq!(file("description", &padded), file("description", ""));
        let image = |alt: &str| {
            ungated_rows(
                json!({"attachments": [{"type": "file", "title": "p.png",
                    "title_link": "/file-upload/p/p.png", "image_url": "/file-upload/p/p.png",
                    "image_alt": alt}]}),
                None,
            )
        };
        assert_eq!(image(&padded), image(""));
        let card = |pretext: &str| {
            ungated_rows(
                json!({"attachments": [{"text": "t", "pretext": pretext}]}),
                None,
            )
        };
        assert_eq!(card(&padded), card(""));
    }

    /// Only the first 32 `urls[]` entries are looked at, and only those with
    /// a title or description in their meta are parsed: thousands of entries
    /// without one (stored through REST with `parseUrls: false`) give the row
    /// of a message without them (F1 parsed each two or three times).
    #[test]
    fn url_entries_are_looked_at_up_to_the_cap() {
        let preview = json!({"url": "https://a.example/p", "meta": {"ogTitle": "A"}});
        let filler: Vec<Value> = (0..1900)
            .map(|i| {
                json!({"url": format!("https://f.example/{i}/{}", "x".repeat(8000)),
                            "meta": {"ogImage": "https://f.example/i.png"}})
            })
            .collect();
        let mut with = vec![preview.clone()];
        with.extend(filler.iter().cloned());
        assert_eq!(
            rows(json!({"urls": with}), None),
            rows(json!({"urls": [preview]}), None)
        );
        let m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": "",
            "urls": (0..1900).map(|i| json!({"url": format!("https://t.example/{i}"),
                "meta": {"pageTitle": "T"}})).collect::<Vec<_>>()
        }))
        .unwrap();
        assert_eq!(preview_candidates(&m).count(), MAX_ATTACHMENTS);
        // Entries past the cap are not looked at: no preview from them.
        let mut late = filler;
        late.push(json!({"url": "https://late.example/", "meta": {"ogTitle": "L"}}));
        assert!(rows(json!({"urls": late}), None).is_empty());
    }
}
