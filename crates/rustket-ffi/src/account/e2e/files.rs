//! End-to-end encrypted files (`docs/e2e.md` §3.8, §7.8) in the facade.
//!
//! - Received: the decrypt passes mark an encrypted attachment's addresses
//!   and keep its key in the account's registry
//!   (`AccountShared::e2e_files`, the core's `FileRegistry`); the rows give
//!   the marked addresses ([`crate::dto::attachment`]). `Account.download`
//!   of a marked address fetches the ciphertext and decrypts it as it
//!   arrives into its part file, checks the hash and only then renames it
//!   ([`decryptor`]); `fetch_asset` decrypts a picture in memory within its
//!   bound ([`decrypt_asset`]). An address whose key the registry lacks is
//!   `Refused { FileKeyMissing }` before any request.
//! - Sent: [`upload`] encrypts the file in chunks into a temporary file of
//!   ciphertext in the account's download directory (under its download
//!   gate, so neither the sign-out's removal nor the start's sweep runs
//!   beside it; the sweep removes what a crash left), uploads it as a
//!   stream under a random name with the encrypted metadata and confirms
//!   it with the encrypted message (`rustket_core::e2e::files`) under the
//!   room's key of that moment, or, after a suspension, under the one the
//!   upload began with. The temporary file is removed on every way out.
//!
//! Nothing of a file key, a decrypted name, type or description reaches a
//! log line, an error text or a `Debug` output.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::future::BoxFuture;
use rocketchat::RestClient;
use rocketchat::models::Message;
use rocketchat::rest::{Bytes, ProgressFn, UploadSource};
use rustket_core::e2e::files::{
    self as core_files, Decryptor, FileEncryptor, FileOwner, UploadError,
};
use rustket_core::e2e::{E2eManagerError, UploadSealer};
use rustket_core::posted_file::Confirming;
use tokio::sync::Semaphore;

use super::super::AccountShared;
use super::super::actor::{Actor, Cmd};
use super::super::download::{self, Held};
use super::E2eCmd;
use crate::FfiError;
use crate::error::Refusal;

/// Bytes read, encrypted and written at a time.
const CHUNK: usize = 64 * 1024;

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

// --- received files -----------------------------------------------------------

/// The workspace is replaced (a sign-in, a sign-out): the file keys of the
/// old one go, and what is shown again is marked again.
pub(in crate::account) fn workspace_replaced(actor: &mut Actor) {
    actor.shared.e2e_files.clear();
    actor.e2e.shown.forget_files();
}

/// `E2eCmd::FileKeyMissing`: the registry dropped (its limit) the key of an
/// address that was asked for. Its message is marked again in this batch's
/// pass, which brings the key back.
pub(super) fn key_missing(actor: &mut Actor, owner: FileOwner) {
    actor.e2e.shown.forget_file(&owner.rid, &owner.mid);
    actor.e2e.waiting.insert(owner.rid);
}

/// The decryptor of `url` (an address `asset_url` returned) when it is an
/// encrypted file's marked address; `None` for any other address.
/// `Refused { FileKeyMissing }` for a marked address this account holds no
/// key for (another account's, or from before a sign-out).
pub(in crate::account) fn decryptor(
    shared: &AccountShared,
    url: &str,
) -> Result<Option<Decryptor>, FfiError> {
    if !core_files::is_marked(url) {
        return Ok(None);
    }
    match shared.e2e_files.decryptor(url) {
        Some(d) => Ok(Some(d)),
        None => {
            if let Some(owner) = shared.e2e_files.missing_key(url) {
                let _ = shared.send(Cmd::E2e(E2eCmd::FileKeyMissing(owner)));
            }
            Err(refused(Refusal::FileKeyMissing))
        }
    }
}

/// The address a marked `url` is fetched from (the marker removed).
pub(in crate::account) fn request_url(url: &str) -> &str {
    core_files::strip(url).unwrap_or(url)
}

/// `url` as the name of its place in the download directory is made from
/// it: for an encrypted file whose key is held with an id of the file in
/// place of the mark, which is another one in every run.
pub(in crate::account) fn disk_address<'a>(shared: &AccountShared, url: &'a str) -> Cow<'a, str> {
    match (core_files::strip(url), shared.e2e_files.disk_id(url)) {
        (Some(base), Some(id)) => format!("{base}{}{id}", core_files::FRAGMENT).into(),
        _ => url.into(),
    }
}

