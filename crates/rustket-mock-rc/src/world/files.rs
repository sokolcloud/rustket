//! `/file-upload/…`, `rooms.media` and `rooms.mediaConfirm` as Rocket.Chat
//! 8.9.1 does them (`api/v1/rooms.ts`, `api/lib/MultipartUploadHandler.ts`,
//! `lib/media/file-upload/lib/FileUpload.ts` and `requests.ts`,
//! `ufs/ufs-filter.ts`, `meteor-methods/messages/sendFileMessage.ts`), and the
//! lists of what was sent and asked for.
//!
//! Left out: ranges and redirects to a storage, which the app does not ask
//! for; the turn of a picture by its EXIF data; a thumbnail's own bytes (it is
//! the picture itself under another address, with the sides of a thumbnail).

use super::messages::{readable, refused};
use super::sending::{came, whole};
use super::*;
use crate::answers::failure;
use crate::files::{Content, File, picture};
use sha2::{Digest as _, Sha256};

const MEDIA: &str = "/api/v1/rooms.media/";
const CONFIRM: &str = "/api/v1/rooms.mediaConfirm/";
const FILE: &str = "/file-upload/";

/// `FileUpload_MaxFileSize` where a server does not set it.
pub(super) const MOST: i64 = 104_857_600;
/// What the sent files hold together; past it the oldest go.
pub(super) const KEPT: usize = 64 << 20;

/// The one file of a multipart body.
pub(super) struct Part<'a> {
    pub(super) field: String,
    name: String,
    /// In lower case and without parameters, as the server's parser gives it.
    pub(super) mime: String,
    pub(super) bytes: &'a [u8],
}

fn find(all: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let first = what.first()?;
    let mut at = from;
    loop {
        at += all.get(at..)?.iter().position(|b| b == first)?;
        if all[at..].starts_with(what) {
            return Some(at);
        }
        at += 1;
    }
}

/// The parameter `name` of a header's value; a quoted one without its quotes
/// and backslashes.
fn parameter(value: &str, name: &str) -> Option<String> {
    let mut rest = value;
    while let Some((_, after)) = rest.split_once(';') {
        let (key, after) = after.split_once('=')?;
        let mut text = String::new();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut chars = quoted.chars();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => text.extend(chars.next()),
                    c => text.push(c),
                }
            }
            rest = chars.as_str();
        } else {
            let end = after.find(';').unwrap_or(after.len());
            text = after[..end].trim().to_owned();
            rest = &after[end..];
        }
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(text);
        }
    }
    None
}

/// One part of a multipart body.
pub(super) struct Raw<'a> {
    pub(super) field: String,
    /// The name and type of a file.
    pub(super) file: Option<(String, String)>,
    pub(super) bytes: &'a [u8],
}

/// The parts of `r`, up to one that is broken. None of a body that did not
/// come whole.
pub(super) fn parts(r: &Request) -> Vec<Raw<'_>> {
    let mut all = vec![];
    if whole(r) {
        read_parts(r, false, &mut all);
    }
    all
}

/// `cut`: the last part may have no end, and is what came of it.
fn read_parts<'a>(r: &'a Request, cut: bool, all: &mut Vec<Raw<'a>>) -> Option<()> {
    let boundary = parameter(r.header("content-type")?, "boundary")?;
    let line = format!("\r\n--{boundary}");
    let line = line.as_bytes();
    // The first boundary has no line before it.
    let mut at = r
        .raw
        .starts_with(&line[2..])
        .then_some(line.len() - 2)
        .or_else(|| find(&r.raw, line, 0).map(|at| at + line.len()))?;
    while !r.raw[at..].starts_with(b"--") {
        let head = find(&r.raw, b"\r\n\r\n", at)?;
        let end = match find(&r.raw, line, head + 4) {
            None if cut => r.raw.len(),
            end => end?,
        };
        let headers = String::from_utf8_lossy(&r.raw[at..head]);
        let header = |name: &str| {
            let mut all = headers.lines().filter_map(|line| line.split_once(':'));
            let hit = all.find(|(k, _)| k.trim().eq_ignore_ascii_case(name))?;
            Some(hit.1.trim().to_owned())
        };
        let about = header("content-disposition")?;
        let mime = header("content-type").map_or("text/plain".into(), |kind| {
            let kind = kind.split(';').next().unwrap_or_default();
            kind.trim().to_ascii_lowercase()
        });
        all.push(Raw {
            field: parameter(&about, "name").unwrap_or_default(),
            file: parameter(&about, "filename").map(|name| (name, mime)),
            bytes: r.raw.get(head + 4..end).unwrap_or_default(),
        });
        at = end + line.len();
        if at > r.raw.len() {
            break;
        }
    }
    Some(())
}

