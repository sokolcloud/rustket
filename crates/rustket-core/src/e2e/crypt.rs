//! Message encryption and decryption with room keys.

use std::collections::HashSet;
use std::sync::Arc;

use rocketchat::RcDate;
use rocketchat::bound::{self, MessageMarks};
use rocketchat::e2e::{
    DecryptedMessage, EncryptedContent, FileMetadata, RoomKey, e2e_mentions_with_groups,
};
use rocketchat::models::{Message, MessageAttachment, UploadedFile};
use serde_json::Value;

use super::files::encrypt_file;
use super::{
    DecryptFailure, DecryptResult, DecryptedContent, E2eApi, E2eManager, E2eManagerError,
    OutgoingEncrypted, PreparedUpload, Result, RoomE2eState, blocking, lock, read, upload_payload,
};

/// `content` when the message gate keeps it whole, else
/// [`E2eManagerError::TooLarge`]. The envelope is walked in place inside a
/// minimal message (no copy) and taken back out.
fn kept_by_the_gate(content: Value) -> Result<Value> {
    let mut probe = serde_json::json!({ "_id": "x", "rid": "x", "t": "e2e", "content": content });
    let walked = bound::walk::<MessageMarks>(&mut probe, &bound::MESSAGE);
    let content = probe.as_object_mut().and_then(|o| o.remove("content"));
    match (walked, content) {
        (Ok(w), Some(content)) if !w.marks.encrypted_too_large => Ok(content),
        _ => Err(E2eManagerError::TooLarge),
    }
}

/// A room's key taken for one upload ([`E2eManager::upload_sealer`]): it
/// seals the file's metadata and its message also after the manager stopped.
/// Zeroed when dropped. No `Debug` and no `Clone`: the upload that took it is
/// the only holder.
pub struct UploadSealer {
    pub(super) key: RoomKey,
}

impl UploadSealer {
    /// Whether the key is the one named `kid` (a room's `e2eKeyId`).
    pub(super) fn is(&self, kid: &str) -> bool {
        self.key.kid == kid
    }

    /// [`E2eManager::encrypt_payload`] with this key.
    pub fn encrypt_payload(&self, payload: &DecryptedMessage) -> Result<Value> {
        kept_by_the_gate(self.key.encrypt_json(&payload.to_value())?.to_json())
    }

    /// [`E2eManager::encrypt_value`] with this key.
    pub fn encrypt_value(&self, value: &Value) -> Result<Value> {
        Ok(self.key.encrypt_json(value)?.to_json())
    }
}

impl<A: E2eApi> E2eManager<A> {
    // ----- encryption -----------------------------------------------------------

    /// The room's current key for one upload, with the checks of every
    /// encryption (encryption on, the account ready, the room encrypted and
    /// its key loaded).
    pub fn upload_sealer(&self, rid: &str) -> Result<UploadSealer> {
        self.current_key(rid).map(|key| UploadSealer { key })
    }

    /// Whether `key` is the current key of `rid` here and `kid` names one it
    /// replaced: a workspace that still names `kid` has not heard of the reset
    /// yet. Never for a key that is itself an old one.
    pub(super) fn replaced_by(&self, rid: &str, kid: &str, key: &UploadSealer) -> bool {
        read(&self.inner.keys).get(rid).is_some_and(|k| {
            k.current.as_ref().is_some_and(|c| key.is(&c.kid)) && k.old.iter().any(|o| o.kid == kid)
        })
    }

    pub(super) fn current_key(&self, rid: &str) -> Result<RoomKey> {
        if !self.settings().enabled {
            return Err(E2eManagerError::Disabled);
        }
        if !self.account_state().is_ready() {
            return Err(E2eManagerError::NotReady);
        }
        if read(&self.inner.summaries)
            .get(rid)
            .is_some_and(|s| !s.encrypted)
        {
            return Err(E2eManagerError::RoomNotEncrypted);
        }
        read(&self.inner.keys)
            .get(rid)
            .and_then(|k| k.sending().map(|c| c.key().clone()))
            .ok_or(E2eManagerError::RoomNotReady)
    }

