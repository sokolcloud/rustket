//! What the person typed, read out of a database that is about to be moved
//! aside (damaged, or of a newer schema): unsent messages with their
//! reactions, scheduled messages, drafts and the names of interrupted uploads
//! of the account that opens it. Each table is read by itself; one that cannot
//! be read is left out, with what was read of it before the damage kept. A
//! garbled row costs only itself.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;

use super::check::read_only;
use super::db::{self, is_corruption};
use super::{Batch, CachedDraft, OutboxEntry, Result};

#[derive(Default)]
pub(super) struct Typed {
    outbox: Vec<OutboxEntry>,
    drafts: Vec<CachedDraft>,
    uploads: Vec<String>,
}

impl Typed {
    pub(super) fn is_empty(&self) -> bool {
        self.outbox.is_empty() && self.drafts.is_empty() && self.uploads.is_empty()
    }

    pub(super) fn into_batch(self) -> Batch {
        Batch {
            outbox: Some(self.outbox),
            drafts: Some(self.drafts),
            interrupted_uploads: Some(self.uploads),
            ..Default::default()
        }
    }
}

/// Reads what `user_id` typed from the database at `path`; the connection is
/// closed when it returns.
pub(super) fn read(path: &Path, user_id: &str) -> Typed {
    match read_only(path, db::BUSY_WAIT) {
        Ok(conn) => from(&conn, user_id),
        Err(e) => {
            tracing::warn!(error = %e, "offline cache: nothing taken over");
            Typed::default()
        }
    }
}

fn from(conn: &Connection, user_id: &str) -> Typed {
    let mut typed = Typed::default();
    let owner = db::owner(conn);
    if matches!(&owner, Ok(Some(o)) if o != user_id) {
        return typed;
    }
    let owned = matches!(owner, Ok(Some(_)));
    let note = |table: &str, r: Result<()>| match r {
        Ok(()) => {}
        Err(e) if is_corruption(&e) => {
            tracing::warn!(table, error = %e, "offline cache: a table cannot be taken over whole");
        }
        // An older version has not every table.
        Err(e) => tracing::debug!(table, error = %e, "offline cache: a table is not taken over"),
    };
    let mut reactions = HashMap::new();
    note(
        "outbox_reactions",
        db::read_reactions(conn, user_id, &mut reactions),
    );
    // No `ORDER BY`: a sort reads everything before its first row.
    note("outbox", db::read_outbox(conn, "", &mut typed.outbox));
    // The table has no account of its own. A message written before the own
    // user was known names nobody: the file's owner counts then.
    typed.outbox.retain(|e| {
        let author = e.message.u.id.as_str();
        author == user_id || (owned && author.is_empty())
    });
    note(
        "scheduled",
        db::read_scheduled(conn, user_id, "", &mut typed.outbox),
    );
    note(
        "drafts",
        db::read_drafts(conn, user_id, "", &mut typed.drafts),
    );
    // Like the outbox without an account of their own, and they name nobody.
    if owned {
        let uploads = db::read_uploads(conn).map(|names| typed.uploads = names);
        note("meta", uploads);
    }
    for e in &mut typed.outbox {
        e.reactions = reactions.remove(&e.message.id).unwrap_or_default();
        // How far it got after this row was written is not known: it is looked
        // up on the server before it goes out.
        e.maybe_sent = e.queued;
    }
    // As at every write: nothing of a room stored as encrypted.
    let rids: HashSet<&str> = typed
        .outbox
        .iter()
        .map(|e| e.message.rid.as_str())
        .chain(typed.drafts.iter().map(|d| d.rid.as_str()))
        .collect();
    let sealed: HashSet<String> = rids
        .into_iter()
        .filter(|rid| db::stored_encrypted(conn, rid).unwrap_or(false))
        .map(str::to_owned)
        .collect();
    typed.outbox.retain(|e| !sealed.contains(&e.message.rid));
    typed.drafts.retain(|d| !sealed.contains(&d.rid));
    tracing::info!(
        messages = typed.outbox.len(),
        drafts = typed.drafts.len(),
        uploads = typed.uploads.len(),
        "offline cache: unsent texts taken over"
    );
    typed
}