/// The first part that is a file.
pub(super) fn part<'a>(parts: &[Raw<'a>]) -> Option<Part<'a>> {
    parts.iter().find_map(|part| {
        let (name, mime) = part.file.clone()?;
        Some(Part {
            field: part.field.clone(),
            name,
            mime,
            bytes: part.bytes,
        })
    })
}

/// `getMimeType`: a type that says nothing gives way to the one of the name's
/// extension, and so does one whose own extension it is, which changes only
/// that of an `.exe`. The table is that of the types a walk sends, not the
/// server's.
fn mime_of(sent: &str, name: &str) -> String {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext);
    let exe = sent == "application/x-msdownload" && ext == Some("exe");
    if sent != "application/octet-stream" && !exe {
        return sent.to_owned();
    }
    match ext.map(str::to_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("csv") => "text/csv",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        // `mime-db` has three types for it, and this one wins.
        Some("exe") => "application/x-msdos-program",
        _ => sent,
    }
    .to_owned()
}

/// Whether `mime` is on a list of the settings (`isTypeOnList`).
fn listed(list: &str, mime: &str) -> bool {
    let group = mime.split('/').next().unwrap_or_default();
    let mut all = list.split(',').map(str::trim);
    all.any(|item| item == mime || item.strip_suffix("/*") == Some(group))
}

/// The id of a `/file-upload/<id>/<name>`.
fn asked_file(r: &Request) -> Option<&str> {
    let (id, _) = r.path.strip_prefix(FILE)?.split_once('/')?;
    Some(id).filter(|id| !id.is_empty())
}

fn count(v: &Value) -> usize {
    v.as_str().unwrap_or_default().chars().count()
}

/// `encodeURIComponent`.
fn component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn forbidden() -> Reply {
    failure(403, "unauthorized")
}

impl World {
    pub(super) fn route_files(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_prefix("GET", FILE, move |r| world.lock().file(r));
        let world = self.clone();
        mock.route_prefix("POST", MEDIA, move |r| world.lock().media(r));
        let world = self.clone();
        mock.route_prefix("POST", CONFIRM, move |r| world.confirm(r));
    }

    /// The server has these files too.
    pub fn hold(&self, files: Vec<File>) {
        self.lock().files.extend(files);
    }

    /// `GET /__mock/uploads`.
    pub fn uploads(&self) -> Value {
        let state = self.lock();
        let all = state.uploads.iter().map(|(_, entry)| entry);
        json!({"uploads": all.collect::<Vec<_>>()})
    }

    /// `GET /__mock/downloads`.
    pub fn downloads(&self) -> Value {
        let state = self.lock();
        let all = state.downloads.iter();
        let all = all.map(|(id, count)| json!({"file": id, "count": count}));
        json!({"downloads": all.collect::<Vec<_>>()})
    }

    /// Whether files come as from GridFS, the server's default storage, which
    /// compresses them for the app and so says no length.
    pub fn set_storage(&self, grid: bool) {
        self.lock().grid = grid;
    }

    /// Counts a request for a file before anything answers it.
    pub fn file_came(&self, r: &Request) {
        let Some(id) = asked_file(r) else {
            return;
        };
        let mut state = self.lock();
        match state.downloads.iter_mut().find(|(known, _)| known == id) {
            Some((_, count)) => *count += 1,
            None => state.downloads.push((id.to_owned(), 1)),
        }
    }

