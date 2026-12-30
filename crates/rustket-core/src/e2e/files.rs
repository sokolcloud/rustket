//! Encrypted file uploads and downloads (§3.8, §7.8).
//!
//! When a message is decrypted, the URLs of its encrypted attachments are
//! rewritten to `<absolute url>#rustket-e2e-<token>` and the file key is
//! recorded in the account's [`FileRegistry`] under the token. The token is
//! a hash of a random secret of the registry (a new one in every run), the
//! room, the message and the attachment's place, so only the registry can
//! name one and one message can never replace the key another message
//! registered for the same upload. A download of a marked URL fetches the
//! ciphertext and decrypts it as it arrives ([`Decryptor`]: AES-256-CTR,
//! 64-bit counter), then checks `hashes.sha256`. One registry per account:
//! two accounts of one process never read each other's file keys.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rocketchat::bound::text;
use rocketchat::e2e::{
    AttachmentEncryption, DecryptedMessage, E2eError, FileCipher, FileKey, FileMetadata, RoomKey,
    Sha256Hasher, random_upload_name,
};
use rocketchat::models::{FileInfo, FileItem, Message, MessageAttachment, UploadedFile};
use rocketchat::rest::{EncryptedMediaConfirm, ProgressFn, UploadSource};
use rocketchat::{RestClient, ServerUrl};

use super::{E2eApi, E2eManager, E2eManagerError, PreparedUpload, Result, UploadSealer, blocking};
use crate::Workspace;
use crate::posted_file::Confirming;

/// Starts the marker appended to the URLs of encrypted files.
pub const FRAGMENT: &str = "#rustket-e2e-";

/// Most file keys remembered per registry (oldest dropped first).
const MAX_FILES: usize = 4096;

/// Most dropped keys whose message is still known
/// ([`FileRegistry::missing_key`]).
const MAX_DROPPED: usize = 32 * 1024;

/// Most files of one message whose keys are remembered. A file beyond them
/// is marked all the same, so that its ciphertext is never taken for the
/// file; it cannot be opened.
pub const MAX_FILES_PER_MESSAGE: usize = 32;

/// A file with a longer address is not remembered.
const MAX_URL_BYTES: usize = 8 * 1024;

/// A decrypted file name is cut to this many bytes, as the gate cuts a
/// file name the server sends (`FILE_INFO`, `FILE_ITEM`).
pub const FILE_NAME_BYTES: usize = 1024;

/// A type longer than this is not remembered with a file's key.
const MAX_MIME_BYTES: usize = 255;

/// The URL without the marker, if `url` is an encrypted file URL.
pub fn strip(url: &str) -> Option<&str> {
    url.rsplit_once(FRAGMENT).map(|(base, _)| base)
}

/// The absolute form of `url` without a marker or any other fragment.
fn unmarked(server: &ServerUrl, url: &str) -> String {
    let mut abs = server.absolute(strip(url).unwrap_or(url));
    abs.truncate(abs.find('#').unwrap_or(abs.len()));
    abs
}

/// A type that may be remembered with a file's key.
fn usable_mime(mime: &str) -> Option<String> {
    (!mime.is_empty() && mime.len() <= MAX_MIME_BYTES).then(|| mime.to_owned())
}

/// Whether `url` carries the encrypted-file marker.
pub fn is_marked(url: &str) -> bool {
    strip(url).is_some()
}

/// A remembered file.
struct File {
    /// Its addresses without the marker (at most one for each URL field),
    /// each with the decrypted type the payload named for it.
    urls: Vec<(String, Option<String>)>,
    key: FileKey,
    /// `hashes.sha256`; empty (it matches nothing) when it is no hash.
    sha256: Option<String>,
}

/// A decrypted message a file belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOwner {
    pub rid: String,
    pub mid: String,
}

struct Entry {
    seq: u64,
    /// `None`: an entry of a files list.
    owner: Option<FileOwner>,
    /// `None`: dropped to make room.
    file: Option<File>,
}

#[derive(Default)]
struct Registry {
    files: HashMap<String, Entry>,
    /// The tokens of the remembered files, by [`Entry::seq`].
    kept: BTreeMap<u64, String>,
    /// The tokens of the dropped ones.
    dropped: BTreeMap<u64, String>,
    seq: u64,
    /// Entries looked at to make room.
    #[cfg(test)]
    looked_at: u64,
}

impl Registry {
    fn insert(&mut self, token: String, owner: Option<FileOwner>, file: File) {
        self.seq += 1;
        let entry = Entry {
            seq: self.seq,
            owner,
            file: Some(file),
        };
        if let Some(old) = self.files.insert(token.clone(), entry) {
            self.kept.remove(&old.seq);
            self.dropped.remove(&old.seq);
        }
        self.kept.insert(self.seq, token);
        while self.kept.len() > MAX_FILES
            && let Some((seq, token)) = self.kept.pop_first()
        {
            #[cfg(test)]
            {
                self.looked_at += 1;
            }
            match self.files.get_mut(&token) {
                Some(e) if e.owner.is_some() => {
                    e.file = None;
                    self.dropped.insert(seq, token);
                }
                _ => {
                    self.files.remove(&token);
                }
            }
        }
        while self.dropped.len() > MAX_DROPPED
            && let Some((_, token)) = self.dropped.pop_first()
        {
            self.files.remove(&token);
        }
    }
}

