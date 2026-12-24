//! The workspace's memory of encrypted rooms ([`crate::e2e::memory`]) and the
//! question before readable text (docs/e2e.md §7.6.1).

use rocketchat::models::{Room, RoomType, Subscription};

use super::Workspace;
use crate::e2e::memory::{Changes, Memory, Saved, Why};
use crate::e2e::outgoing::{self, Blocked, Mode};
use crate::e2e::{AccountE2eState, RoomE2eState};

impl Workspace {
    pub fn encryption_memory(&self) -> &Memory {
        &self.encryption
    }

    #[cfg(test)]
    pub(crate) fn encryption_memory_mut(&mut self) -> &mut Memory {
        &mut self.encryption
    }

    /// Whether the person is asked before readable text goes into a room that
    /// was encrypted (on unless [`Self::set_asks_before_readable`] says no).
    pub fn asks_before_readable(&self) -> bool {
        !self.readable_unasked
    }

    pub fn set_asks_before_readable(&mut self, on: bool) {
        self.readable_unasked = !on;
        self.encryption.set_used(on);
    }

    /// Adds what was saved for account `user`, or says that it cannot be read
    /// now (`None`): then every room asks that is not known to encrypt, until
    /// this is called again. What the server said meanwhile counts over it.
    pub fn restore_encryption_memory(&mut self, user: &str, saved: Option<Saved>) {
        match saved {
            Some(saved) => self.encryption.restore(user, saved),
            None => self.encryption.restore_unread(user),
        }
        let known: Vec<(String, bool)> = self
            .rooms
            .iter()
            .filter(|(_, e)| e.is_encrypted() || entry_shows(e) != Shows::Nothing)
            .map(|(rid, e)| {
                let live = e.is_encrypted() && !self.cached_rooms.contains(rid);
                (rid.clone(), live)
            })
            .collect();
        for (rid, live) in known {
            if live {
                self.encryption.take_back(&rid, Why::RoomOff);
            }
            self.note_room(&rid);
        }
        if !self.from_cache {
            self.note_e2e_settings();
        }
        self.mark(super::Dirty::ROOMS);
    }

    /// What the memory learnt since the last call, to be saved.
    pub fn take_encryption_changes(&mut self) -> Changes {
        self.encryption.take_changes()
    }

    /// A copy of a subscription, from the server or saved, also one that is
    /// older than what is known.
    pub(super) fn note_subscription(&mut self, sub: &Subscription) {
        self.note_shown(&sub.rid, sub_shows(sub));
    }

    /// The same for a copy of a room. Only a room the person has a
    /// subscription to is remembered; one whose subscription comes later is
    /// noted then ([`Self::note_room`]).
    pub(super) fn note_room_copy(&mut self, room: &Room) {
        if self.rooms.get(&room.id).is_some_and(|e| e.sub.is_some()) {
            self.note_shown(&room.id, room_shows(room));
        }
    }

    /// The room or its subscription was replaced.
    pub(super) fn note_room(&mut self, rid: &str) {
        if let Some(e) = self.rooms.get(rid).filter(|e| e.sub.is_some()) {
            self.note_shown(rid, entry_shows(e));
        }
    }

    fn note_shown(&mut self, rid: &str, shows: Shows) {
        match shows {
            Shows::Encrypted => self.encryption.note(rid),
            Shows::Sign => self.encryption.note_sign(rid),
            Shows::Nothing => {}
        }
    }

    /// The server's settings were applied.
    pub(super) fn note_e2e_settings(&mut self) {
        if outgoing::settings(self).enabled {
            self.encryption.server_on();
        }
    }

    /// Takes back the answers given for a missing key where the key is here
    /// now. Called after each update of the app.
    pub fn note_room_keys(&mut self) {
        let Some(m) = &self.e2e else { return };
        let have: Vec<String> = self
            .encryption
            .answers()
            .iter()
            .filter(|(rid, a)| a.given(Why::NoKey) && m.can_encrypt(rid))
            .map(|(rid, _)| rid.clone())
            .collect();
        for rid in have {
            self.encryption.take_back(&rid, Why::NoKey);
        }
    }