    /// Notes a `rooms.media` before anything answers it. One without a file or
    /// whose body did not come whole is left out, but what it showed counts.
    pub fn media_came(&self, r: &Request) {
        let rid = r.path.strip_prefix(MEDIA).unwrap_or_default();
        if !whole(r) {
            let mut all = vec![];
            read_parts(r, true, &mut all);
            self.lock().judge_cut_media(rid, &all);
            return;
        }
        let all = parts(r);
        let Some(part) = part(&all) else {
            return;
        };
        let digest = Sha256::digest(part.bytes);
        let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let mut entry = json!({"rid": rid, "file": null, "tmid": null,
                           "size": part.bytes.len(), "sha256": digest,
                           "sentMime": part.mime, "mime": mime_of(&part.mime, &part.name),
                           "nameLength": part.name.chars().count(), "textLength": 0,
                           "captionLength": 0, "confirms": 0, "confirmed": false,
                           "atMs": came(r).timestamp_millis()});
        let mut state = self.lock();
        let said = state.judge_media(rid, &digest, &all);
        merge(&mut entry, &said);
        state.uploads.push((r.at, entry));
    }

    /// The same of a `rooms.mediaConfirm`, in the entry of its file.
    pub fn confirm_came(&self, r: &Request) {
        let Some((rid, id)) = confirmed(r).filter(|_| whole(r)) else {
            return;
        };
        let sent = r.json();
        let mut state = self.lock();
        let before = state.upload(id).cloned().unwrap_or_default();
        let said = state.judge_confirm(rid, id, r, &before);
        if let Some(entry) = state.upload(id) {
            merge(entry, &said);
            let confirms = entry["confirms"].as_u64().unwrap_or(0) + 1;
            merge(
                entry,
                &json!({"tmid": sent["tmid"], "textLength": count(&sent["msg"]),
                        "captionLength": count(&sent["description"]), "confirms": confirms}),
            );
        }
    }

    fn confirm(&self, r: &Request) -> Reply {
        let mut state = self.lock();
        let (answer, m) = match state.publish(r) {
            Ok(done) => done,
            Err(reply) => return *reply,
        };
        let reply = Reply::json(200, json!({"message": answer, "success": true}));
        self.echoed(&state, reply, move |state| state.tell_sent(&m))
    }
}

/// The room and the file of a `rooms.mediaConfirm/<rid>/<file id>`.
fn confirmed(r: &Request) -> Option<(&str, &str)> {
    r.path.strip_prefix(CONFIRM)?.split_once('/')
}

impl State {
    fn upload(&mut self, id: &str) -> Option<&mut Value> {
        let mut all = self.uploads.iter_mut().map(|(_, entry)| entry);
        all.find(|entry| entry["file"] == id)
    }

    /// Whether `r` may read the files of the room: in the query, the cookies
    /// or the headers, in this order (`requestCanAccessFiles`), stand the
    /// credentials of the user, who is in the room
    /// (`FileUpload_Restrict_to_room_members`).
    fn may_read_files(&self, r: &Request, rid: &str) -> bool {
        let cookie = |name: &str| {
            let mut all = r.header("cookie")?.split(';');
            let mut all = all.by_ref().filter_map(|pair| pair.trim().split_once('='));
            all.find(|(k, _)| *k == name).map(|(_, v)| v.to_owned())
        };
        let (mut uid, mut token) = (r.query_param("rc_uid"), r.query_param("rc_token"));
        if uid.is_none() && r.header("cookie").is_some() {
            (uid, token) = (cookie("rc_uid"), cookie("rc_token"));
        }
        let uid = uid.or_else(|| r.header("x-user-id").map(str::to_owned));
        let token = token.or_else(|| r.header("x-auth-token").map(str::to_owned));
        let user = uid.is_some_and(|uid| uid == self.mock.user())
            && token.is_some_and(|token| self.mock.accepts_token(&token));
        user && self.room(rid).is_some_and(|row| row.sub.is_some())
    }

