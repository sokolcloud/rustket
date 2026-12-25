//! Which unsent messages may stand in the offline cache's outbox.

use rocketchat::models::Message;

use super::account::live;
use super::drafts::{plain_room, room_plaintext_on_disk};
use crate::Workspace;

/// Pending messages hold the plaintext until they are encrypted at send
/// time, so only those of rooms known to be unencrypted are persisted, and none
/// written for an encrypted one. One that is on the disk stays while its room
/// is not known yet (the cached rooms were cleared, the initial load is not in)
/// or only may have been encrypted; a room holding a room key counts as
/// encrypted.
pub fn persistable(ws: &Workspace, m: &Message, on_disk: bool) -> bool {
    // It is not lost by a sign, or because the memory cannot tell.
    let stays = on_disk && !ws.encryption_memory().rooms().contains(&m.rid);
    if m.is_encrypted()
        || m.e2e.is_some()
        || ws.is_sealed(&m.id)
        || (ws.asks_before_plain(&m.id) && !(stays && ws.waits_for_answer(&m.id)))
    {
        return false;
    }
    let known = if stays {
        plain_room(ws, &m.rid)
    } else {
        room_plaintext_on_disk(ws, &m.rid)
    };
    known.unwrap_or(on_disk && !live(ws))
}
