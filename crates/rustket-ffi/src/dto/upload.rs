//! Sending a file (`Room.send_file`): what the host passes and the rows of
//! the uploads a room or thread handle shows (`RoomObserver.on_uploads`).
//!
//! No `Debug` on what carries the user's file (its path, name, type, text):
//! a `Debug` output can reach a log line. `UploadRow` has one that leaves the
//! name out.

use crate::error::ErrorInfo;

/// The file `Room.send_file` sends. The facade only reads it, never changes
/// or deletes it.
#[derive(Clone, uniffi::Record)]
pub struct FileToSend {
    /// An absolute path of a regular file the app can read (Android: a copy
    /// of a picked document in the app's cache; iOS: a file of the app's
    /// container). Keep it until the upload's row has left the list.
    pub path: String,
    /// The file name the room shows (an empty one takes the path's last
    /// component). Cleaned as a shown file's name is: no separators,
    /// control or bidi characters, at most 200 characters, its extension kept.
    pub name: String,
    /// The MIME type (`image/jpeg`), when the host knows it; otherwise the
    /// facade takes it from the name's extension (the desktop's table).
    #[uniffi(default)]
    pub mime: Option<String>,
    /// The sides of a picture as it is shown, after the turn its EXIF data
    /// asks for, when the host knows them: an encrypted room's members get
    /// them with the file (the server measures the files of the others). Used
    /// only when both are given, each from 1 to 10 000.
    #[uniffi(default)]
    pub width: Option<u32>,
    #[uniffi(default)]
    pub height: Option<u32>,
}

impl FileToSend {
    /// The picture's sides, when both can be a picture's.
    pub(crate) fn sides(&self) -> Option<(u32, u32)> {
        let side = 1..=crate::dto::attachment::MAX_SIDE;
        self.width
            .zip(self.height)
            .filter(|(w, h)| side.contains(w) && side.contains(h))
    }
}

/// What `Room.send_file` sends with the file; later versions add fields with
/// defaults.
#[derive(Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FileOptions {
    /// A message sent with the file (the composer's text: trimmed, an
    /// unclosed code block closed; a slash command is refused).
    #[uniffi(default)]
    pub text: Option<String>,
    /// The file's description, shown under it as its caption (trimmed).
    #[uniffi(default)]
    pub description: Option<String>,
    /// The person agreed, by a button that says so, that this file and its
    /// texts go out readable although the room is encrypted
    /// (`RoomEncryption.files_encrypted` false in a room that encrypts, or
    /// after a yes to `UnencryptedReason.NoKey`). Without it such a file is
    /// `Refused { EncryptionChanged }`, when it is sent, at its start and at a
    /// retry. It never makes a file go out readable that can be encrypted.
    #[uniffi(default = false)]
    pub readable: bool,
}

/// One upload of a room or thread handle, in the order they were sent.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct UploadRow {
    /// The id `send_file` returned; the key for `cancel_upload`,
    /// `retry_upload` and `discard_upload`.
    pub id: String,
    /// The file name as it goes to the server (cleaned, see `FileToSend`).
    pub name: String,
    /// The file's size in bytes when it was checked.
    pub size: u64,
    /// Bytes handed to the connection so far: it moves by whole percents of
    /// `size`, at most every 200 ms; 0 unless `Uploading`.
    pub sent: u64,
    pub state: UploadState,
    /// Beside `Failed` only: the question before readable text stopped it
    /// (`SendAvailability::AskUnencrypted`), and `Room.write_unencrypted`
    /// starts it again by itself. `false` once the question is gone, and for
    /// a file accepted encrypted: it never goes out readable.
    #[uniffi(default = false)]
    pub asks: bool,
    /// Beside `Failed` only: the file may be in the room all the same, the
    /// answer to its last step was lost. `Room.retry_upload` looks for its
    /// message first and does not send it twice; when the message comes by
    /// itself the row leaves the list. `false`: as far as is known it was not
    /// posted.
    #[uniffi(default = false)]
    pub maybe_sent: bool,
}

impl std::fmt::Debug for UploadRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadRow")
            .field("id", &self.id)
            .field("size", &self.size)
            .field("sent", &self.sent)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Where an upload stands. A finished upload (its message posted) leaves the
/// list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UploadState {
    /// Waiting for its turn: two uploads of an account run at once.
    Waiting,
    /// Being sent (the file, then the message), or looked for first
    /// (`UploadRow.maybe_sent`).
    Uploading,
    /// It failed and stays until `retry_upload` or `discard_upload`.
    /// `error` as a failed message carries one: the server's refusals as
    /// `Refused` kinds (`UploadsOff`, `FileTooLarge`, `FileTypeNotAllowed`,
    /// `NotAllowed`, …), `InvalidArgument` when the file can no longer be
    /// read, the transport's errors (`Network`, `Timeout`, …).
    Failed { error: ErrorInfo },
}

/// The uploads of an account in numbers (`Account.uploads_summary`). It
/// names no file and no room but the place of the last failure.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct UploadsSummary {
    /// Being checked, waiting and running, as
    /// `AccountSnapshot.uploads_active`.
    pub active: u32,
    /// Bytes sent of `total`, each upload's as its row says (`sent`).
    pub sent: u64,
    /// The size of the waiting and running files together; 0 while none is
    /// known. An upload that ends leaves both numbers.
    pub total: u64,
    /// How often an upload of this account failed in this process: it only
    /// grows, so a host takes a difference. Neither a cancelled upload nor
    /// a refused retry counts.
    pub failures: u64,
    /// Where the last of them failed; `None` once the account signed out.
    pub last_failure: Option<FailedUpload>,
}

impl UploadsSummary {
    /// Every upload stopped: nothing is active any more.
    pub(crate) fn stop(&mut self) {
        self.active = 0;
        self.sent = 0;
        self.total = 0;
    }
}

/// The room of a failed upload (and its thread).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FailedUpload {
    pub rid: String,
    pub tmid: Option<String>,
}

/// An upload that the end of an earlier process cut off
/// (`Account.take_cut_uploads`). It never holds a path.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct CutUpload {
    pub rid: String,
    pub tmid: Option<String>,
    /// The room's name now; `None` when the account no longer has the room.
    pub room_name: Option<String>,
    /// The file's name; `None` for a room that is encrypted.
    pub file: Option<String>,
}

/// Without the names, which are the user's.
impl std::fmt::Debug for CutUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CutUpload").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name is the user's: a `Debug` output can reach a log line.
    #[test]
    fn debug_leaves_the_name_out() {
        let row = UploadRow {
            id: "upload-1".into(),
            name: "secret-name.pdf".into(),
            size: 10,
            sent: 5,
            state: UploadState::Uploading,
            asks: false,
            maybe_sent: false,
        };
        let shown = format!("{row:?}");
        assert!(
            shown.contains("upload-1") && !shown.contains("secret"),
            "{shown}"
        );
    }
}