/// The file keys of one account's decrypted messages and files lists, by
/// the token of their marked URLs. Its lock is held only inside its own
/// methods (a leaf).
pub struct FileRegistry {
    /// Random and never shown: without it no token can be computed.
    secret: String,
    inner: Mutex<Registry>,
}

impl Default for FileRegistry {
    fn default() -> Self {
        Self {
            // 32 random bytes as hex.
            secret: random_upload_name(),
            inner: Mutex::default(),
        }
    }
}

/// Key material: never in a `Debug` output.
impl std::fmt::Debug for FileRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileRegistry")
            .field("files", &self.lock().kept.len())
            .finish_non_exhaustive()
    }
}

/// Whose file a mark is for: attachment `index` of message `id`, or the
/// upload `id` of a files list.
#[derive(Clone, Copy)]
enum Place<'a> {
    Message { id: &'a str, index: usize },
    Upload { id: &'a str },
}

/// What became of an entry of a files list ([`FileRegistry::process_file_items`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileItemState {
    /// Not encrypted: left as the server sent it.
    Plain,
    /// Encrypted, its metadata decrypted: name, type and type group
    /// replaced, the download path marked.
    Decrypted,
    /// Encrypted and not readable here (no key, a failed decryption, or
    /// metadata the gate dropped as too large): name empty, no type, no
    /// path or URL (nothing to download). The caller words the name.
    Undecryptable,
}

