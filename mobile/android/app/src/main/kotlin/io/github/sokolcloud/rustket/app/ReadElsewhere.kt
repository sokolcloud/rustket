package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import io.github.sokolcloud.rustket.ffi.RoomRow

/**
 * Whether a room's notification goes because the room was read elsewhere (`mobile/rules/read-elsewhere.json`,
 * docs/mobile.md, "Rule tables"). An unread message's notification must never go; in doubt it stays,
 * and a thread's always does.
 */
object ReadElsewhere {
    /**
     * Until when each read room of [list] was read, by its id: only of a list that holds what the
     * server has now ([RoomListSnapshot.caughtUp]) and hides no room (no filter).
     */
    fun readUpTo(list: RoomListSnapshot): Map<String, Long> {
        if (!list.caughtUp || list.filter.isNotEmpty()) return emptyMap()
        val out = HashMap<String, Long>()
        for (section in list.sections) for (row in section.rooms) readUpTo(row)?.let { out[row.rid] = it }
        return out
    }

    /**
     * Until when the room was read; null: not read, or not known. Both of the row's times are the
     * server's own: a message outside threads that is later than the last reading is unread even
     * where the server counts nothing (reading the last unread thread clears its mark). Not the
     * person's own: their reply sent to the channel too is later than their last reading.
     */
    fun readUpTo(row: RoomRow): Long? {
        val seen = row.lastSeenMs ?: return null
        val newest = row.lastMessageMs ?: return null
        return seen.takeIf { row.read && (newest <= seen || row.lastMessageOwn) }
    }

    /**
     * Whether a notification goes whose newest push was sent at [newest] (Firebase's time, never
     * earlier than its message's; null: [PushShown.sent]), in a room read until [readUpTo].
     */
    fun goes(newest: Long?, readUpTo: Long?): Boolean = newest != null && readUpTo != null && newest <= readUpTo
}