    fn file(&self, r: &Request) -> Reply {
        let file = asked_file(r).and_then(|id| self.files.iter().find(|f| f.id == id));
        let Some(file) = file else {
            return Reply::raw(404, "text/plain", "");
        };
        if !self.may_read_files(r, &file.rid) {
            return Reply::raw(403, "text/plain", "");
        }
        let place = if r.query_param("contentDisposition").as_deref() == Some("inline") {
            "inline"
        } else {
            "attachment"
        };
        let place = format!("{place}; filename*=UTF-8''{}", component(&file.name));
        let reply = Reply::bytes(200, &file.mime, file.content.bytes())
            .header("content-disposition", &place)
            .header("content-security-policy", "default-src 'none'")
            .header("cache-control", "max-age=31536000")
            .header("last-modified", "Mon, 21 Dec 2026 08:00:00 GMT");
        if self.grid {
            reply.without_length()
        } else {
            reply
        }
    }

    /// Why the server does not take this file, in its order
    /// (`MultipartUploadHandler`, then `validateFileUpload`, then `Filter`).
    fn refuses(&self, part: &Part, mime: &str, direct: bool) -> Option<Reply> {
        let is = |id: &str| self.mock.setting(id);
        let text = |id: &str| is(id).and_then(|v| v.as_str().map(str::to_owned));
        if part.field != "file" {
            return Some(coded("invalid-field"));
        }
        let most = is("FileUpload_MaxFileSize").and_then(|v| v.as_i64());
        let most = usize::try_from(most.unwrap_or(MOST)).ok();
        // The parser of the form takes 0 for no limit, the check below not.
        if most.is_some_and(|most| most > 0 && part.bytes.len() > most) {
            let text = "File size exceeds the allowed limit";
            return Some(refused("error-file-too-large", text));
        }
        if !self.is_on("FileUpload_Enabled") {
            let text = "File uploads are disabled.";
            return Some(refused("error-file-upload-disabled", text));
        }
        if direct && !self.is_on("FileUpload_Enabled_Direct") {
            let kind = "error-direct-message-file-upload-not-allowed";
            return Some(refused(
                kind,
                "File sharing not allowed in direct messages.",
            ));
        }
        if most == Some(0) && !part.bytes.is_empty() {
            let text = "File size exceeds upload limit of 0 B.";
            return Some(refused("error-file-too-large", text));
        }
        let black = text("FileUpload_MediaTypeBlackList");
        let black = black.unwrap_or_else(|| "image/svg+xml".into());
        let white = text("FileUpload_MediaTypeWhiteList").unwrap_or_default();
        let free = matches!(white.as_str(), "" | "*");
        if listed(&black, mime) || !(free || listed(&white, mime)) {
            return Some(refused(
                "error-invalid-file-type",
                "File type is not accepted.",
            ));
        }
        if part.bytes.is_empty() {
            let text = "File size (size = 0) is too small (min = 1)";
            return Some(refused("file-too-small", text));
        }
        None
    }

