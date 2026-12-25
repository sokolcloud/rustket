//! Encrypted files (§3.8, §7.8): decrypt-on-download with hash verification.
//!
//! When a message is decrypted, the URLs of its encrypted attachments are
//! rewritten to `<absolute url>#rustket-e2e-<token>` and the file key is
//! recorded in the desktop's one `FileRegistry` (the core's) under the
//! token. Only the registry can name a token (it hashes a random secret of
//! this run), and one message can never replace the key another message
//! registered for the same upload. The image
//! loader and the download path recognise the marker, fetch the ciphertext,
//! decrypt it (AES-256-CTR, 64-bit counter) and check `hashes.sha256`.
//! Decrypted bytes are never written to the image disk cache; only the
//! user's own saves and media opened with the system player reach the disk
//! (the latter in a private directory that is purged, see
//! `room::timeline::viewer`).

use std::sync::{Mutex, OnceLock};

use crate::i18n::t;
use rocketchat::ServerUrl;
use rocketchat::models::MessageAttachment;
use rustket_core::Workspace;
use rustket_core::e2e::files::{FileItemState, FileRegistry};

use crate::images::FetchError;

pub use rustket_core::e2e::files::{FRAGMENT, is_marked, strip};

#[cfg(test)]
use rocketchat::bound::text;
#[cfg(test)]
use rocketchat::e2e::Sha256Hasher;
#[cfg(test)]
use rustket_core::e2e::files::FILE_NAME_BYTES;

/// The desktop's one registry (all its accounts, as before the move into
/// the core).
fn registry() -> &'static FileRegistry {
    static R: OnceLock<FileRegistry> = OnceLock::new();
    R.get_or_init(FileRegistry::new)
}

/// Records the key of `a` (attachment `index` of the decrypted message `mid`
/// in `rid`) and rewrites its file URLs to absolute marked URLs. Attachments
/// without encryption are left alone. A URL that already carries a marker
/// (from the payload) is re-marked for this message.
pub fn mark_attachment(
    a: &mut MessageAttachment,
    server: &ServerUrl,
    rid: &str,
    mid: &str,
    index: usize,
) {
    registry().mark_attachment(a, server, rid, mid, index);
}

/// An encrypted URL could not be resolved: when its key was dropped to make
/// room, its message is marked again (the key comes back).
fn missing_key(url: &str) {
    if let Some(owner) = registry().missing_key(url) {
        super::shown::forget_file(&owner.rid, &owner.mid);
    }
}

/// Decrypts the metadata (`content`) of the encrypted uploads in a files
/// list (§7.7): name, type and type group are replaced and the download URL
/// is marked for decryption; a decrypted name is cut as the gate cuts a
/// file name (1 KiB). Files that cannot be decrypted, and those whose
/// metadata the gate dropped as too large, get a placeholder name and no
/// URL (nothing to download).
pub fn process_file_items(
    ws: &Workspace,
    server: &ServerUrl,
    rid: &str,
    items: &mut [rocketchat::models::FileItem],
) {
    let states = registry().process_file_items(ws, server, rid, items);
    for (f, state) in items.iter_mut().zip(states) {
        if state == FileItemState::Undecryptable {
            f.name = t!("e2e.encrypted_file").into_owned();
        }
    }
}

/// How long a decrypted media file opened with the system player is kept
/// (the player has opened it by then; on Unix it keeps reading the unlinked
/// file).
const PRIVATE_MEDIA_TTL: std::time::Duration = std::time::Duration::from_secs(300);

fn private_dir_slot() -> &'static Mutex<Option<std::path::PathBuf>> {
    static D: OnceLock<Mutex<Option<std::path::PathBuf>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// The directory for decrypted media opened with the system player:
/// `e2e` inside the private media directory `media_dir`.
pub fn private_media_dir(media_dir: &std::path::Path) -> std::path::PathBuf {
    let dir = media_dir.join("e2e");
    *private_dir_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dir.clone());
    dir
}

/// Deletes the decrypted media files (all of them, or those older than
/// [`PRIVATE_MEDIA_TTL`] when `stale_only`). Without a known directory the
/// default cache location is cleaned.
pub async fn purge_private_media(stale_only: bool) {
    let dir = private_dir_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .or_else(|| {
            crate::images::default_cache_dir()
                .and_then(|d| d.parent().map(|p| p.join("media").join("e2e")))
        });
    let Some(dir) = dir else {
        return;
    };
    let _ = tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for e in entries.flatten() {
            let stale = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age >= PRIVATE_MEDIA_TTL);
            if !stale_only || stale {
                let _ = std::fs::remove_file(e.path());
            }
        }
    })
    .await;
}