    /// Encrypts any payload with the room's current key. An envelope the
    /// message gate would remove (over 1 MiB of JSON or of weight: a payload
    /// of about 786 KiB of JSON) is refused with
    /// [`E2eManagerError::TooLarge`]: the message would come back to every
    /// client as "too large".
    pub fn encrypt_payload(&self, rid: &str, payload: &DecryptedMessage) -> Result<Value> {
        self.upload_sealer(rid)?.encrypt_payload(payload)
    }

    /// Encrypts any JSON object with the room's current key (e.g. edited
    /// upload metadata for `fileContent`). Top-level keys must not start with
    /// `$` (§11.15).
    pub fn encrypt_value(&self, rid: &str, value: &Value) -> Result<Value> {
        self.upload_sealer(rid)?.encrypt_value(value)
    }

    /// Encrypts a text message: `{msg}` + plaintext mentions (when enabled).
    /// Slash commands must be handled by the caller before.
    pub fn encrypt_outgoing(&self, rid: &str, text: &str) -> Result<OutgoingEncrypted> {
        self.encrypt_edit(rid, text, None, &|_| false)
    }

    /// Re-encrypts an edited message with the current key: the original
    /// decrypted `attachments`/`files`/`file` are kept, `msg` replaced.
    /// `is_group` tells the sender's mention-group names: their expansions
    /// (`@backend (@alice @bob)`) list the users, not the group, in the
    /// plaintext mentions.
    pub fn encrypt_edit(
        &self,
        rid: &str,
        text: &str,
        original: Option<&DecryptedMessage>,
        is_group: &dyn Fn(&str) -> bool,
    ) -> Result<OutgoingEncrypted> {
        let mut payload = original.cloned().unwrap_or_default();
        payload.msg = Some(text.to_owned());
        let content = self.encrypt_payload(rid, &payload)?;
        let settings = self.settings();
        let mentions = settings
            .mentions
            .then(|| e2e_mentions_with_groups(text, &settings.username_pattern, is_group));
        Ok(OutgoingEncrypted { content, mentions })
    }

    /// Encrypts a file for upload (§7.8 steps 2–4). **Blocking**: hashes and
    /// encrypts the whole file on the calling thread (and copies it); prefer
    /// [`Self::prepare_upload_async`] outside tests.
    pub fn prepare_upload(
        &self,
        rid: &str,
        name: &str,
        mime: &str,
        plaintext: &[u8],
    ) -> Result<PreparedUpload> {
        let room_key = self.current_key(rid)?;
        encrypt_file(&room_key, name, mime, plaintext.to_vec())
    }

    /// [`Self::prepare_upload`] on a blocking thread, encrypting `data` in place.
    pub async fn prepare_upload_async(
        &self,
        rid: &str,
        name: String,
        mime: String,
        data: Vec<u8>,
    ) -> Result<PreparedUpload> {
        let room_key = self.current_key(rid)?;
        blocking(move || encrypt_file(&room_key, &name, &mime, data)).await?
    }

    /// The `content` of `rooms.mediaConfirm` for an uploaded encrypted file
    /// (`{attachments, files, file, msg}`, web shape).
    pub fn upload_message_content(
        &self,
        rid: &str,
        upload: &PreparedUpload,
        uploaded: &UploadedFile,
        caption: &str,
        image_dimensions: Option<(u32, u32)>,
    ) -> Result<Value> {
        let payload = upload_payload(upload, uploaded, caption, image_dimensions);
        self.encrypt_payload(rid, &payload)
    }

    // ----- decryption -----------------------------------------------------------