    fn media(&mut self, r: &Request) -> Reply {
        let rid = r.path.strip_prefix(MEDIA).unwrap_or_default();
        let Some(row) = self.room(rid).filter(|row| readable(row)) else {
            return forbidden();
        };
        let direct = row.room["t"] == "d";
        let all = parts(r);
        let Some(part) = part(&all) else {
            return refused("error-no-file", "No file uploaded");
        };
        let mut mime = mime_of(&part.mime, &part.name);
        let sealed = self.is_sealed_file(&all);
        if let Some(refusal) = self.refuses(&part, &mime, direct) {
            return refusal;
        }
        if sealed {
            if self.mock.setting("E2E_Enable_Encrypt_Files") != Some(json!(true)) {
                let text = "Encrypted file not allowed";
                return refused("error-invalid-file-type", text);
            }
            mime = "application/octet-stream".into();
        }
        let picture = picture(part.bytes);
        // Those of `uploadsOnValidate`.
        let kinds = [
            "image/bmp",
            "image/x-windows-bmp",
            "image/jpeg",
            "image/pjpeg",
            "image/png",
            "image/gif",
            "image/webp",
        ];
        if picture.is_none() && kinds.contains(&mime.as_str()) {
            // The library that reads pictures there throws; it reads no BMP.
            let text = "Error: Input file contains unsupported image format";
            return refused("ufs: cannot upload file", text);
        }
        let file = File {
            id: format!("upload-{}", self.next()),
            rid: rid.to_owned(),
            name: part.name,
            picture: picture.filter(|_| kinds.contains(&mime.as_str())),
            mime,
            content: Content::Sent(Arc::new(part.bytes.to_vec())),
            about: keys::content_of(&all).filter(|_| sealed),
        };
        let answer = json!({"file": {"_id": file.id, "url": file.address()}, "success": true});
        let mut entries = self.uploads.iter_mut();
        if let Some((_, entry)) = entries.find(|(at, _)| *at == r.at) {
            entry["file"] = json!(file.id);
        }
        self.files.push(file);
        self.forget();
        Reply::json(200, answer)
    }

    /// Lets the oldest sent files go while they hold more than
    /// `most_sent`; the last one stays.
    fn forget(&mut self) {
        let sent = |f: &File| matches!(f.content, Content::Sent(_)) && !f.id.ends_with("-thumb");
        loop {
            let mut all = self.files.iter().filter(|f| sent(f));
            let held: usize = all.clone().map(|f| f.content.len()).sum();
            let oldest = all.next().map(|f| f.id.clone());
            let Some(id) = oldest.filter(|_| held > self.most_sent && all.next().is_some()) else {
                return;
            };
            self.drop_files(&[json!(id), json!(format!("{id}-thumb"))]);
        }
    }

    pub(super) fn drop_files(&mut self, ids: &[Value]) {
        self.files.retain(|f| !ids.contains(&json!(f.id)));
    }

    /// Makes the message of the file. A file that has one gets another, and
    /// the answer is the first (`getMessageByFileIdAndUsername`), as on the
    /// server. Gives the answer and the new message.
    fn publish(&mut self, r: &Request) -> Result<(Value, Value), Box<Reply>> {
        let (rid, id) = confirmed(r).unwrap_or_default();
        if !self.room(rid).is_some_and(readable) {
            return Err(forbidden().into());
        }
        let sent = r.json();
        let at = self
            .files
            .iter()
            .position(|f| f.id == id && f.rid == rid && matches!(f.content, Content::Sent(_)));
        let Some(at) = at else {
            return Err(coded("invalid-file").into());
        };
        let caption = sent["description"].as_str();
        let most = self.most();
        if caption.is_some_and(|text| text.encode_utf16().count() as u64 > most) {
            return Err(coded("error-message-size-exceeded").into());
        }
        if let Some(name) = sent["fileName"].as_str().filter(|name| !name.is_empty()) {
            self.files[at].name = name.to_owned();
        }
        let file = self.files[at].clone();
        let thumb = file.thumb(file.content.clone());
        let mut m = file.fields(thumb.as_ref(), caption);
        merge(
            &mut m,
            &json!({"rid": rid, "msg": sent["msg"].as_str().unwrap_or_default()}),
        );
        for key in ["tmid", "t", "content"] {
            if let Some(v) = sent.get(key).filter(|v| !v.is_null()) {
                m[key] = v.clone();
            }
        }
        let m = self.take(&m)?;
        if let Some(thumb) = thumb
            && !self.files.iter().any(|f| f.id == thumb.file.id)
        {
            self.files.push(thumb.file);
        }
        if let Some(entry) = self.upload(id) {
            entry["confirmed"] = json!(true);
        }
        let me = &self.people[0].user.id;
        let mut all = self.rows.iter().flat_map(|row| &row.messages);
        let first = all.find(|m| m["file"]["_id"] == id && m["u"]["_id"] == **me);
        let mut answer = first.unwrap_or(&m).clone();
        for key in ["mentions", "channels", "groupable"] {
            answer.as_object_mut().map(|m| m.remove(key));
        }
        Ok((answer, m))
    }
}