/// Deletes a decrypted media file opened with the system player after
/// [`PRIVATE_MEDIA_TTL`]. Call from inside the runtime.
pub fn delete_later(path: std::path::PathBuf) {
    tokio::spawn(async move {
        tokio::time::sleep(PRIVATE_MEDIA_TTL).await;
        let _ = tokio::fs::remove_file(&path).await;
    });
}

/// Streaming decryption of a download (§3.8): feed the chunks in order, then
/// [`Decryptor::finish`] checks the plaintext hash.
pub struct Decryptor(rustket_core::e2e::files::Decryptor);

impl Decryptor {
    /// A decryptor for `url` if it is a known encrypted file URL.
    pub fn for_url(url: &str) -> Option<Self> {
        let Some(d) = registry().decryptor(url) else {
            missing_key(url);
            return None;
        };
        Some(Self(d))
    }

    pub fn apply(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.0.apply(chunk)
    }

    /// Whether the decrypted bytes match `hashes.sha256` (true when the
    /// sender gave no hash).
    pub fn finish(self) -> bool {
        self.0.finish()
    }
}

/// The text shown when a downloaded file does not match its hash.
pub fn hash_mismatch_text() -> String {
    t!("e2e.file_hash_mismatch").into_owned()
}

/// The text shown when the key of an encrypted file is not known.
pub fn key_missing_text() -> String {
    t!("e2e.file_key_missing").into_owned()
}