/// The type of an encrypted file: as its decrypted message names it (a
/// picture's, a sound's or a video's), else by the extension of `name`
/// (the server knows only `application/octet-stream`).
pub(in crate::account) fn decrypted_type(
    shared: &AccountShared,
    url: &str,
    name: Option<&str>,
) -> Option<String> {
    let asset_type = super::super::rooms::asset_type;
    shared
        .e2e_files
        .mime(url)
        .and_then(|m| asset_type(&m))
        .or_else(|| name.and_then(|n| asset_type(rustket_core::files::mime_for(n))))
}

/// A picture fetched for `fetch_asset`, decrypted in memory: its bytes
/// checked against the hash (`Refused { FileHashMismatch }`).
pub(in crate::account) fn decrypt_asset(
    mut d: Decryptor,
    mut bytes: Vec<u8>,
) -> Result<Vec<u8>, FfiError> {
    d.apply_in_place(&mut bytes);
    if d.finish() {
        Ok(bytes)
    } else {
        bytes.fill(0);
        Err(refused(Refusal::FileHashMismatch))
    }
}

// --- sending ------------------------------------------------------------------

/// Gives the key of an upload's confirm for the key it began with, or why
/// the upload fails.
pub(in crate::account) type ConfirmKey =
    Box<dyn FnOnce(UploadSealer) -> BoxFuture<'static, Result<UploadSealer, FfiError>> + Send>;

/// What an encrypted upload needs (`rooms::uploads`). No `Debug`: it
/// carries the user's file.
pub(in crate::account) struct EncryptedUpload {
    /// The room's key the upload starts with.
    pub sealer: UploadSealer,
    /// Asked once the file is at the server, with that key: the key of the
    /// confirm (`rooms::uploads`).
    pub confirm_key: ConfirmKey,
    /// Looks for an earlier attempt's message once the file is at the server,
    /// and is told when the confirm leaves.
    pub confirming: Confirming,
    pub rest: RestClient,
    pub rid: String,
    pub tmid: Option<String>,
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    /// The message: the encrypted payload's text.
    pub caption: Option<String>,
    /// The description: the encrypted metadata's alt text.
    pub alt: Option<String>,
    /// A picture's, for the encrypted payload.
    pub sides: Option<(u32, u32)>,
    pub progress: ProgressFn,
    /// The account's download directory (the temporary file's place).
    pub dir: PathBuf,
    /// The account's download gate.
    pub gate: Arc<Semaphore>,
}

/// Why an encrypted upload failed.
pub(in crate::account) enum EncryptFail {
    /// The file could not be opened or read.
    File,
    /// The facade's own error (the device's storage, encryption refused).
    Error(FfiError),
    Rc(rocketchat::Error),
}

/// The temporary file of ciphertext, removed when dropped: every way out of
/// an upload, an abort included (the blocking step that made it drops it
/// with its output when the task is gone).
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Set when an upload's task is dropped (a cancel, a sign-out, the
/// account's end): its encryption step stops before the next chunk, removes
/// its part file and lets the gate's permit go.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `e` of the encryption as the host sees it: never a plain fallback.
fn encrypt_error(e: &E2eManagerError) -> FfiError {
    match e {
        E2eManagerError::TooLarge => refused(Refusal::EncryptedTooLarge),
        _ => FfiError::EncryptionRequired,
    }
}

fn upload_error(e: UploadError) -> EncryptFail {
    match e {
        UploadError::Encrypt(e) => EncryptFail::Error(encrypt_error(&e)),
        UploadError::Internal => EncryptFail::Error(FfiError::internal("encryption failed")),
        UploadError::Rest(e) => EncryptFail::Rc(e),
    }
}

/// Encrypts `path` into a new part file of `dir`, `CHUNK` bytes at a time
/// (blocking): the guard of the part file, the encryptor (the key and the
/// plaintext's hash) and the length. `Ok(None)` when the file is no regular
/// file the app can read, and when `stop` is set (checked before each chunk;
/// the part file is removed).
fn encrypt_into(
    path: &Path,
    dir: &Path,
    stop: &AtomicBool,
) -> std::io::Result<Option<(TempFile, FileEncryptor, u64)>> {
    use std::io::{Read as _, Write as _};
    // Looked at before it is opened: opening a pipe would wait.
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let Ok(source) = std::fs::File::open(path) else {
        return Ok(None);
    };
    let Ok(len) = source.metadata().map(|m| m.len()) else {
        return Ok(None);
    };
    download::create_private_dir(dir)?;
    let (part, mut out) = download::create_part(dir, "")?;
    let guard = TempFile(part);
    let mut enc = FileEncryptor::new();
    let mut source = source.take(len);
    let mut buf = vec![0u8; CHUNK];
    loop {
        if stop.load(Ordering::Relaxed) {
            buf.fill(0);
            return Ok(None);
        }
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                buf.fill(0);
                return Ok(None);
            }
        };
        enc.apply(&mut buf[..n]);
        out.write_all(&buf[..n])?;
    }
    buf.fill(0);
    out.sync_all()?;
    let size = enc.size();
    Ok(Some((guard, enc, size)))
}