    /// Decrypts an `e2e` message (cached by id, `_updatedAt` and envelope). The server's `e2e`
    /// and `md` fields are ignored; decrypted URLs are sanitized when
    /// [`E2eConfig::server_url`](super::E2eConfig::server_url) is set.
    pub fn decrypt_message(&self, msg: &Message) -> DecryptResult {
        if msg.t.as_deref() != Some("e2e") {
            return DecryptResult::NotEncrypted;
        }
        let updated = msg.updated_at.as_ref().map(RcDate::timestamp_millis);
        let content = match msg.encrypted_content() {
            // Nothing to decrypt (`shown::is_stub`), whatever the marks say.
            None => {
                return DecryptResult::Decrypted(Arc::new(DecryptedContent {
                    message: DecryptedMessage::default(),
                    kid: None,
                    plaintext_edit: false,
                }));
            }
            Some(Err(_)) => return DecryptResult::Failed(DecryptFailure::Malformed),
            Some(Ok(c)) => c,
        };
        let envelope = super::cache::digest(&content);
        if let Some(hit) =
            lock(&self.inner.cache).get(&msg.rid, &msg.id, updated, envelope.as_deref())
        {
            return DecryptResult::Decrypted(hit);
        }
        let plaintext_edit = plaintext_beside(msg);
        // An own message says nothing about the key: it went out with
        // whatever was the current one.
        let by_other = !msg.u.id.is_empty() && msg.u.id != self.inner.user_id;
        let mut result = self.decrypt_envelope(&msg.rid, &content, plaintext_edit, by_other);
        if let DecryptResult::Decrypted(d) = result {
            result = DecryptResult::Decrypted(without_removed_files(d, msg));
        }
        match &result {
            DecryptResult::Decrypted(d) => {
                lock(&self.inner.cache).insert(&msg.rid, &msg.id, updated, envelope, d.clone())
            }
            DecryptResult::Pending => lock(&self.inner.cache).mark_pending(&msg.rid, &msg.id),
            _ => {}
        }
        result
    }

    /// Decrypts a `content` object of room `rid` (pinned message attachments,
    /// notification payloads, …).
    pub fn decrypt_content(&self, rid: &str, content: &Value) -> DecryptResult {
        match EncryptedContent::from_value(content) {
            Ok(c) => self.decrypt_envelope(rid, &c, false, false),
            Err(_) => DecryptResult::Failed(DecryptFailure::Malformed),
        }
    }

    /// `message_pinned_e2e`: decrypts `attachments[0].content`.
    pub fn decrypt_pinned(&self, msg: &Message) -> DecryptResult {
        if msg.t.as_deref() != Some("message_pinned_e2e") {
            return DecryptResult::NotEncrypted;
        }
        let content = msg
            .attachments
            .as_ref()
            .and_then(|a| a.first())
            .and_then(|a| a.content.clone());
        match content {
            Some(c) => self.decrypt_content(&msg.rid, &c),
            None => DecryptResult::Failed(DecryptFailure::Malformed),
        }
    }

    /// Text for a desktop notification of an encrypted message
    /// (`payload.message.content`); `None` if it cannot be decrypted.
    pub fn decrypt_notification(&self, rid: &str, payload_message: &Value) -> Option<String> {
        let content = payload_message.get("content")?;
        match self.decrypt_content(rid, content) {
            DecryptResult::Decrypted(d) => Some(d.message.text().to_owned()),
            _ => None,
        }
    }

    /// Decrypts upload metadata (`rooms.files` entries' `content`).
    pub fn decrypt_file_metadata(
        &self,
        rid: &str,
        content: &Value,
    ) -> Result<FileMetadata, DecryptFailure> {
        let env = EncryptedContent::from_value(content).map_err(|_| DecryptFailure::Malformed)?;
        let keys = read(&self.inner.keys)
            .get(rid)
            .cloned()
            .ok_or(DecryptFailure::NoKey)?;
        let (candidates, _) = keys.candidates(env.kid());
        if candidates.is_empty() {
            return Err(DecryptFailure::NoKey);
        }
        let v = candidates
            .iter()
            .find_map(|k| k.decrypt_json(&env).ok())
            .ok_or(DecryptFailure::KeyError)?;
        serde_json::from_value(v).map_err(|_| DecryptFailure::KeyError)
    }