/// Downloads and decrypts an encrypted image URL for the image loader:
/// `Some(result)` for a marked URL, `None` for any other URL. Nothing is
/// written to the disk cache.
pub async fn fetch_image(
    rest: &rocketchat::RestClient,
    url: &str,
    max_bytes: u64,
) -> Option<Result<Vec<u8>, FetchError>> {
    use iced::futures::StreamExt;
    let base = strip(url)?;
    let Some(mut dec) = Decryptor::for_url(url) else {
        return Some(Err(key_missing_text().into()));
    };
    let too_large = || t!("e2e.image_too_large").into_owned();
    let r = async {
        let dl = rest.download_now(base).await.map_err(|e| {
            tracing::debug!(error = %e, "encrypted image download failed");
            FetchError::of(&e, crate::error::user_text(&e))
        })?;
        let dl = dl.ok_or_else(FetchError::unanswered)?;
        if dl.content_length.is_some_and(|n| n > max_bytes) {
            return Err(too_large().into());
        }
        let mut body = Vec::new();
        let mut stream = Box::pin(dl.stream());
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                tracing::debug!(error = %e, "encrypted image download failed");
                FetchError::of(&e, crate::error::user_text(&e))
            })?;
            if body.len() as u64 + chunk.len() as u64 > max_bytes {
                return Err(too_large().into());
            }
            body.extend(dec.apply(&chunk));
        }
        if !dec.finish() {
            tracing::warn!("encrypted image does not match its hash");
            return Err(hash_mismatch_text().into());
        }
        Ok(body)
    }
    .await;
    Some(r)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::e2e::FileKey;

    fn encrypted_attachment(plain: &[u8]) -> (MessageAttachment, Vec<u8>) {
        let key = FileKey::generate();
        let mut data = plain.to_vec();
        key.apply(&mut data);
        let mut h = Sha256Hasher::new();
        h.update(plain);
        let a = MessageAttachment {
            title_link: Some("/file-upload/f1/abc".into()),
            image_url: Some("/file-upload/f1/abc".into()),
            encryption: serde_json::to_value(key.to_attachment()).ok(),
            hashes: Some(serde_json::json!({"sha256": h.finish_hex()})),
            ..Default::default()
        };
        (a, data)
    }

    #[test]
    fn marks_urls_and_decrypts_with_hash_check() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let (mut a, cipher) = encrypted_attachment(b"hello encrypted world");
        let original = a.clone();
        mark_attachment(&mut a, &server, "r", "m1", 0);
        let url = a.image_url.clone().unwrap();
        assert!(url.starts_with("http://localhost:3000/file-upload/f1/abc#rustket-e2e-"));
        assert_eq!(
            strip(&url),
            Some("http://localhost:3000/file-upload/f1/abc")
        );
        assert!(a.title_link.as_deref().is_some_and(is_marked));
        // Marking twice keeps the URL.
        mark_attachment(&mut a, &server, "r", "m1", 0);
        assert_eq!(a.image_url.as_deref(), Some(url.as_str()));

        // Another message pointing at the same upload with another key (and
        // even the first message's marked URL) does not replace that key.
        let (mut forged, _) = encrypted_attachment(b"garbage");
        forged.image_url = Some(url.clone());
        mark_attachment(&mut forged, &server, "r", "evil", 0);
        assert_ne!(forged.image_url.as_deref(), Some(url.as_str()));
        let mut again = original.clone();
        mark_attachment(&mut again, &server, "r", "m1", 0);
        assert_eq!(again.image_url.as_deref(), Some(url.as_str()));

        let mut d = Decryptor::for_url(&url).unwrap();
        let (x, y) = cipher.split_at(5);
        let mut out = d.apply(x);
        out.extend(d.apply(y));
        assert_eq!(out, b"hello encrypted world");
        assert!(d.finish());

        let mut d = Decryptor::for_url(&url).unwrap();
        let _ = d.apply(b"tampered bytes here!!");
        assert!(!d.finish());

        assert!(Decryptor::for_url("http://localhost:3000/file-upload/f1/abc").is_none());
        // A known token on another URL is not accepted.
        let token = url.rsplit_once(FRAGMENT).unwrap().1;
        assert!(
            Decryptor::for_url(&format!("http://localhost:3000/other{FRAGMENT}{token}")).is_none()
        );
    }

    #[test]
    fn plain_attachments_are_untouched() {
        let server = ServerUrl::parse("http://localhost:3000").unwrap();
        let mut a = MessageAttachment {
            image_url: Some("/file-upload/x/y.png".into()),
            ..Default::default()
        };
        mark_attachment(&mut a, &server, "r", "m", 0);
        assert_eq!(a.image_url.as_deref(), Some("/file-upload/x/y.png"));
    }

    /// Encrypted uploads of a files list, read through the gate: a decrypted
    /// name over 1 KiB is cut; a file whose metadata was over 64 KiB (the gate
    /// dropped it) is a file that cannot be decrypted, with nothing to
    /// download, as one whose metadata does not decrypt; a plain file is left
    /// as the server sent it.
    #[tokio::test]
    async fn file_items_cut_names_and_treat_dropped_content_as_undecryptable() {
        use rocketchat::e2e::FileMetadata;
        use rocketchat::models::FileItem;
        use serde_json::{Value, json};
        let rid = "r-files";
        let (mgr, key, server) = super::super::shown::tests::manager_with_key(rid).await;
        let mut ws = Workspace::new();
        ws.set_e2e(Some(mgr));
        let fk = FileKey::generate();
        let content = |name: &str| {
            let meta = FileMetadata::new(name, "text/plain", fk.to_attachment(), "00".into());
            key.encrypt_json(&serde_json::to_value(meta).unwrap())
                .unwrap()
                .to_json()
        };
        let item = |id: &str, content: Value| -> FileItem {
            serde_json::from_value(json!({"_id": id, "name": "upload", "size": 3,
                "path": format!("/file-upload/{id}/upload"), "content": content}))
            .unwrap()
        };
        let long = "é".repeat(3000);
        let mut items = vec![
            item("f1", content("notes.txt")),
            item("f2", content(&long)),
            item("f3", content(&"n".repeat(70 << 10))),
            item(
                "f4",
                json!({"algorithm": "rc.v1.aes-sha2", "ciphertext": "AAAA"}),
            ),
            item("f5", Value::Null),
        ];
        assert!(items[2].content.is_none() && items[2].content_dropped);
        process_file_items(&ws, &server, rid, &mut items);

        assert_eq!(items[0].name, "notes.txt");
        assert!(items[0].path.as_deref().is_some_and(is_marked));
        assert_eq!(items[0].type_group.as_deref(), Some("text"));

        let cut = &items[1].name;
        assert!(cut.len() <= FILE_NAME_BYTES && cut.len() > FILE_NAME_BYTES - 8);
        assert!(cut.ends_with(text::ELLIPSIS) && long.starts_with(cut.trim_end_matches('…')));
        assert!(items[1].path.as_deref().is_some_and(is_marked));

        let undecryptable = t!("e2e.encrypted_file");
        for f in &items[2..4] {
            assert_eq!(f.name, undecryptable, "{}", f.id);
            assert_eq!((f.path.as_deref(), f.url.as_deref()), (None, None));
            assert_eq!((f.mime.as_deref(), f.type_group.as_deref()), (None, None));
            assert_eq!(f.download_path(), None);
        }

        assert_eq!(items[4].name, "upload");
        assert_eq!(items[4].download_path(), Some("/file-upload/f5/upload"));
    }
}
