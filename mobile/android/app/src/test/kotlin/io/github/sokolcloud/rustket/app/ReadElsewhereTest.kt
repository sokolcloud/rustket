package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushNoteKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * When a notification goes because its room was read elsewhere ([ReadElsewhere]), against
 * `mobile/rules/read-elsewhere.json` (docs/mobile.md, "Rule tables"), and its use on the
 * notifications shown ([PushCancels.readElsewhere]).
 */
class ReadElsewhereTest {
    private fun JsonMembers.time(name: String): Long? = textOrNull(name)?.let(RuleTable::moment)

    @Test
    fun theTableHolds() = RuleTable("read-elsewhere.json", "goes").run("goes") { case ->
        val row = when (val v = case.value("row")) {
            is Json.Null -> null
            else -> JsonMembers(v, "\"row\"").run {
                row("r1", read = bool("read"), lastSeen = time("lastSeen"), lastMessage = time("lastMessage"), lastMessageOwn = bool("own")).also { end() }
            }
        }
        val list = snapshot(1uL, case.text("filter"), section("channels", *listOfNotNull(row).toTypedArray()), caughtUp = case.bool("caughtUp"))
        val shelf = FakeShelf()
        val cancels = PushCancels(shelf)
        case.list("pushes").forEachIndexed { i, json ->
            val (sent, kind) = JsonMembers(json, "pushes[$i]").run { (time("sent") to text("kind")).also { end() } }
            val push = when (kind) {
                "message" -> note()
                "thread" -> note(thread = "t1")
                "threadUnknown" -> note(inThread = true)
                "call" -> note(call = true)
                "idOnly" -> note(kind = PushNoteKind.ID_ONLY)
                else -> RuleTable.unknown("kind", kind)
            }
            cancels.show(PushRules.decide(push, foreground = false, on = true, several = false, at = 1, now = 1, sent = sent)!!, shelf::post)
        }
        // By what the room's notification itself says, and by the process that showed it.
        val alone = "acc|r1" in shelf.tags && ReadElsewhere.goes(shelf.sent["acc|r1"], ReadElsewhere.readUpTo(list)["r1"])
        cancels.readElsewhere("acc", ReadElsewhere.readUpTo(list))
        // Nothing else goes: a thread's stays.
        assertEquals(if (alone) listOf("acc|r1") else emptyList(), shelf.cancelled.toList())
        case.bool("goes") to alone
    }

    @Test
    fun theNewestPushOfANotification() {
        assertEquals(5L, PushRules.newest(shown = false, before = null, sent = 5))
        assertEquals(7L, PushRules.newest(shown = true, before = 7, sent = 5))
        assertEquals(9L, PushRules.newest(shown = true, before = 7, sent = 9))
        assertNull(PushRules.newest(shown = true, before = null, sent = 9))
        assertNull(PushRules.newest(shown = true, before = 7, sent = null))
    }

    /** The shelf still gives the notification as it was before the message just posted. */
    @Test
    fun aMessagePostedAMomentAgoCounts() {
        val shelf = FakeShelf().apply {
            tags += "acc|r1"
            sent["acc|r1"] = 10
        }
        val cancels = PushCancels(shelf)
        cancels.show(shown(10)) {}
        cancels.show(shown(30)) {}
        cancels.readElsewhere("acc", mapOf("r1" to 20L))
        assertEquals(emptyList<String>(), shelf.cancelled.toList())
        cancels.readElsewhere("acc", mapOf("r1" to 30L))
        assertEquals(listOf("acc|r1"), shelf.cancelled.toList())
    }

    private fun shown(sent: Long?) =
        PushRules.decide(note(), foreground = false, on = true, several = false, at = 1, now = 99, sent = sent)!!

    /** A push without a time makes its own notification stay, not the room's later ones. */
    @Test
    fun aNotificationThatIsGoneIsForgotten() {
        var now = 0L
        // Taken away by the person, without a word to the app: before the next push, or after it.
        for (swipedFirst in listOf(true, false)) {
            val shelf = FakeShelf()
            val cancels = PushCancels(shelf) { now }
            cancels.show(shown(null), shelf::post)
            shelf.tags.clear()
            now += PushCancels.LISTED_MS
            // Posted a moment ago, and not listed yet: it counts.
            cancels.readElsewhere("acc", mapOf("r1" to 20L))
            if (!swipedFirst) {
                cancels.show(shown(10), shelf::post)
                cancels.readElsewhere("acc", mapOf("r1" to 20L))
                assertEquals(emptyList<String>(), shelf.cancelled.toList())
                shelf.tags.clear()
            }
            now += PushCancels.LISTED_MS + 1
            cancels.show(shown(10), shelf::post)
            cancels.readElsewhere("acc", mapOf("r1" to 20L))
            assertEquals(listOf("acc|r1"), shelf.cancelled.toList())
        }
        // While it is listed nothing is forgotten, however long.
        val shelf = FakeShelf()
        val cancels = PushCancels(shelf) { now }
        cancels.show(shown(null), shelf::post)
        now += 10 * PushCancels.LISTED_MS
        shelf.sent["acc|r1"] = 10
        cancels.readElsewhere("acc", mapOf("r1" to 20L))
        assertEquals(emptyList<String>(), shelf.cancelled.toList())
    }

    @Test
    fun aCancelledNotificationIsForgotten() {
        val shelf = FakeShelf()
        val cancels = PushCancels(shelf) { 0 }
        cancels.show(shown(null), shelf::post)
        cancels.room("acc", "r1")
        cancels.show(shown(10), shelf::post)
        cancels.readElsewhere("acc", mapOf("r1" to 20L))
        assertEquals(listOf("acc|r1", "acc|r1"), shelf.cancelled.toList())
    }

    /** A message shown while its room is checked or its notification cancelled does not go with it. */
    @Test
    fun aMessageShownDuringACheckOrACancelStays() {
        val check: (PushCancels) -> Unit = { it.readElsewhere("acc", mapOf("r1" to 20L)) }
        val open: (PushCancels) -> Unit = { it.room("acc", "r1") }
        for ((what, act) in listOf("check" to check, "cancel" to check, "cancel" to open)) {
            val shelf = FakeShelf()
            val cancels = PushCancels(shelf)
            cancels.show(shown(10), shelf::post)
            val later = Thread { cancels.show(shown(30), shelf::post) }
            val meanwhile = {
                later.start()
                // Only a window in which it must not be shown.
                later.join(300)
            }
            if (what == "check") shelf.onRead = meanwhile else shelf.onCancel = meanwhile
            act(cancels)
            shelf.onRead = {}
            later.join(10_000)
            assertEquals(what, listOf("acc|r1"), shelf.cancelled.toList())
            assertEquals(what, listOf("acc|r1"), shelf.activeTags())
            assertEquals(what, 30L, shelf.sent["acc|r1"])
        }
    }

    @Test
    fun onlyTheAccountsOwnNotificationsGo() {
        val shelf = FakeShelf().apply {
            for (tag in listOf("a|r1", "a|r2", "ab|r1", "b|r1", "a|", PushRules.PLAIN_TAG)) {
                tags += tag
                sent[tag] = 10
            }
        }
        PushCancels(shelf).readElsewhere("a", mapOf("r1" to 20L))
        assertEquals(listOf("a|r1"), shelf.cancelled.toList())
    }
}
