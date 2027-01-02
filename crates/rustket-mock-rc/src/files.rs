//! The files that the server holds and the rooms of the scene `files`, which
//! stand on those of `people`. The ids of the messages are `<rid>-<word>`,
//! that of a message's file `<message id>-file` and of its thumbnail
//! `<message id>-file-thumb`. The bytes are invented (`files/`); what is large
//! is made from a rule when it is asked for.

use std::borrow::Cow;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::changeable::one;
use crate::reading::read;
use crate::rows::{
    INES, LEO, MAYA, PRIYA, Row, SAM, TOMAS, User, merge, paragraphs, quote, quote_line,
};

/// Bytes over the 8 MiB that the app takes for a picture on the screen.
const LARGE: usize = (8 << 20) + 1;
/// Enough for a progress that can be seen.
const SLOW: usize = 3 << 20;

/// The sides that a thumbnail stays within
/// (`Message_Attachments_Thumbnails_Width` and `_Height`).
const THUMB: (u32, u32) = (480, 360);

#[derive(Clone)]
pub enum Content {
    Whole(&'static [u8]),
    /// These and zeros after them, so many bytes in all.
    Padded(&'static [u8], usize),
    /// So many bytes that repeat late.
    Rule(usize),
    Sent(Arc<Vec<u8>>),
    /// An encrypted file of a scene.
    Sealed(Arc<Vec<u8>>),
}

impl Content {
    pub fn len(&self) -> usize {
        match self {
            Self::Whole(bytes) => bytes.len(),
            Self::Padded(_, len) | Self::Rule(len) => *len,
            Self::Sent(bytes) | Self::Sealed(bytes) => bytes.len(),
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Whole(bytes) => bytes.to_vec(),
            Self::Padded(bytes, len) => {
                let mut all = bytes.to_vec();
                all.resize(*len, 0);
                all
            }
            Self::Rule(len) => (0..*len).map(|i| (i * 31 + (i >> 8)) as u8).collect(),
            Self::Sent(bytes) | Self::Sealed(bytes) => bytes.to_vec(),
        }
    }
}

/// A file at `/file-upload/<id>/…`.
#[derive(Clone)]
pub struct File {
    pub id: String,
    pub rid: String,
    pub name: String,
    pub mime: String,
    pub content: Content,
    /// What the server read in a picture: its format and sides.
    pub picture: Option<(&'static str, (u32, u32))>,
    /// The sealed name and type of an encrypted one.
    pub about: Option<Value>,
}

/// The picture shown in place of a larger one.
#[derive(Clone)]
pub struct Thumb {
    pub file: File,
    pub sides: (u32, u32),
}

impl File {
    /// The format and sides of a picture are those of its bytes.
    pub fn new(id: &str, rid: &str, name: &str, mime: &str, content: Content) -> Self {
        Self {
            id: id.into(),
            rid: rid.into(),
            name: name.into(),
            mime: mime.into(),
            picture: match &content {
                Content::Whole(bytes) | Content::Padded(bytes, _) => picture(bytes),
                _ => None,
            },
            content,
            about: None,
        }
    }

    /// The thumbnail that the server makes for a picture (`createImageThumbnail`
    /// of `FileUpload.ts`), with the bytes `content`.
    pub fn thumb(&self, content: Content) -> Option<Thumb> {
        let (_, (width, height)) = self.picture?;
        if width < THUMB.0 && height < THUMB.1 {
            return None;
        }
        let by = f64::min(
            f64::from(THUMB.0) / f64::from(width.max(1)),
            f64::from(THUMB.1) / f64::from(height.max(1)),
        );
        let side = |of: u32| (f64::from(of) * by).round().max(1.0) as u32;
        let file = Self {
            id: format!("{}-thumb", self.id),
            content,
            ..self.clone()
        };
        Some(Thumb {
            file,
            sides: (side(width), side(height)),
        })
    }

    pub fn address(&self) -> String {
        format!("/file-upload/{}/{}", self.id, encode_uri(&self.name))
    }

    /// The fields of its message (`parseFileIntoMessageAttachments` of
    /// `sendFileMessage.ts`), but for `image_preview`, a blurred picture of 32
    /// pixels that the apps do not look at.
    pub fn fields(&self, thumb: Option<&Thumb>, caption: Option<&str>) -> Value {
        let (address, size) = (self.address(), self.content.len());
        let (group, _) = self.mime.split_once('/').unwrap_or((&self.mime, ""));
        let format = |file: &Self| file.picture.map_or("", |(format, _)| format);
        let mut files = vec![json!({"_id": self.id, "name": self.name, "type": self.mime,
                                    "size": size, "format": format(self), "typeGroup": group})];
        let mut a = json!({"title": self.name, "title_link": address,
                           "title_link_download": true, "type": "file", "fileId": self.id});
        if shown_as_picture(&self.mime) {
            merge(
                &mut a,
                &json!({"image_url": address, "image_type": self.mime, "image_size": size}),
            );
            let mut sides = self.picture.map(|(_, sides)| sides);
            if let Some(caption) = caption {
                a["image_alt"] = json!(caption);
            }
            if let Some(Thumb { file, sides: small }) = thumb {
                a["image_url"] = json!(file.address());
                sides = Some(*small);
                files.push(
                    json!({"_id": file.id, "name": format!("thumb-{}", file.name),
                                  "type": file.mime, "size": file.content.len(),
                                  "format": format(file), "typeGroup": "thumb"}),
                );
            }
            if let Some((width, height)) = sides {
                a["image_dimensions"] = json!({"width": width, "height": height});
            }
        } else {
            if matches!(group, "audio" | "video") {
                a[format!("{group}_url")] = json!(address);
                a[format!("{group}_type")] = json!(self.mime);
                a[format!("{group}_size")] = json!(size);
            } else {
                a["format"] = json!(extension(&self.name));
                a["size"] = json!(size);
            }
            if let Some(caption) = caption {
                a["description"] = json!(caption);
                a["descriptionMd"] = paragraphs(caption);
            }
        }
        json!({"groupable": false, "file": files[0], "files": files, "attachments": [a]})
    }
}

/// `isImagePreviewSupported.ts`.
fn shown_as_picture(mime: &str) -> bool {
    let kind = mime.strip_prefix("image/");
    kind.is_some_and(|kind| {
        matches!(
            kind,
            "bmp" | "x-windows-bmp" | "jpeg" | "pjpeg" | "png" | "gif" | "webp" | "svg+xml"
        )
    })
}

/// `getFileExtension.ts`.
fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_uppercase(),
        _ => "file".into(),
    }
}

/// JavaScript's `encodeURI`.
fn encode_uri(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b";,/?:@&=+$-_.!~*'()#".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The format and sides of a JPEG, PNG, GIF or WebP by its head; `None` for
/// other bytes. The turn that a JPEG's EXIF data asks for is not looked at.
pub fn picture(bytes: &[u8]) -> Option<(&'static str, (u32, u32))> {
    let big = |at: usize, len: usize| {
        let part = bytes.get(at..at + len)?;
        Some(part.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    };
    let small = |at: usize, len: usize| {
        let part = bytes.get(at..at + len)?;
        Some(part.iter().rev().fold(0, |n, b| n << 8 | u32::from(*b)))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("png", (big(16, 4)?, big(20, 4)?)));
    }
    if bytes.starts_with(b"GIF8") {
        return Some(("gif", (small(6, 2)?, small(8, 2)?)));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let sides = match bytes.get(12..16)? {
            b"VP8X" => (small(24, 3)? + 1, small(27, 3)? + 1),
            b"VP8L" => {
                let bits = small(21, 4)?;
                ((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
            }
            _ => (small(26, 2)? & 0x3fff, small(28, 2)? & 0x3fff),
        };
        return Some(("webp", sides));
    }
    if !bytes.starts_with(b"\xff\xd8") {
        return None;
    }
    let mut at = 2;
    loop {
        let marker = bytes.get(at..at + 2)?;
        match marker {
            [0xff, 0xff] => at += 1,
            // A frame's head, but for the three of this range that are none.
            [0xff, 0xc0..=0xcf] if !matches!(marker[1], 0xc4 | 0xc8 | 0xcc) => {
                // Eight bits a colour, and one, three or four of these.
                if bytes.get(at + 4) != Some(&8) || !matches!(bytes.get(at + 9), Some(1 | 3 | 4)) {
                    return None;
                }
                return Some(("jpeg", (big(at + 7, 2)?, big(at + 5, 2)?)));
            }
            // The picture's own bytes begin, and there was no frame.
            [0xff, 0xd9 | 0xda] => return None,
            [0xff, _] => at += 2 + big(at + 2, 2)? as usize,
            _ => return None,
        }
    }
}

macro_rules! asset {
    ($name:literal) => {
        Content::Whole(include_bytes!(concat!("files/", $name)))
    };
}

/// A file of each kind, for the rooms of another scene: the extension, the type
/// and the bytes. The picture is too small for a thumbnail.
pub fn samples() -> [(&'static str, &'static str, Content); 5] {
    [
        ("jpg", "image/jpeg", asset!("cup-blue.jpg")),
        ("mp4", "video/mp4", asset!("ball.mp4")),
        ("mp3", "audio/mpeg", asset!("bell.mp3")),
        ("txt", "text/plain", asset!("notes.txt")),
        ("pdf", "application/pdf", asset!("plan.pdf")),
    ]
}

/// The rooms and the files in them.
struct Scene {
    files: Vec<File>,
    /// Those of the room that is being made.
    messages: Vec<Value>,
    rid: &'static str,
    /// Minutes since 08:00 on the 21st.
    minute: u32,
}

/// How a message's file differs from one that the server took today.
#[derive(Default)]
struct Odd {
    /// The bytes of the thumbnail.
    thumb: Option<Content>,
    caption: Option<&'static str>,
    /// The sides that the message says; `Some(None)`: none.
    sides: Option<Option<(u32, u32)>>,
    /// The server has lost the file.
    gone: bool,
}

impl Scene {
    fn room(&mut self, rid: &'static str) {
        self.rid = rid;
        self.minute = 0;
    }

    /// The room's messages so far, all of them read.
    fn done(&mut self, row: Row) -> Row {
        read(row, std::mem::take(&mut self.messages))
    }

    fn say(&mut self, word: &str, from: &User, text: &str, more: &Value) {
        let at = format!("{:02}:{:02}", 8 + self.minute / 60, self.minute % 60);
        self.minute += 4;
        let m = one(self.rid, word, from, &at, text, more);
        self.messages.push(m);
    }

    /// The fields of the message `word` with this file, which the server has
    /// from now on.
    fn file(&mut self, word: &str, name: &str, mime: &str, content: Content, odd: Odd) -> Value {
        let id = format!("{}-{word}", self.rid);
        let mut file = File::new(&id, self.rid, name, mime, content);
        if let Some(sides) = odd.sides {
            let format = file.picture.map_or("", |(format, _)| format);
            file.picture = sides.map(|sides| (format, sides));
        }
        let thumb = odd.thumb.and_then(|content| file.thumb(content));
        let fields = file.fields(thumb.as_ref(), odd.caption);
        if !odd.gone {
            self.files.extend(thumb.map(|thumb| thumb.file));
            self.files.push(file);
        }
        fields
    }

    /// A message with nothing but this file.
    fn post(&mut self, word: &str, from: &User, what: (&str, &str, Content), odd: Odd) {
        let (name, mime, content) = what;
        let fields = self.file(&format!("{word}-file"), name, mime, content, odd);
        self.say(word, from, "", &fields);
    }

    fn pictures(&mut self, url: &str) -> Row {
        self.room("demo-pictures");
        let thumb = |content| Odd {
            thumb: Some(content),
            ..Odd::default()
        };
        let sides = |sides| Odd {
            sides: Some(sides),
            ..Odd::default()
        };
        let jpeg = "image/jpeg";
        let bench = asset!("bench.jpg");
        self.post(
            "landscape",
            &PRIYA,
            ("workbench.jpg", jpeg, bench.clone()),
            thumb(asset!("bench-thumb.jpg")),
        );
        let landscape = self.messages[0].clone();
        self.post(
            "tall",
            &LEO,
            ("ladder.jpg", jpeg, asset!("ladder.jpg")),
            thumb(asset!("ladder-thumb.jpg")),
        );
        self.post(
            "wide",
            &LEO,
            ("shelf.jpg", jpeg, asset!("shelf.jpg")),
            thumb(asset!("shelf-thumb.jpg")),
        );
        self.post(
            "tiny",
            &SAM,
            ("dot.png", "image/png", asset!("dot.png")),
            Odd::default(),
        );
        self.post(
            "no-sides",
            &INES,
            ("cup.jpg", jpeg, asset!("cup-blue.jpg")),
            sides(None),
        );
        self.post(
            "wrong-sides",
            &INES,
            ("red cup.jpg", jpeg, asset!("cup-red.jpg")),
            sides(Some((300, 300))),
        );

        // The server makes one attachment of an upload; this one is of an app.
        let mut two = self.file(
            "two-file",
            "blue.jpg",
            jpeg,
            asset!("cup-blue.jpg"),
            Odd::default(),
        );
        let second = self.file(
            "two-file2",
            "red.jpg",
            jpeg,
            asset!("cup-red.jpg"),
            Odd::default(),
        );
        for key in ["files", "attachments"] {
            if let (Some(all), Some(more)) = (two[key].as_array_mut(), second[key].as_array()) {
                all.extend(more.iter().cloned());
            }
        }
        self.say("two", &TOMAS, "Which one is yours?", &two);

        self.post(
            "caption",
            &MAYA,
            ("my cup.jpg", jpeg, asset!("cup-blue.jpg")),
            Odd {
                caption: Some("The blue one stood by the sink."),
                ..Odd::default()
            },
        );
        let link = format!("{url}/channel/pictures?msg=demo-pictures-landscape");
        let line = "The window is new.";
        let mut md = vec![quote_line(&link, "")];
        md.extend(paragraphs(line).as_array().cloned().unwrap_or_default());
        self.say(
            "quote",
            &MAYA,
            &format!("[ ]({link})\n{line}"),
            &json!({"md": md, "urls": [{"url": link, "meta": {}, "ignoreParse": true}],
                    "attachments": [quote(&landscape, &link)]}),
        );
        self.post(
            "gif",
            &SAM,
            ("clock.gif", "image/gif", asset!("clock.gif")),
            Odd::default(),
        );
        self.post(
            "webp",
            &SAM,
            ("clock.webp", "image/webp", asset!("clock.webp")),
            Odd::default(),
        );
        self.post(
            "broken",
            &TOMAS,
            ("door.jpg", jpeg, asset!("broken.jpg")),
            sides(Some((400, 250))),
        );
        self.post(
            "svg",
            &INES,
            ("table.png", "image/png", asset!("drawing.svg")),
            sides(Some((320, 200))),
        );
        let Content::Whole(bytes) = bench else {
            unreachable!("an asset is whole");
        };
        self.post(
            "large",
            &PRIYA,
            ("scan.jpg", jpeg, Content::Padded(bytes, LARGE)),
            thumb(asset!("bench-thumb.jpg")),
        );
        self.post(
            "missing",
            &LEO,
            ("lamp.jpg", jpeg, asset!("cup-blue.jpg")),
            Odd {
                gone: true,
                ..Odd::default()
            },
        );
        self.done(Row::channel("pictures"))
    }

    fn papers(&mut self) -> Row {
        self.room("demo-files");
        let usual = Odd::default;
        self.post(
            "pdf",
            &PRIYA,
            ("plan.pdf", "application/pdf", asset!("plan.pdf")),
            Odd {
                caption: Some("The plan, two pages"),
                ..usual()
            },
        );
        self.post(
            "text",
            &LEO,
            ("friday.txt", "text/plain", asset!("notes.txt")),
            usual(),
        );
        self.post(
            "csv",
            &SAM,
            ("boxes.csv", "text/csv", asset!("boxes.csv")),
            usual(),
        );
        self.post(
            "html",
            &INES,
            ("invitation.html", "text/html", asset!("invitation.html")),
            usual(),
        );
        self.post(
            "zip",
            &MAYA,
            ("papers.zip", "application/zip", asset!("papers.zip")),
            usual(),
        );
        self.post(
            "audio",
            &TOMAS,
            ("bell.mp3", "audio/mpeg", asset!("bell.mp3")),
            usual(),
        );
        self.post(
            "video",
            &LEO,
            ("ball.mp4", "video/mp4", asset!("ball.mp4")),
            usual(),
        );
        let unknown = "application/octet-stream";
        self.post(
            "unknown",
            &TOMAS,
            ("lathe.bin", unknown, Content::Rule(4096)),
            usual(),
        );
        self.post(
            "long-name",
            &INES,
            (&long_name(), "application/pdf", asset!("plan.pdf")),
            usual(),
        );
        self.post(
            "slow",
            &PRIYA,
            ("model.bin", unknown, Content::Rule(SLOW)),
            usual(),
        );
        self.post(
            "empty",
            &SAM,
            ("empty.txt", "text/plain", Content::Whole(&[])),
            usual(),
        );
        self.post(
            "missing",
            &LEO,
            ("receipt.pdf", "application/pdf", asset!("plan.pdf")),
            Odd {
                gone: true,
                ..usual()
            },
        );
        self.thread("Who has the list of the tools?", &SAM);
        let mut fields = self.file(
            "thread-r1-file",
            "tools.csv",
            "text/csv",
            asset!("boxes.csv"),
            usual(),
        );
        fields["tmid"] = json!("demo-files-thread");
        self.say("thread-r1", &INES, "", &fields);
        self.done(Row::channel("files"))
    }

    /// The message `thread`; the next one is Inês's reply to it, `thread-r1`.
    fn thread(&mut self, text: &str, from: &User) {
        let next = self.minute + 4;
        let last = format!("2026-12-21T{:02}:{:02}:00.000Z", 8 + next / 60, next % 60);
        let more =
            json!({"tcount": 1, "tlm": last, "replies": [from.id, INES.id], "_updatedAt": last});
        self.say("thread", from, text, &more);
    }

    fn inbox(&mut self) -> Row {
        self.room("demo-inbox");
        self.say("leo", &LEO, "Put your pictures here, please.", &json!({}));
        self.thread("Who has the receipts?", &PRIYA);
        let reply = json!({"tmid": "demo-inbox-thread"});
        self.say("thread-r1", &INES, "I look for them.", &reply);
        self.done(Row::channel("inbox"))
    }

    /// A direct message: the only rooms for which the server has a setting
    /// that keeps files out.
    fn no_uploads(&mut self) -> Row {
        let rid = "demo-no-uploads";
        self.room(rid);
        self.say(
            "sam",
            &SAM,
            "I cannot send you the picture here.",
            &json!({}),
        );
        self.say("own", &MAYA, "Then put it into the inbox.", &json!({}));
        let row = Row::direct(&[SAM])
            .room(&json!({"_id": rid}))
            .sub(&json!({"_id": format!("{rid}-sub"), "rid": rid}));
        self.done(row)
    }
}

/// 300 characters, with a separator and one that turns the text around.
pub fn long_name() -> String {
    let words = "the long shelf by the window ".repeat(11);
    let start = "plans/\u{202e}";
    let room = 300 - start.chars().count() - ".pdf".len();
    let words: Cow<str> = words.chars().take(room).collect();
    format!("{start}{words}.pdf")
}

/// The rooms of the scene and what the server holds for them.
pub fn rooms(url: &str) -> (Vec<Row>, Vec<File>) {
    let mut scene = Scene {
        files: vec![],
        messages: vec![],
        rid: "",
        minute: 0,
    };
    let rows = vec![
        scene.pictures(url),
        scene.papers(),
        scene.inbox(),
        scene.no_uploads(),
    ];
    (rows, scene.files)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_sides_of_a_picture_come_from_its_head() {
        for (content, expected) in [
            (asset!("bench.jpg"), Some(("jpeg", (1600, 1000)))),
            (asset!("ladder-thumb.jpg"), Some(("jpeg", (90, 360)))),
            (asset!("dot.png"), Some(("png", (8, 8)))),
            (asset!("clock.gif"), Some(("gif", (320, 240)))),
            (asset!("clock.webp"), Some(("webp", (240, 180)))),
            (asset!("broken.jpg"), None),
            (asset!("drawing.svg"), None),
            (asset!("plan.pdf"), None),
        ] {
            assert_eq!(picture(&content.bytes()), expected);
        }
        // Cut anywhere, a head gives no sides or the right ones.
        let whole = asset!("cup-red.jpg").bytes();
        for end in 0..700 {
            let sides = picture(&whole[..end]);
            assert!(sides.is_none_or(|(_, sides)| sides == (400, 200)), "{end}");
        }
    }

    #[test]
    fn names_go_into_an_address_as_encode_uri_writes_them() {
        assert_eq!(
            encode_uri("a b/\u{202e}#?%\"é.pdf"),
            "a%20b/%E2%80%AE#?%25%22%C3%A9.pdf"
        );
        assert_eq!(long_name().chars().count(), 300);
        for (name, ext) in [("a.pdf", "PDF"), (".pdf", "file"), ("pdf", "file")] {
            assert_eq!(extension(name), ext);
        }
    }
}
