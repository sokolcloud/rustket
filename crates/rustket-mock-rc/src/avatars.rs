//! `/avatar/…` in the shapes of Rocket.Chat 8.9.1 (`server/routes/avatar`),
//! but for every client, signed in or not.

use serde_json::Value;

use crate::mock_rc::{Reply, Request};

/// An invented pattern, 88 by 88 pixels.
pub const PICTURE: &[u8] = include_bytes!("avatar.png");
const COLOURS: [&str; 6] = [
    "#158D65", "#7F1B9F", "#B68D00", "#E26D0E", "#10529E", "#6C727A",
];

/// What the server has for a user.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Letter,
    Png,
    NotFound,
}

impl Look {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "letter" => Self::Letter,
            "png" => Self::Png,
            "not-found" => Self::NotFound,
            _ => return None,
        })
    }

    pub fn reply(self, name: &str, r: &Request) -> Reply {
        match self {
            Self::Letter => headers(Reply::raw(200, "image/svg+xml", letter(name, size(r))))
                .header("last-modified", "Thu, 01 Jan 2015 00:00:00 GMT"),
            Self::Png => stored("image/png", PICTURE),
            Self::NotFound => Reply::raw(404, "text/plain", ""),
        }
    }
}

/// A picture that the server holds.
pub fn stored(mime: &str, bytes: &[u8]) -> Reply {
    headers(Reply::bytes(200, mime, bytes.to_vec()))
}

fn headers(reply: Reply) -> Reply {
    reply
        .header("cache-control", "public, max-age=3600")
        .header("content-disposition", "inline")
}

fn size(r: &Request) -> i64 {
    match r.query_param("size").and_then(|s| s.parse().ok()) {
        None | Some(0) => 200,
        Some(size) => i64::clamp(size, 16, 1024),
    }
}

/// `renderSVGLetters` with one letter. JavaScript counts and cuts a text in
/// UTF-16 units: half an emoji becomes U+FFFD.
fn letter(name: &str, size: i64) -> String {
    let colour = COLOURS[name.encode_utf16().count() % COLOURS.len()];
    let first = name.encode_utf16().next();
    let first = first.map(|unit| char::from_u32(unit.into()).unwrap_or('\u{fffd}'));
    let first: String = first.into_iter().flat_map(char::to_uppercase).collect();
    let font = size as f64 / 1.6;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"{colour}\"/>\n\
         <text x=\"50%\" y=\"50%\" dy=\"0.36em\" text-anchor=\"middle\" pointer-events=\"none\" \
         fill=\"#ffffff\" font-family=\"'Helvetica', 'Arial', 'Lucida Grande', 'sans-serif'\" \
         font-size=\"{font}\">\n{first}\n</text>\n</svg>"
    )
}

/// `roomCoordinator.getRoomName`: whose letter a room without a picture has.
pub fn room_name<'a>(room: &'a Value, sub: Option<&'a Value>, special: bool) -> &'a str {
    let direct = room["t"] == "d";
    let shown = |key: &str| {
        let sub = sub.filter(|_| direct).and_then(|s| s[key].as_str());
        room[key].as_str().or(sub)
    };
    // A direct room has no names of its own, and the server then takes the
    // user names even where real names are shown.
    let name = shown("name").unwrap_or_default();
    if special && !direct {
        shown("fname").unwrap_or(name)
    } else {
        name
    }
}