impl FileRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn token(&self, server: &ServerUrl, rid: &str, place: Place<'_>) -> String {
        let index;
        let (kind, id, slot) = match place {
            Place::Message { id, index: i } => {
                index = i.to_string();
                ("message", id, index.as_str())
            }
            Place::Upload { id } => ("upload", id, ""),
        };
        let mut h = Sha256Hasher::new();
        for part in [&self.secret, server.as_str(), rid, kind, id, slot] {
            h.update(part.as_bytes());
            h.update(&[0]);
        }
        let mut hex = h.finish_hex();
        hex.truncate(32);
        hex
    }

    /// Marks `urls` (absolute, without a fragment; each with its type) as
    /// the addresses of one encrypted file and records its key. A file
    /// whose key cannot be used, one over [`MAX_FILES_PER_MESSAGE`] and one
    /// with an over-long address are marked without a record.
    fn register(
        &self,
        server: &ServerUrl,
        rid: &str,
        place: Place<'_>,
        encryption: &AttachmentEncryption,
        sha256: Option<&str>,
        urls: Vec<(String, Option<String>)>,
    ) -> String {
        let token = self.token(server, rid, place);
        let (owner, over) = match place {
            Place::Message { id, index } => (
                Some(FileOwner {
                    rid: rid.to_owned(),
                    mid: id.to_owned(),
                }),
                index >= MAX_FILES_PER_MESSAGE,
            ),
            Place::Upload { .. } => (None, false),
        };
        if over || urls.iter().any(|(u, _)| u.len() > MAX_URL_BYTES) {
            return token;
        }
        if let Ok(key) = FileKey::from_attachment(encryption) {
            let sha256 = sha256.map(|h| if h.len() == 64 { h } else { "" }.to_owned());
            let file = File { urls, key, sha256 };
            self.lock().insert(token.clone(), owner, file);
        }
        token
    }

    /// Records the key of `a` (attachment `index` of the decrypted message
    /// `mid` in `rid`) and rewrites its file URLs to absolute marked URLs.
    /// Attachments without encryption are left alone. A URL that already
    /// carries a marker (from the payload) is re-marked for this message.
    pub fn mark_attachment(
        &self,
        a: &mut MessageAttachment,
        server: &ServerUrl,
        rid: &str,
        mid: &str,
        index: usize,
    ) {
        let Some(encryption) = a.e2e_encryption() else {
            return;
        };
        if a.e2e_sha256().is_none() {
            tracing::warn!("encrypted attachment without hashes.sha256: not verified");
        }
        let types = [
            a.image_type.as_deref(),
            a.audio_type.as_deref(),
            a.video_type.as_deref(),
        ];
        let named = types.iter().flatten().next().copied();
        // The fields with a type of their own first: `title_link` is mostly
        // the address of one of them.
        let mut urls: Vec<(String, Option<String>)> = Vec::new();
        for (url, own) in [
            (&a.image_url, types[0]),
            (&a.audio_url, types[1]),
            (&a.video_url, types[2]),
            (&a.title_link, None),
        ] {
            let Some(url) = url.as_deref().map(|u| unmarked(server, u)) else {
                continue;
            };
            if !urls.iter().any(|(u, _)| *u == url) {
                urls.push((url, own.or(named).and_then(usable_mime)));
            }
        }
        if urls.is_empty() {
            return;
        }
        let place = Place::Message { id: mid, index };
        let token = self.register(server, rid, place, &encryption, a.e2e_sha256(), urls);
        let fields = [
            &mut a.title_link,
            &mut a.image_url,
            &mut a.audio_url,
            &mut a.video_url,
        ];
        for u in fields.into_iter().flatten() {
            *u = format!("{}{FRAGMENT}{token}", unmarked(server, u));
        }
    }

    /// `read` of the remembered file of `url` (with the marker) and of the
    /// type it has under this address.
    fn lookup<T>(&self, url: &str, read: impl FnOnce(&File, Option<&str>) -> T) -> Option<T> {
        let (base, token) = url.rsplit_once(FRAGMENT)?;
        let reg = self.lock();
        let file = reg.files.get(token)?.file.as_ref()?;
        let (_, mime) = file.urls.iter().find(|(u, _)| u == base)?;
        Some(read(file, mime.as_deref()))
    }

    /// A decryptor for `url` if it is a known encrypted file URL. `None`
    /// for a marked URL whose key is not known: see [`Self::missing_key`].
    pub fn decryptor(&self, url: &str) -> Option<Decryptor> {
        self.lookup(url, |f, _| Decryptor::new(&f.key, f.sha256.clone()))
    }

    /// The decrypted type of the file of `url` (at most 255 bytes, as the
    /// payload named it: not checked), when the registry knows one.
    pub fn mime(&self, url: &str) -> Option<String> {
        self.lookup(url, |_, mime| mime.map(str::to_owned))?
    }

    /// A name for the file of `url` that is the same in every run (its mark
    /// is not): a hash over what its key makes, its hash and its type. `None`
    /// for an address whose key the registry does not hold.
    pub fn disk_id(&self, url: &str) -> Option<String> {
        self.lookup(url, |f, mime| {
            let mut stream = [0u8; 64];
            f.key.apply(&mut stream);
            let mut h = Sha256Hasher::new();
            h.update(&stream);
            for part in [f.sha256.as_deref(), mime] {
                h.update(&[u8::from(part.is_some())]);
                h.update(part.unwrap_or_default().as_bytes());
                h.update(&[0]);
            }
            h.finish_hex()
        })
    }

    /// The message of a marked `url` whose key was dropped to make room: the
    /// caller has it marked again (`Shown::forget_file`), which brings its
    /// keys back. `None` for an address this registry did not mark, one
    /// whose key it still has, and a file of a files list.
    pub fn missing_key(&self, url: &str) -> Option<FileOwner> {
        let (_, token) = url.rsplit_once(FRAGMENT)?;
        let reg = self.lock();
        let entry = reg.files.get(token).filter(|e| e.file.is_none())?;
        entry.owner.clone()
    }

    /// Forgets every key (a sign-out, another user's workspace).
    pub fn clear(&self) {
        *self.lock() = Registry::default();
    }

    /// Decrypts the metadata (`content`) of the encrypted uploads in a files
    /// list (§7.7): name, type and type group are replaced and the download
    /// path is marked for decryption; a decrypted name is cut as the gate
    /// cuts a file name (1 KiB). Files that cannot be decrypted, and those
    /// whose metadata the gate dropped as too large, lose their name, type
    /// and addresses (nothing to download). One state per item, in order.
    pub fn process_file_items(
        &self,
        ws: &Workspace,
        server: &ServerUrl,
        rid: &str,
        items: &mut [FileItem],
    ) -> Vec<FileItemState> {
        let mgr = ws.e2e();
        let mut states = Vec::with_capacity(items.len());
        for f in items.iter_mut() {
            let content = f.content.take();
            if content.is_none() && !f.content_dropped {
                states.push(FileItemState::Plain);
                continue;
            }
            let meta =
                content.and_then(|c| mgr.and_then(|m| m.decrypt_file_metadata(rid, &c).ok()));
            let url = f.download_path().map(str::to_owned);
            match (meta, url) {
                (
                    Some(FileMetadata {
                        name,
                        type_,
                        type_group,
                        encryption: Some(encryption),
                        hashes,
                        ..
                    }),
                    Some(url),
                ) => {
                    let url = unmarked(server, &url);
                    let token = self.register(
                        server,
                        rid,
                        Place::Upload { id: &f.id },
                        &encryption,
                        hashes.as_ref().map(|h| h.sha256.as_str()),
                        vec![(url.clone(), usable_mime(&type_))],
                    );
                    f.path = Some(format!("{url}{FRAGMENT}{token}"));
                    f.url = None;
                    f.name = name;
                    if let Some(at) = text::label_cut_bytes(&f.name, FILE_NAME_BYTES) {
                        text::cut_owned(&mut f.name, at, Some(text::ELLIPSIS));
                    }
                    f.mime = Some(type_).filter(|t| !t.is_empty());
                    f.type_group = Some(type_group).filter(|t| !t.is_empty());
                    states.push(FileItemState::Decrypted);
                }
                _ => {
                    f.name = String::new();
                    f.mime = None;
                    f.type_group = None;
                    f.path = None;
                    f.url = None;
                    states.push(FileItemState::Undecryptable);
                }
            }
        }
        states
    }
}