/// Encrypts, uploads and confirms one file (§7.8), in the upload's task.
/// Holds one permit of the account's download gate from its start to its
/// end; the gate is taken with no other lock held.
pub(in crate::account) async fn upload(job: EncryptedUpload) -> Result<Message, EncryptFail> {
    let EncryptedUpload {
        sealer,
        confirm_key,
        confirming,
        rest,
        rid,
        tmid,
        path,
        name,
        mime,
        caption,
        alt,
        sides,
        progress,
        dir,
        gate,
    } = job;
    let held: Held = Arc::new(
        gate.acquire_owned()
            .await
            .map_err(|_| EncryptFail::Error(FfiError::AccountStopped))?,
    );
    let stop = Arc::new(AtomicBool::new(false));
    let _stop = StopOnDrop(stop.clone());
    let encrypted = {
        let dir = dir.clone();
        download::blocking(&held, move || encrypt_into(&path, &dir, &stop))
            .await
            .map_err(EncryptFail::Error)?
    };
    let Some((temp, enc, len)) = encrypted else {
        return Err(EncryptFail::File);
    };
    let caption = caption.unwrap_or_default();
    let mut prepared = sealer
        .seal(enc, &name, &mime)
        .map_err(|e| EncryptFail::Error(encrypt_error(&e)))?;
    core_files::finish_upload_with(&sealer, &mut prepared, alt, &caption, sides)
        .map_err(upload_error)?;
    let file = tokio::fs::File::open(&temp.0)
        .await
        .map_err(|e| EncryptFail::Error(download::storage(&e)))?;
    let source = UploadSource::Stream {
        stream: stream(file, len),
        len,
    };
    let result = async {
        let uploaded = core_files::upload_media(&rest, &rid, &prepared, source, Some(progress))
            .await
            .map_err(upload_error)?;
        let earlier = confirming.look_again(&rest).await;
        if let Some(m) = earlier.map_err(EncryptFail::Rc)? {
            return Ok(m);
        }
        let sealer = confirm_key(sealer).await.map_err(EncryptFail::Error)?;
        core_files::confirm_upload_with(
            &sealer,
            &rest,
            &rid,
            tmid,
            &mut prepared,
            &uploaded,
            &caption,
            sides,
            &confirming,
        )
        .await
        .map_err(upload_error)
    }
    .await;
    // Removed before the end is reported.
    let _ = download::blocking(&held, move || {
        drop(temp);
        Ok(())
    })
    .await;
    result
}

/// The first `len` bytes of `file` in chunks of [`CHUNK`].
fn stream(
    file: tokio::fs::File,
    len: u64,
) -> futures::stream::BoxStream<'static, std::io::Result<Bytes>> {
    use futures::StreamExt as _;
    use tokio::io::AsyncReadExt as _;
    futures::stream::unfold(Some(file.take(len)), |state| async move {
        let mut f = state?;
        let mut buf = vec![0u8; CHUNK];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
    .boxed()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustket-ffi-encrypt-into-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A dropped upload's encryption stops before its next chunk and leaves
    /// no part file; one not stopped encrypts the whole file. Seen red with
    /// the flag not looked at (the stopped step encrypted the whole file).
    #[test]
    fn a_stopped_encryption_keeps_nothing() {
        let root = scratch("stop");
        let source = root.join("plain.bin");
        std::fs::write(&source, vec![7u8; 3 * CHUNK + 5]).unwrap();
        let out = root.join("out");

        let flag = Arc::new(AtomicBool::new(false));
        drop(StopOnDrop(flag.clone()));
        assert!(flag.load(Ordering::Relaxed));
        assert!(encrypt_into(&source, &out, &flag).unwrap().is_none());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);

        let (temp, _enc, len) = encrypt_into(&source, &out, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(len, 3 * CHUNK as u64 + 5);
        assert_eq!(std::fs::metadata(&temp.0).unwrap().len(), len);
        drop(temp);
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
