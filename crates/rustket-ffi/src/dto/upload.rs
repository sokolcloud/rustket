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
    /// Being sent (the file, then the message).
    Uploading,
    /// It failed and stays until `retry_upload` or `discard_upload`.
    /// `error` as a failed message carries one: the server's refusals as
    /// `Refused` kinds (`UploadsOff`, `FileTooLarge`, `FileTypeNotAllowed`,
    /// `NotAllowed`, …), `InvalidArgument` when the file can no longer be
    /// read, the transport's errors (`Network`, `Timeout`, …).
    Failed { error: ErrorInfo },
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
        };
        let shown = format!("{row:?}");
        assert!(
            shown.contains("upload-1") && !shown.contains("secret"),
            "{shown}"
        );
    }
}