    /// The person agreed to write readable text in `rid` for the reason they
    /// were shown. Counts only while that question is the open one. Returns
    /// whether it did.
    pub fn agree_to_readable(&mut self, rid: &str, why: Why) -> bool {
        if !matches!(outgoing::mode(self, rid), Mode::Blocked)
            || outgoing::blocked(self, rid) != Blocked::Ask(why)
        {
            return false;
        }
        self.encryption.answer(rid, why);
        self.unseal_answered(rid, why);
        self.mark_room(rid);
        true
    }

    /// The person switched the encryption of `rid` off themselves, and was
    /// told then what follows: that switch-off asks nothing more.
    pub fn switched_room_off(&mut self, rid: &str) {
        self.encryption.answer(rid, Why::RoomOff);
        self.mark_room(rid);
    }

    /// The server accepted that `rid` is encrypted, by the person's switch or
    /// as the room was asked for: nothing readable goes into it unasked, also
    /// before the room itself says so, or when it never does.
    pub fn switched_room_on(&mut self, rid: &str) {
        self.encryption.note(rid);
        self.encryption.take_back(rid, Why::RoomOff);
        self.mark_room(rid);
    }

    /// This device looked for the key of `rid` and has none: the account's
    /// keys are locked or failed, or the room's handshake ended without one.
    /// `false` while the keys may still come by themselves in a moment.
    pub(crate) fn key_missing(&self, rid: &str) -> bool {
        self.e2e.as_ref().is_some_and(|m| match m.account_state() {
            AccountE2eState::EnterPassword { .. } | AccountE2eState::Error(_) => true,
            AccountE2eState::Ready | AccountE2eState::SavePassword => matches!(
                m.room_state(rid),
                RoomE2eState::WaitingKeys | RoomE2eState::Error(_)
            ),
            _ => false,
        })
    }
}

/// What a copy of a room or a subscription says about encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shows {
    Nothing,
    /// The room may have been encrypted. Every member can leave such a sign.
    Sign,
    /// The room is encrypted, or the person had a key of it.
    Encrypted,
}

impl Shows {
    /// Only private groups and direct messages can be encrypted
    /// (`allowRoomSettingChange` of the server's room types): in another room
    /// a sign means nothing.
    fn sign(found: bool, kind: &RoomType) -> Self {
        if found && matches!(kind, RoomType::Private | RoomType::Direct) {
            Self::Sign
        } else {
            Self::Nothing
        }
    }
}

fn entry_shows(e: &super::RoomEntry) -> Shows {
    let room = e.room.as_ref().map_or(Shows::Nothing, room_shows);
    room.max(e.sub.as_ref().map_or(Shows::Nothing, sub_shows))
}

/// The signs of a room: the server keeps the id of its key after a switch-off,
/// and the newest message stays as it was sent.
fn room_shows(room: &Room) -> Shows {
    if room.encrypted == Some(true) {
        return Shows::Encrypted;
    }
    let sign = room.e2e_key_id.is_some()
        || room
            .last_message
            .as_deref()
            .is_some_and(|m| outgoing::is_encrypted_message(m) || m.bounded.encrypted_too_large);
    Shows::sign(sign, &room.t)
}

/// The subscription holds a key of the room, or held one; a sign is one that
/// another member offers.
fn sub_shows(sub: &Subscription) -> Shows {
    if sub.e2e_key.is_some() || sub.old_room_keys.as_ref().is_some_and(|k| !k.is_empty()) {
        return Shows::Encrypted;
    }
    let sign = sub.e2e_suggested_key.is_some()
        || sub
            .suggested_old_room_keys
            .as_ref()
            .is_some_and(|k| !k.is_empty());
    Shows::sign(sign, &sub.t)
}