/// A `Meteor.Error` that has a code alone.
pub(super) fn coded(kind: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": format!("[{kind}]"), "errorType": kind}),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn request(boundary: &str, body: &[u8]) -> Request {
        Request {
            method: "POST".into(),
            path: format!("{MEDIA}demo-inbox"),
            query: String::new(),
            headers: vec![
                (
                    "content-type".into(),
                    format!("multipart/form-data; boundary={boundary}"),
                ),
                ("content-length".into(), body.len().to_string()),
            ],
            body: String::new(),
            raw: body.to_vec(),
            at: Instant::now(),
        }
    }

    /// Two files of three bytes fit, and a third one lets the first go.
    #[test]
    fn the_oldest_files_go() {
        let (_mock, world) = crate::scenes::start("files").unwrap();
        let world = world.unwrap();
        world.lock().most_sent = 6;
        let body = "--xy\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\
                    \r\none\r\n--xy--\r\n";
        for _ in 0..3 {
            let reply = world.lock().media(&request("xy", body.as_bytes()));
            assert_eq!(reply.status, 200);
        }
        let state = world.lock();
        let sent = |f: &&File| matches!(f.content, Content::Sent(_));
        assert_eq!(state.files.iter().filter(sent).count(), 2);
        let answers = |id: &Value| state.files.iter().any(|f| *id == f.id);
        assert!(!answers(&json!("upload-1")) && answers(&json!("upload-3")));
        // Those of the scene stay.
        assert!(answers(&json!("demo-files-text-file")));
    }

    #[test]
    fn a_multipart_body_gives_its_file() {
        let body = "--xy\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\n{}\r\n\
                    --xy\r\nContent-Disposition: form-data; name=\"file\"; \
                    filename=\"a \\\"b\\\"; c\\\\é.txt\"\r\nContent-Type: text/plain\r\n\r\n\
                    one\r\n--x\r\n\r\ntwo\r\n--xy--\r\n";
        let r = request("xy", body.as_bytes());
        let file = part(&parts(&r)).unwrap();
        assert_eq!(file.name, "a \"b\"; c\\é.txt");
        assert_eq!(file.bytes, b"one\r\n--x\r\n\r\ntwo");
        assert_eq!(
            (file.field.as_str(), file.mime.as_str()),
            ("file", "text/plain")
        );

        // An empty one is a file, too.
        let empty = "--xy\r\nContent-Disposition: form-data; name=\"file\"; filename=\"e\"\r\n\
                     Content-Type: Text/CSV; charset=utf-8\r\n\r\n\r\n--xy--\r\n";
        let r = request("xy", empty.as_bytes());
        let file = part(&parts(&r)).unwrap();
        assert_eq!((file.bytes, file.mime.as_str()), (&b""[..], "text/csv"));

        // Cut anywhere, or another boundary: no file, and no panic.
        let end = body.find("\r\n--xy--").unwrap();
        for cut in 0..end {
            assert!(
                part(&parts(&request("xy", &body.as_bytes()[..cut]))).is_none(),
                "{cut}"
            );
        }
        assert!(part(&parts(&request("yx", body.as_bytes()))).is_none());
        let mut short = request("xy", body.as_bytes());
        short.raw.pop();
        assert!(
            part(&parts(&short)).is_none(),
            "a body that did not come whole"
        );
    }

    #[test]
    fn the_lists_of_types_take_a_whole_group() {
        assert!(listed("image/svg+xml, video/*", "video/mp4"));
        assert!(!listed("image/svg+xml", "image/png"));
        let exe = "application/x-msdos-program";
        assert_eq!(mime_of("application/octet-stream", "a.EXE"), exe);
        assert_eq!(mime_of("application/x-msdownload", "a.exe"), exe);
        assert_eq!(mime_of("text/plain", "a.pdf"), "text/plain");
    }
}