/// Streaming decryption of a download (§3.8): feed the chunks in order, then
/// [`Decryptor::finish`] checks the plaintext hash. No `Debug`: it holds the
/// file key.
pub struct Decryptor {
    cipher: FileCipher,
    hasher: Sha256Hasher,
    expected: Option<String>,
}

impl Decryptor {
    fn new(key: &FileKey, expected: Option<String>) -> Self {
        Self {
            cipher: key.cipher(),
            hasher: Sha256Hasher::new(),
            expected,
        }
    }

    /// A decryptor for the key and hash of `a` (`encryption`, `hashes`).
    pub fn from_attachment(a: &MessageAttachment) -> Option<Self> {
        let key = FileKey::from_attachment(&a.e2e_encryption()?).ok()?;
        Some(Self::new(&key, a.e2e_sha256().map(str::to_owned)))
    }

    /// Decrypts `chunk` into a new buffer.
    pub fn apply(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = chunk.to_vec();
        self.apply_in_place(&mut out);
        out
    }

    /// Decrypts `chunk` where it is.
    pub fn apply_in_place(&mut self, chunk: &mut [u8]) {
        self.cipher.apply(chunk);
        self.hasher.update(chunk);
    }

    /// Whether the decrypted bytes match `hashes.sha256` (true when the
    /// sender gave no hash).
    pub fn finish(self) -> bool {
        match self.expected {
            Some(e) => self.hasher.finish_hex().eq_ignore_ascii_case(&e),
            None => true,
        }
    }
}

/// Streaming encryption of a file for upload (§3.8, §7.8 steps 2–3): feed
/// the plaintext in order, then [`E2eManager::seal_upload`] makes the
/// upload's record. Each chunk is hashed (the plaintext's SHA-256) and
/// encrypted in place. No `Debug`: it holds the file key.
pub struct FileEncryptor {
    key: FileKey,
    cipher: FileCipher,
    hasher: Sha256Hasher,
    size: u64,
}

impl Default for FileEncryptor {
    fn default() -> Self {
        Self::new()
    }
}

impl FileEncryptor {
    /// A fresh random file key.
    pub fn new() -> Self {
        let key = FileKey::generate();
        Self {
            cipher: key.cipher(),
            key,
            hasher: Sha256Hasher::new(),
            size: 0,
        }
    }

    /// Hashes `chunk` (plaintext) and encrypts it in place.
    pub fn apply(&mut self, chunk: &mut [u8]) {
        self.hasher.update(chunk);
        self.cipher.apply(chunk);
        self.size += chunk.len() as u64;
    }

    /// Bytes fed so far.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The upload record of what was fed, its metadata encrypted with
    /// `room_key`; `encrypted` holds `data` (empty when the caller keeps the
    /// ciphertext elsewhere).
    fn seal(
        self,
        room_key: &RoomKey,
        name: &str,
        mime: &str,
        data: rocketchat::rest::Bytes,
    ) -> Result<PreparedUpload> {
        let sha256 = self.hasher.finish_hex();
        let metadata = FileMetadata::new(name, mime, self.key.to_attachment(), sha256);
        let file_content = room_key
            .encrypt_json(&serde_json::to_value(&metadata).map_err(E2eError::from)?)?
            .to_json();
        Ok(PreparedUpload {
            hashed_name: random_upload_name(),
            size: self.size,
            encrypted: data,
            key: self.key,
            metadata,
            file_content,
        })
    }
}

/// Hashes and encrypts a file in place (blocking).
pub(super) fn encrypt_file(
    room_key: &RoomKey,
    name: &str,
    mime: &str,
    mut data: Vec<u8>,
) -> Result<PreparedUpload> {
    let mut enc = FileEncryptor::new();
    for chunk in data.chunks_mut(FILE_CHUNK) {
        enc.apply(chunk);
    }
    enc.seal(room_key, name, mime, data.into())
}

impl<A: E2eApi> E2eManager<A> {
    /// The upload record of a file the caller encrypted with `enc` and keeps
    /// (its `encrypted` is empty): the metadata (`name`, `mime`, the file key
    /// and the plaintext's hash) encrypted with the room's current key.
    pub fn seal_upload(
        &self,
        rid: &str,
        enc: FileEncryptor,
        name: &str,
        mime: &str,
    ) -> Result<PreparedUpload> {
        self.upload_sealer(rid)?.seal(enc, name, mime)
    }
}

impl UploadSealer {
    /// [`E2eManager::seal_upload`] with this key.
    pub fn seal(&self, enc: FileEncryptor, name: &str, mime: &str) -> Result<PreparedUpload> {
        enc.seal(&self.key, name, mime, rocketchat::rest::Bytes::new())
    }
}

