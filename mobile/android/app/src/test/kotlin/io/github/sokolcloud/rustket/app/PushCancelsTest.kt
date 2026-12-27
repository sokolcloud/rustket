package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** Which notifications go with a room, a thread, an account and the switch ([PushCancels]); a room read elsewhere: [ReadElsewhereTest]. */
class PushCancelsTest {
    private val shelf = FakeShelf()

    private fun shown(room: String = "r1", thread: String? = null, account: String = "acc", sent: Long? = 10) =
        PushRules.decide(note(account = account, room = room, thread = thread), foreground = false, on = true, several = false, at = 1, now = 99, sent = sent)!!

    private fun listed(vararg tags: String) {
        shelf.tags += tags
    }

    @Test
    fun aRoomTakesItsThreadsAlong() {
        listed("acc|r1", "acc|r1|t1", "acc|r1|t2", "acc|r2", "acc|r2|t1", "acc|r10", "acc|r10|t1", "acc|", "acc2|r1|t1", PushRules.PLAIN_TAG)
        PushCancels(shelf).room("acc", "r1")
        assertEquals(listOf("acc|r1", "acc|r1|t1", "acc|r1|t2"), shelf.cancelled.sorted())
    }

    @Test
    fun aThreadGoesAlone() {
        listed("acc|r1", "acc|r1|t1", "acc|r1|t10", "acc|r2|t1")
        PushCancels(shelf).thread("acc", "r1", "t1")
        assertEquals(listOf("acc|r1|t1"), shelf.cancelled.toList())
    }

    /** Android lists a notification a moment after it was posted. */
    @Test
    fun whatWasPostedAMomentAgoGoesToo() {
        val all = listOf("acc|r1|t1", "acc|r1", "acc|r2|t1", "b|r1|t1")
        fun after(act: PushCancels.() -> Unit): List<String> {
            shelf.cancelled.clear()
            val cancels = PushCancels(shelf)
            // Posted, and not listed.
            cancels.show(shown(thread = "t1")) {}
            cancels.show(shown()) {}
            cancels.show(shown(room = "r2", thread = "t1")) {}
            cancels.show(shown(account = "b", thread = "t1")) {}
            cancels.act()
            return shelf.cancelled.sorted()
        }
        assertEquals(all.take(2).sorted(), after { room("acc", "r1") })
        assertEquals(all.take(3).sorted(), after { account("acc") })
        assertEquals(all.sorted(), after { all() })
    }

    /** One of an earlier version, a thread's line among the room's: it stays when its room was read, and goes with its room. */
    @Test
    fun aNotificationOfAnEarlierVersionIsTreatedAsBefore() {
        listed("acc|r1")
        shelf.sent["acc|r1"] = null
        val cancels = PushCancels(shelf)
        cancels.show(shown(sent = 10), shelf::post)
        cancels.show(shown(thread = "t1", sent = 11), shelf::post)
        cancels.readElsewhere("acc", mapOf("r1" to 20L))
        assertEquals(emptyList<String>(), shelf.cancelled.toList())
        cancels.room("acc", "r1")
        assertEquals(listOf("acc|r1", "acc|r1|t1"), shelf.cancelled.sorted())
        // The room's next one is its own.
        cancels.show(shown(sent = 30), shelf::post)
        cancels.show(shown(thread = "t1", sent = 31), shelf::post)
        cancels.readElsewhere("acc", mapOf("r1" to 40L))
        assertEquals(listOf("acc|r1", "acc|r1", "acc|r1|t1"), shelf.cancelled.sorted())
        assertEquals(listOf("acc|r1|t1"), shelf.activeTags())
    }
}