    fn decrypt_envelope(
        &self,
        rid: &str,
        content: &EncryptedContent,
        plaintext_edit: bool,
        by_other: bool,
    ) -> DecryptResult {
        if let EncryptedContent::Unsupported { algorithm } = content {
            return DecryptResult::Failed(DecryptFailure::Unsupported(algorithm.clone()));
        }
        let keys = read(&self.inner.keys).get(rid).cloned();
        let Some(keys) = keys.filter(|k| k.current.is_some() || !k.old.is_empty()) else {
            return DecryptResult::Pending;
        };
        let kid = content.kid().map(str::to_owned);
        let (candidates, named) = keys.candidates(kid.as_deref());
        if candidates.is_empty() {
            return if self.room_state(rid) == RoomE2eState::Ready {
                DecryptResult::Failed(DecryptFailure::NoKey)
            } else {
                DecryptResult::Pending
            };
        }
        let opened = candidates.iter().find_map(|k| {
            let v = k.decrypt_json(content).ok()?;
            Some((k, DecryptedMessage::from_owned(v).ok()?))
        });
        match opened {
            Some((key, mut message)) => {
                if by_other {
                    key.prove();
                }
                if let Some(server) = &self.inner.config.server_url {
                    message.sanitize_urls(server);
                }
                DecryptResult::Decrypted(Arc::new(DecryptedContent {
                    message,
                    kid,
                    plaintext_edit,
                }))
            }
            None if named => DecryptResult::Failed(DecryptFailure::KeyError),
            None => DecryptResult::Failed(DecryptFailure::NoKey),
        }
    }
}

/// Whether `m` carries readable text beside its envelope (a plaintext edit,
/// §11.14). Legacy v1 senders put the ciphertext into `msg` as well, or only
/// there: that is no such text.
pub(super) fn plaintext_beside(m: &Message) -> bool {
    m.content.as_ref().is_some_and(|c| {
        !m.msg.is_empty() && c.get("ciphertext").and_then(Value::as_str) != Some(m.msg.as_str())
    })
}

/// `type` of the placeholder the server puts in place of a deleted file.
const REMOVED_FILE: &str = "removed-file";

/// `content` as the copy `msg` shows it: without the files the server deleted
/// since ([`substitute_removed_files`]).
pub(super) fn without_removed_files(
    content: Arc<DecryptedContent>,
    msg: &Message,
) -> Arc<DecryptedContent> {
    let server = msg.attachments.as_deref().unwrap_or_default();
    if !server
        .iter()
        .any(|a| a.kind.as_deref() == Some(REMOVED_FILE))
    {
        return content;
    }
    let mut c = (*content).clone();
    substitute_removed_files(&mut c.message, server);
    Arc::new(c)
}

/// Deleted files (§7.7): the server replaces file attachments with
/// `removed-file` placeholders but keeps the encrypted content, so the decrypted
/// file attachments become placeholders (web `decryptMessageContent`) and the
/// deleted files are dropped from `files`/`file`. A placeholder is made here
/// with its type and file id only: nothing else of the server's attachment is
/// part of the decrypted message. A payload it was applied to can be given
/// again, with a later copy's attachments.
fn substitute_removed_files(message: &mut DecryptedMessage, server: &[MessageAttachment]) {
    let removed: Vec<&MessageAttachment> = server
        .iter()
        .filter(|a| a.kind.as_deref() == Some(REMOVED_FILE))
        .collect();
    let all = removed.iter().any(|a| a.file_id.is_none());
    let removed_ids: HashSet<&str> = removed
        .iter()
        .filter_map(|a| a.file_id.as_deref())
        .collect();
    let main_file = message.file.as_ref().map(|f| f.id.clone());
    if let Some(atts) = &mut message.attachments {
        for att in atts.iter_mut() {
            if att.kind.as_deref() != Some("file") {
                continue;
            }
            let id = att.file_id.as_ref().or(main_file.as_ref());
            if all || id.is_some_and(|id| removed_ids.contains(id.as_str())) {
                *att = MessageAttachment {
                    kind: Some(REMOVED_FILE.to_owned()),
                    file_id: id.cloned(),
                    ..Default::default()
                };
            }
        }
    }
    let gone = |id: &str| all || removed_ids.contains(id);
    if let Some(files) = &mut message.files {
        files.retain(|f| !gone(&f.id));
    }
    if message.file.as_ref().is_some_and(|f| gone(&f.id)) {
        message.file = message.files.as_ref().and_then(|f| f.first().cloned());
    }
}