/// Chunk size of in-memory file encryption/decryption.
const FILE_CHUNK: usize = 64 * 1024;

/// The decrypted payload of an upload message (web shape, §7.8 step 5).
pub fn upload_payload(
    upload: &PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    image_dimensions: Option<(u32, u32)>,
) -> DecryptedMessage {
    let meta = &upload.metadata;
    let mime = meta.type_.as_str();
    let format = std::path::Path::new(&meta.name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_uppercase)
        .unwrap_or_else(|| "file".to_owned());
    let mut att = MessageAttachment {
        title: Some(meta.name.clone()),
        kind: Some("file".into()),
        title_link: Some(uploaded.url.clone()),
        title_link_download: Some(true),
        file_id: Some(uploaded.id.clone()),
        encryption: serde_json::to_value(upload.key.to_attachment()).ok(),
        hashes: Some(
            serde_json::json!({ "sha256": meta.hashes.as_ref().map(|h| h.sha256.clone()).unwrap_or_default() }),
        ),
        ..Default::default()
    };
    match mime.split('/').next() {
        Some("image") => {
            att.image_url = Some(uploaded.url.clone());
            att.image_type = Some(mime.to_owned());
            att.image_size = Some(upload.size);
            att.image_dimensions = image_dimensions
                .map(|(width, height)| rocketchat::models::Dimensions { width, height });
        }
        Some("audio") => {
            att.audio_url = Some(uploaded.url.clone());
            att.audio_type = Some(mime.to_owned());
            att.audio_size = Some(upload.size);
        }
        Some("video") => {
            att.video_url = Some(uploaded.url.clone());
            att.video_type = Some(mime.to_owned());
            att.video_size = Some(upload.size);
        }
        _ => {
            att.size = Some(upload.size);
            att.format = Some(format.clone());
        }
    }
    let file = FileInfo {
        id: uploaded.id.clone(),
        name: meta.name.clone(),
        mime: Some(mime.to_owned()),
        size: Some(upload.size),
        format: Some(format),
        type_group: None,
    };
    DecryptedMessage {
        msg: Some(caption.to_owned()),
        attachments: Some(vec![att]),
        files: Some(vec![file.clone()]),
        file: Some(file),
        ..Default::default()
    }
}

/// The decrypted payload of an uploaded file's message (the alt text of an
/// image also on its attachment).
pub fn payload_for(
    prepared: &PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> DecryptedMessage {
    let mut payload = upload_payload(prepared, uploaded, caption, dims);
    if let (Some(alt), Some(a)) = (
        prepared.metadata.alt_text.clone(),
        payload.attachments.as_mut().and_then(|a| a.first_mut()),
    ) && a.image_url.is_some()
    {
        a.image_alt = Some(alt);
    }
    payload
}

/// Bytes of [`placeholder`]'s address: more than the server's
/// `/file-upload/<id>/<name>` of a hashed name, so the size probe before the
/// upload does not under-count.
pub const PLACEHOLDER_URL_LEN: usize = 512;

/// A stand-in for the upload's record, at least as long as the real one, to
/// size the message before the file goes out.
pub fn placeholder(prepared: &PreparedUpload) -> UploadedFile {
    let id = "x".repeat(24);
    let mut url = format!("/file-upload/{id}/{}", prepared.hashed_name);
    if url.len() < PLACEHOLDER_URL_LEN {
        url.push_str(&"x".repeat(PLACEHOLDER_URL_LEN - url.len()));
    }
    UploadedFile { id, url }
}

/// Why an encrypted upload failed.
#[derive(Debug)]
pub enum UploadError {
    /// Encryption failed (no key, a stopped manager, a message too large).
    Encrypt(E2eManagerError),
    /// The metadata could not be serialized.
    Internal,
    /// The server's answer or the transport.
    Rest(rocketchat::Error),
}

/// Puts the alt text (`alt`, the description) into the upload's encrypted
/// metadata and refuses, before anything is uploaded, a message too large
/// to keep (a refused confirm would leave an unconfirmed file on the
/// server). The description travels only inside the ciphertext (§11.27).
/// Encrypts with the room's current key.
pub fn finish_upload(
    mgr: &E2eManager,
    rid: &str,
    prepared: &mut PreparedUpload,
    alt: Option<String>,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> std::result::Result<(), UploadError> {
    let sealer = mgr.upload_sealer(rid).map_err(UploadError::Encrypt)?;
    finish_upload_with(&sealer, prepared, alt, caption, dims)
}

/// [`finish_upload`] with the key the upload took.
pub fn finish_upload_with(
    sealer: &UploadSealer,
    prepared: &mut PreparedUpload,
    alt: Option<String>,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> std::result::Result<(), UploadError> {
    if let Some(alt) = alt.filter(|a| !a.trim().is_empty()) {
        prepared.metadata.alt_text = Some(alt);
        let meta = serde_json::to_value(&prepared.metadata).map_err(|_| UploadError::Internal)?;
        prepared.file_content = sealer.encrypt_value(&meta).map_err(UploadError::Encrypt)?;
    }
    sealer
        .encrypt_payload(&payload_for(
            prepared,
            &placeholder(prepared),
            caption,
            dims,
        ))
        .map_err(UploadError::Encrypt)?;
    Ok(())
}

/// Uploads the ciphertext of `prepared` from `source` under its random
/// name (`rooms.media` with the encrypted metadata, no type), then confirms
/// it as an encrypted message (`rooms.mediaConfirm` with `t: 'e2e'`, the
/// encrypted `content` and `fileContent`, never `description` or
/// `fileName`). The caption goes into the encrypted payload. The message is
/// encrypted with the key the room has once the file is there. The message of
/// an earlier attempt that is there by then is the result instead
/// ([`Confirming::look_again`]).
#[allow(clippy::too_many_arguments)]
pub async fn send_upload(
    mgr: &E2eManager,
    rest: &RestClient,
    rid: &str,
    tmid: Option<String>,
    prepared: &PreparedUpload,
    source: UploadSource,
    caption: &str,
    dims: Option<(u32, u32)>,
    progress: Option<ProgressFn>,
    confirming: &Confirming,
) -> std::result::Result<Message, UploadError> {
    let uploaded = upload_media(rest, rid, prepared, source, progress).await?;
    let earlier = confirming.look_again(rest).await;
    if let Some(m) = earlier.map_err(UploadError::Rest)? {
        return Ok(m);
    }
    let content = mgr
        .encrypt_payload(rid, &payload_for(prepared, &uploaded, caption, dims))
        .map_err(UploadError::Encrypt)?;
    confirm_media(rest, rid, tmid, prepared, &uploaded, content, confirming).await
}

/// The first step of [`send_upload`] alone; [`confirm_upload_with`] is the
/// second.
pub async fn upload_media(
    rest: &RestClient,
    rid: &str,
    prepared: &PreparedUpload,
    source: UploadSource,
    progress: Option<ProgressFn>,
) -> std::result::Result<UploadedFile, UploadError> {
    rest.e2e_upload_media(
        rid,
        prepared.hashed_name.clone(),
        source,
        &prepared.file_content,
        progress,
    )
    .await
    .map_err(UploadError::Rest)
}

/// The second step of [`send_upload`] with a key the caller chose once the
/// file was there: the metadata (sent again, as the web client does), the
/// caption and the message go out under it. The caller looks for an earlier
/// attempt's message before ([`Confirming::look_again`]).
#[allow(clippy::too_many_arguments)]
pub async fn confirm_upload_with(
    sealer: &UploadSealer,
    rest: &RestClient,
    rid: &str,
    tmid: Option<String>,
    prepared: &mut PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    dims: Option<(u32, u32)>,
    confirming: &Confirming,
) -> std::result::Result<Message, UploadError> {
    let meta = serde_json::to_value(&prepared.metadata).map_err(|_| UploadError::Internal)?;
    prepared.file_content = sealer.encrypt_value(&meta).map_err(UploadError::Encrypt)?;
    let content = sealer
        .encrypt_payload(&payload_for(prepared, uploaded, caption, dims))
        .map_err(UploadError::Encrypt)?;
    confirm_media(rest, rid, tmid, prepared, uploaded, content, confirming).await
}

async fn confirm_media(
    rest: &RestClient,
    rid: &str,
    tmid: Option<String>,
    prepared: &PreparedUpload,
    uploaded: &UploadedFile,
    content: serde_json::Value,
    confirming: &Confirming,
) -> std::result::Result<Message, UploadError> {
    if !confirming.begins(&uploaded.id) {
        return Err(UploadError::Internal);
    }
    rest.e2e_confirm_media(
        rid,
        &uploaded.id,
        &EncryptedMediaConfirm {
            tmid,
            content,
            file_content: prepared.file_content.clone(),
        },
    )
    .await
    .map_err(UploadError::Rest)
}

/// Decrypts a downloaded encrypted file and verifies `hashes.sha256` (when the
/// attachment has one). **Blocking** (whole file, copied); prefer
/// [`decrypt_download_async`] outside tests.
pub fn decrypt_download(attachment: &MessageAttachment, ciphertext: &[u8]) -> Result<Vec<u8>> {
    decrypt_download_owned(attachment, ciphertext.to_vec())
}

/// [`decrypt_download`] on a blocking thread, decrypting `ciphertext` in place.
pub async fn decrypt_download_async(
    attachment: MessageAttachment,
    ciphertext: Vec<u8>,
) -> Result<Vec<u8>> {
    blocking(move || decrypt_download_owned(&attachment, ciphertext)).await?
}

fn decrypt_download_owned(attachment: &MessageAttachment, mut data: Vec<u8>) -> Result<Vec<u8>> {
    let enc = attachment
        .e2e_encryption()
        .ok_or(E2eError::Format("attachment has no encryption parameters"))?;
    let key = FileKey::from_attachment(&enc)?;
    let mut cipher = key.cipher();
    let mut hasher = Sha256Hasher::new();
    for chunk in data.chunks_mut(FILE_CHUNK) {
        cipher.apply(chunk);
        hasher.update(chunk);
    }
    if let Some(expected) = attachment.e2e_sha256()
        && !hasher.finish_hex().eq_ignore_ascii_case(expected)
    {
        return Err(E2eError::Format("file hash mismatch").into());
    }
    Ok(data)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn encrypted_attachment(plain: &[u8]) -> (MessageAttachment, Vec<u8>) {
        let key = FileKey::generate();
        let mut data = plain.to_vec();
        key.apply(&mut data);
        let mut h = Sha256Hasher::new();
        h.update(plain);
        let a = MessageAttachment {
            title_link: Some("/file-upload/f1/abc".into()),
            image_url: Some("/file-upload/f1/abc".into()),
            image_type: Some("image/png".into()),
            encryption: serde_json::to_value(key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": h.finish_hex()})),
            ..Default::default()
        };
        (a, data)
    }

    /// Each registry knows only what it marked: the same message marked in
    /// one account is unknown to another; tokens and the URL check as on
    /// the desktop; the type is kept beside the key.
    #[test]
    fn registries_are_per_account() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let (one, two) = (FileRegistry::new(), FileRegistry::new());
        let (mut a, cipher) = encrypted_attachment(b"hello encrypted world");
        one.mark_attachment(&mut a, &server, "r", "m1", 0);
        let url = a.image_url.clone().unwrap();
        assert!(url.starts_with("http://localhost:3000/file-upload/f1/abc#rustket-e2e-"));
        assert!(two.decryptor(&url).is_none());
        assert_eq!(one.mime(&url).as_deref(), Some("image/png"));
        let mut d = one.decryptor(&url).unwrap();
        let mut data = cipher.clone();
        let (x, y) = data.split_at_mut(5);
        d.apply_in_place(x);
        d.apply_in_place(y);
        assert_eq!(data, b"hello encrypted world");
        assert!(d.finish());
        let token = url.rsplit_once(FRAGMENT).unwrap().1;
        assert!(
            one.decryptor(&format!("http://localhost:3000/other{FRAGMENT}{token}"))
                .is_none()
        );
        assert!(one.missing_key(&url).is_none());
        one.clear();
        assert!(one.decryptor(&url).is_none());
        assert!(!format!("{one:?}").contains(token));
    }

    /// The same message marked in two runs gets two marks: a mark of one
    /// run opens nothing in the next.
    #[test]
    fn marks_differ_between_runs() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let (a, _) = encrypted_attachment(b"x");
        let mark = |reg: &FileRegistry| {
            let mut a = a.clone();
            reg.mark_attachment(&mut a, &server, "r", "m1", 0);
            a.image_url.unwrap()
        };
        let (one, two) = (FileRegistry::new(), FileRegistry::new());
        let (first, second) = (mark(&one), mark(&two));
        assert_eq!(strip(&first), strip(&second));
        assert_ne!(first, second);
        assert_eq!(first, mark(&one), "one run keeps its marks");
        assert!(one.decryptor(&first).is_some() && two.decryptor(&first).is_none());
    }

    /// A file has the same [`FileRegistry::disk_id`] in every run, another
    /// one with another key, hash or type, and none without a held key.
    #[test]
    fn a_file_keeps_its_disk_id_between_runs() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let (a, _) = encrypted_attachment(b"x");
        let id = |a: &MessageAttachment| {
            let (reg, mut a) = (FileRegistry::new(), a.clone());
            reg.mark_attachment(&mut a, &server, "r", "m1", 0);
            reg.disk_id(a.image_url.as_ref().unwrap()).unwrap()
        };
        let first = id(&a);
        assert_eq!(first, id(&a));
        let (other_key, _) = encrypted_attachment(b"x");
        let mut other_type = a.clone();
        other_type.image_type = Some("image/other".into());
        let hashed = |v: serde_json::Value| MessageAttachment {
            hashes: Some(v),
            ..a.clone()
        };
        let mut ids = vec![
            first,
            id(&other_key),
            id(&other_type),
            id(&hashed(serde_json::json!({ "sha256": "0".repeat(64) }))),
            id(&hashed(serde_json::json!({ "sha256": "short" }))),
            id(&hashed(serde_json::json!({}))),
        ];
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 6);
        let unknown = format!("http://localhost:3000/f{FRAGMENT}{}", "0".repeat(32));
        assert_eq!(FileRegistry::new().disk_id(&unknown), None);
    }

    fn mark_nth(reg: &FileRegistry, a: &MessageAttachment, i: usize) -> String {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let mut a = a.clone();
        reg.mark_attachment(&mut a, &server, "r", &format!("m{i}"), 0);
        a.title_link.unwrap()
    }

    /// Making room looks at the entry that goes, not at all of them, and a
    /// file takes one place however many of its fields carry its address.
    #[test]
    fn registering_is_linear() {
        let reg = FileRegistry::new();
        let (a, _) = encrypted_attachment(b"x");
        let urls: Vec<String> = (0..2 * MAX_FILES).map(|i| mark_nth(&reg, &a, i)).collect();
        assert_eq!(reg.lock().kept.len(), MAX_FILES);
        assert_eq!(reg.lock().looked_at, MAX_FILES as u64);
        for (i, url) in urls.iter().enumerate() {
            assert_eq!(reg.decryptor(url).is_some(), i >= MAX_FILES, "{i}");
            assert_eq!(reg.missing_key(url).is_some(), i < MAX_FILES, "{i}");
        }
    }

    /// A dropped key names its message, and only as long as it is dropped;
    /// what is remembered about dropped keys has an end.
    #[test]
    fn a_dropped_key_names_its_message() {
        let reg = FileRegistry::new();
        let (a, _) = encrypted_attachment(b"x");
        let first = mark_nth(&reg, &a, 0);
        for i in 1..=MAX_FILES {
            mark_nth(&reg, &a, i);
        }
        assert!(reg.decryptor(&first).is_none());
        let owner = FileOwner {
            rid: "r".into(),
            mid: "m0".into(),
        };
        assert_eq!(reg.missing_key(&first), Some(owner));
        assert_eq!(mark_nth(&reg, &a, 0), first);
        assert!(reg.decryptor(&first).is_some() && reg.missing_key(&first).is_none());
        for i in 0..MAX_DROPPED + MAX_FILES {
            mark_nth(&reg, &a, i + 10_000);
        }
        let r = reg.lock();
        assert_eq!((r.kept.len(), r.dropped.len()), (MAX_FILES, MAX_DROPPED));
        assert_eq!(r.files.len(), MAX_FILES + MAX_DROPPED);
    }

    /// One message has 32 places. A file beyond them, and one whose key is
    /// none, is marked without a record: it does not open, and its address
    /// is not taken for a plain file's.
    #[test]
    fn a_message_has_32_places() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let reg = FileRegistry::new();
        let (a, _) = encrypted_attachment(b"x");
        for i in 0..100 {
            let mut a = a.clone();
            reg.mark_attachment(&mut a, &server, "r", "m", i);
            let url = a.image_url.unwrap();
            assert!(is_marked(&url));
            assert_eq!(reg.decryptor(&url).is_some(), i < MAX_FILES_PER_MESSAGE);
        }
        assert_eq!(reg.lock().files.len(), MAX_FILES_PER_MESSAGE);
        let mut none = a.clone();
        none.encryption = Some(serde_json::json!({}));
        reg.mark_attachment(&mut none, &server, "r", "none", 0);
        assert!(none.image_url.as_deref().is_some_and(is_marked));
        assert_eq!(reg.lock().files.len(), MAX_FILES_PER_MESSAGE);
    }

    /// Each address of an attachment keeps its own type under the one mark.
    #[test]
    fn addresses_of_one_file_keep_their_types() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let reg = FileRegistry::new();
        let (mut a, _) = encrypted_attachment(b"x");
        a.audio_url = Some("/file-upload/f1/sound".into());
        a.audio_type = Some("audio/ogg".into());
        a.title_link = a.audio_url.clone();
        reg.mark_attachment(&mut a, &server, "r", "m", 0);
        let mime = |u: &Option<String>| reg.mime(u.as_deref().unwrap());
        assert_eq!(mime(&a.image_url).as_deref(), Some("image/png"));
        assert_eq!(mime(&a.audio_url).as_deref(), Some("audio/ogg"));
        assert_eq!(mime(&a.title_link).as_deref(), Some("audio/ogg"));
    }

    /// The streaming encryptor and the one-shot path agree with the
    /// decryptor: the plaintext comes back and its hash matches.
    #[test]
    fn streamed_encryption_decrypts() {
        let plain: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut enc = FileEncryptor::new();
        let mut data = plain.clone();
        for chunk in data.chunks_mut(7_000) {
            enc.apply(chunk);
        }
        assert_eq!(enc.size(), plain.len() as u64);
        let room_key = RoomKey::generate();
        let p = enc
            .seal(&room_key, "a.bin", "application/x-test", Default::default())
            .unwrap();
        assert!(p.encrypted.is_empty());
        let a = MessageAttachment {
            encryption: serde_json::to_value(p.key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": p.metadata.hashes.unwrap().sha256})),
            ..Default::default()
        };
        assert_eq!(decrypt_download(&a, &data).unwrap(), plain);
        let mut d = Decryptor::from_attachment(&a).unwrap();
        for chunk in data.chunks_mut(4_096) {
            d.apply_in_place(chunk);
        }
        assert!(d.finish());
        assert_eq!(data, plain);
    }
}
