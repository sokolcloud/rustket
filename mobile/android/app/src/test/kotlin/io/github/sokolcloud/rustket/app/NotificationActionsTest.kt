package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.NoHandle
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.QuickNote
import io.github.sokolcloud.rustket.ffi.QuickRead
import io.github.sokolcloud.rustket.ffi.QuickReply
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.TextValue
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.yield
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * The buttons of a notification: which push gets which, what they act on once several pushes share a notification,
 * and that each press ends with exactly one post (or the notification's end), whatever happens.
 */
class NotificationActionsTest {
    private val push = FakePush()
    private val cancels = PushCancels(push.shelf)
    private val logs = CopyOnWriteArrayList<String>()

    /** What the facade was asked. */
    private val asked = CopyOnWriteArrayList<QuickNote>()
    private val fields = CopyOnWriteArrayList<String>()
    private var reply: suspend () -> QuickReply = { QuickReply.Sent("new") }
    private var read: suspend () -> QuickRead = { QuickRead.Read }
    private var offers: suspend () -> Boolean = { true }
    private var open = true

    /** The account of "acc", once it is there. */
    private var found: suspend () -> Unit = {}

    /** The bounds the facade was given. */
    private val bounds = CopyOnWriteArrayList<Long>()

    /** What runs after a press. */
    private val laters = CopyOnWriteArrayList<suspend () -> Unit>()
    private var closed = false

    private val calls = object : QuickCalls {
        override suspend fun reply(account: Account, note: QuickNote, text: String, withinMs: Long): QuickReply {
            asked += note
            bounds += withinMs
            assertEquals("noted while it runs", setOf(PushTap.dataFor(TAG)), push.prefs.noted)
            return reply()
        }

        override suspend fun read(account: Account, note: QuickNote, withinMs: Long): QuickRead {
            asked += note
            bounds += withinMs
            return read()
        }

        override suspend fun offered(account: Account, roomId: String, withinMs: Long) = offers()
    }

    private fun actions() = NotificationActions(
        calls,
        cancels,
        push,
        open = { open },
        closed = { closed },
        account = { id ->
            found()
            if (id == "acc") Account(NoHandle) else null
        },
        inField = { _, text -> fields += text },
        later = { laters += it },
        log = { logs += it },
    )

    @Before
    fun assume() = HostLibrary.assume()

    @After
    fun logsArePlain() {
        for (l in logs) for (word in listOf(MARKER_TEXT, "r1", "m1", "u1", "dev")) assertFalse(l, word in l)
        assertPushLogsPlain(logs)
        assertEquals("nothing noted after the end", emptySet<String>(), push.prefs.noted)
    }

    private fun act(account: String = "acc", reply: Boolean = true, at: Long = 1, message: String = "m1", user: String = "u1") =
        PushAct(account, user, "r1", null, message, "bob", RoomKind.Channel, "dev", at, reply = reply)

    @Test
    fun whichPushGetsWhichButtons() {
        fun of(n: io.github.sokolcloud.rustket.ffi.PushNote) = PushAct.of(n, 1)?.let { if (it.reply) "reply+read" else "read" } ?: "none"
        assertEquals("reply+read", of(note()))
        assertEquals("reply+read", of(note(thread = "t1")))
        assertEquals("a thread it does not name", "none", of(note(inThread = true)))
        assertEquals("read", of(note(encrypted = true)))
        assertEquals("read", of(note(roomKind = RoomKind.Omnichannel)))
        assertEquals("read", of(note(kind = PushNoteKind.ID_ONLY)))
        assertEquals("none", of(note(kind = PushNoteKind.ID_ONLY, room = null)))
        assertEquals("none", of(note(call = true)))
        assertEquals("none", of(note(kind = PushNoteKind.PLAIN)))
        assertEquals("none", of(note(message = null)))
        assertEquals("none", of(note(user = null)))
        assertEquals("none", of(note(account = null)))
        assertNull(PushRules.notice(PushNotice.MISSED, foreground = false, on = true, held = false, at = 1, now = 1)!!.act)
    }

    /** The buttons belong to the whole notification. */
    @Test
    fun severalPushesShareTheButtons() {
        val first = act(at = 5)
        assertEquals("m2", PushAct.joined(first, act(at = 6, message = "m2"))!!.messageId)
        assertEquals("one that came late", "m1", PushAct.joined(first, act(at = 4, message = "m0"))!!.messageId)
        assertEquals("a call changes nothing", first, PushAct.joined(first, null))
        val hidden = PushAct.joined(first, act(at = 6, reply = false))!!
        assertFalse(hidden.reply)
        assertFalse("nor does the next bring it back", PushAct.joined(hidden, act(at = 7))!!.reply)
        assertTrue("another user's is their own", PushAct.joined(hidden, act(at = 1, user = "u2"))!!.reply)
        // After an own reply a mark reaches over it; the next message is newer than it.
        val sent = first.with(ownId = "own")
        assertEquals("own", sent.toRead().messageId)
        assertEquals("m1", sent.toAnswer().messageId)
        assertEquals("m2", PushAct.joined(sent, act(at = 6, message = "m2"))!!.toRead().messageId)
    }

    @Test
    fun everyResultIsOneLineOrTheEnd() = runBlocking<Unit> {
        val error = ErrorInfo(ErrorKind.Timeout, null)
        val replies = listOf(
            QuickReply.Sent("new") to "sent",
            QuickReply.Kept("new") to "reply_kept",
            QuickReply.Unsure("new") to "reply_maybe",
            QuickReply.Refused("new", error) to "reply_refused",
            QuickReply.InField to "reply_in_field",
            QuickReply.NotSent(error) to "reply_not_sent",
        )
        for ((result, line) in replies) {
            push.answered.clear()
            reply = { result }
            actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100)
            assertEquals(listOf(TAG to line), push.answered.toList())
        }
        assertEquals("the text of one in the field only", listOf(MARKER_TEXT), fields.toList())
        push.answered.clear()
        assertTrue(push.shelf.cancelled.isEmpty())
        for (result in listOf(QuickRead.Read, QuickRead.LeftUnread)) {
            push.shelf.cancelled.clear()
            read = { result }
            actions().read(act(), 100)
            assertEquals(listOf(TAG), push.shelf.cancelled.toList())
        }
        assertTrue(push.answered.isEmpty())
        read = { QuickRead.Failed(error) }
        actions().read(act(), 100)
        assertEquals(listOf(TAG to "read_failed"), push.answered.toList())
    }

    /** A locked phone sends nothing and the text goes nowhere; a mark works there. */
    @Test
    fun aLockedPhoneSendsNothing() = runBlocking<Unit> {
        actions().reply(act(), MARKER_TEXT, locked = true, boundMs = 100)
        assertEquals(listOf(TAG to "reply_locked"), push.answered.toList())
        assertTrue(asked.isEmpty() && fields.isEmpty())
    }

    /** What must not send asks the facade nothing and says so once. */
    @Test
    fun whatIsNotOfferedSendsNothing() = runBlocking<Unit> {
        suspend fun refused(what: String, a: PushAct = act()) {
            push.answered.clear()
            actions().reply(a, MARKER_TEXT, locked = false, boundMs = 100)
            assertEquals(what, listOf("reply_not_sent"), push.answered.map { it.second })
        }
        open = false
        refused("the terms")
        open = true
        push.prefs.renew = true
        refused("a token that is to be replaced")
        assertFalse(actions().offered(act()))
        push.prefs.renew = false
        refused("no reply offered", act(reply = false))
        refused("an account that is gone", act(account = "other"))
        assertTrue(asked.isEmpty())
        closed = true
        open = false
        push.answered.clear()
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100)
        assertTrue("closed: no line", push.answered.isEmpty())
        assertEquals(listOf(TAG), push.shelf.cancelled.toList())
    }

    /** Only a "no" takes "Reply" away: it stays away for the notification's whole life. */
    @Test
    fun aReplyIsOfferedOnTheFacadesWord() = runBlocking<Unit> {
        assertTrue(actions().offered(act()))
        offers = { false }
        assertFalse(actions().offered(act()))
        offers = { throw IllegalStateException(MARKER_TEXT) }
        assertTrue(actions().offered(act()))
        offers = { CompletableDeferred<Boolean>().await() }
        assertTrue("too slow", actions().offered(act()))
        offers = { true }
        assertFalse(actions().offered(act(reply = false)))
        assertFalse(actions().offered(act(account = "other")))
    }

    /** A call that throws or does not end in its bound may have sent it. */
    @Test
    fun anEndFromOutsideLeavesOneLine() = runBlocking<Unit> {
        reply = { throw IllegalStateException(MARKER_TEXT) }
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100)
        reply = { CompletableDeferred<QuickReply>().await() }
        withTimeoutOrNull(50) { actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100) }
        assertEquals(List(2) { TAG to "reply_maybe" }, push.answered.toList())
    }

    /** The room is read elsewhere (its own reply reads it) while the reply runs: the line first, then it goes. */
    @Test
    fun aCancelDuringAReplyComesAfterItsLine() = runBlocking<Unit> {
        push.shelf.tags += TAG
        val gate = CompletableDeferred<Unit>()
        reply = {
            gate.await()
            QuickReply.Sent("new")
        }
        val running = async { actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100) }
        while (asked.isEmpty()) yield()
        cancels.room("acc", "r1")
        assertTrue(push.shelf.cancelled.isEmpty())
        gate.complete(Unit)
        running.await()
        assertEquals(listOf(TAG to "sent"), push.answered.toList())
        assertEquals(listOf(TAG), push.shelf.cancelled.toList())
        // Somebody else is signed in there: said once, then gone.
        push.shelf.cancelled.clear()
        reply = { QuickReply.NotSent(ErrorInfo(ErrorKind.NotSignedIn, null)) }
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 100)
        assertEquals(listOf(TAG), push.shelf.cancelled.toList())
    }

    /** The process ended during a reply: the next one ends the wait of the notifications still shown. */
    @Test
    fun theNextStartEndsAReplyThatWasCutOff() {
        push.prefs.noted = setOf(PushTap.dataFor(TAG), PushTap.dataFor("acc|gone"))
        push.shelf.tags += listOf(TAG, "acc|other")
        actions().recover()
        assertEquals(listOf(TAG to "reply_maybe"), push.answered.toList())
    }

    @Test
    fun theExtrasAreWrittenWholeAndReadStrictly() {
        val full = PushAct("acc", "u1", "r1", "t1", "m1", "bob", RoomKind.Private, "dev", 7, "own", reply = true)
        val sparse = PushAct("acc", "u1", "r1", null, "m1", null, null, null, 7, reply = false)
        for (a in listOf(full, sparse)) {
            val extras = ActionExtras.of(a)
            assertEquals(ActionExtras.KEYS.toSet(), extras.keys)
            val back = ActionExtras.read(extras::get)!!
            assertEquals(extras, ActionExtras.of(back))
            for (k in ActionExtras.KEYS) assertNull(k, ActionExtras.read((extras - k)::get))
        }
        assertNull(full.toAnswer().let { sparse.toAnswer().threadId })
        val extras = ActionExtras.of(full)
        for (i in listOf(0, 1, 2, 3, 4, 9)) {
            val long = extras + (ActionExtras.KEYS[i] to "x".repeat(300))
            assertNull(ActionExtras.KEYS[i], ActionExtras.read(long::get))
        }
        for ((i, v) in listOf(0 to "", 6 to "robot", 8 to "soon")) assertNull(ActionExtras.read((extras + (ActionExtras.KEYS[i] to v))::get))
        assertFalse("${full}", "r1" in "$full" || "bob" in "$full")
    }

    @Test
    fun theLinesOfAnAnswer() {
        val theirs = PushLine("hi", 100, "m1")
        val mine = PushLine("yes", 50, "own", LineBy.ME)
        val app = PushLine("not sent", 60, null, LineBy.APP)
        val sent = PushRules.answered(listOf(theirs, app), mine)
        assertEquals(listOf("hi", "yes"), sent.map { it.text })
        assertEquals("not before what it answers", 100L, sent.last().at)
        val said = PushRules.answered(sent, app)
        assertEquals(listOf("hi", "yes", "not sent"), said.map { it.text })
        val next = PushRules.lines(said, PushLine("ok", 200, "m2"))!!
        assertEquals("the app's line goes with the next", listOf("hi", "yes", "ok"), next.map { it.text })
        assertNull("the own message as a push", PushRules.lines(next, PushLine("yes", 101, "own")))
    }

    /**
     * A press [age] ms after the process's start. The facade gets a whole bound or none is made, and
     * the broadcast ends within the system's 10 s; a reply without time goes into the message field.
     */
    @Test
    fun aPressHasTimeOrSaysSo() = runBlocking<Unit> {
        suspend fun press(age: Long, given: Long?) {
            val what = "after $age ms"
            val held = age + ActionRules.hold(age)
            assertTrue("$what: held until $held", held <= ActionRules.HOLD_MS)
            for (l in listOf(asked, bounds, fields, laters, push.answered)) l.clear()
            reply = { if (bounds.last() == 0L) QuickReply.InField else QuickReply.Sent("new") }
            actions().reply(act(), MARKER_TEXT, locked = false, boundMs = ActionRules.bound(age))
            assertEquals(what, listOf(TAG to if (given == null) "reply_in_field" else "sent"), push.answered.toList())
            if (given == null) {
                assertTrue(what, asked.isEmpty())
                assertEquals("noted until the field has it", setOf(PushTap.dataFor(TAG)), push.prefs.noted)
                laters.single().invoke()
                assertEquals(what, listOf(MARKER_TEXT), fields.toList())
                assertEquals("$what: one line", 1, push.answered.size)
            } else {
                assertTrue("$what: ${bounds.single()}", bounds.single() in given - 900..given)
                assertTrue(laters.isEmpty() && fields.isEmpty())
            }
            for (l in listOf(bounds, push.answered)) l.clear()
            push.shelf.cancelled.clear()
            actions().read(act(), ActionRules.bound(age))
            if (given == null) {
                assertEquals(what, listOf(TAG to "read_failed"), push.answered.toList())
                assertTrue(what, bounds.isEmpty())
            } else {
                assertTrue(what, bounds.single() in given - 900..given)
                assertEquals(what, listOf(TAG), push.shelf.cancelled.toList())
            }
        }
        // The process was started for the press itself.
        for ((ms, given) in listOf(0L to 8_000L, 3_000L to 5_000L, 5_000L to 3_000L, 6_000L to null, 7_000L to null, 8_000L to null, 9_000L to null)) {
            press(ActionRules.age(ranBefore = false, sinceStartMs = ms, sinceMadeMs = 5), given)
        }
        // It was there before: a push started it, or the app was open.
        for (ms in listOf(0L, 3_000L, 6_000L, 7_000L, 8_000L, 9_000L, 3_600_000L)) {
            press(ActionRules.age(ranBefore = true, sinceStartMs = ms, sinceMadeMs = 5), 8_000)
        }
        press(ActionRules.age(ranBefore = false, sinceStartMs = 7_000, sinceMadeMs = 6_000), 8_000)
        assertTrue("clearly above the facade's least", ActionRules.ENOUGH_MS >= 3_000)
    }

    /** The core is not there in time: nothing is lost, and the last word is what became of the text. */
    @Test
    fun aReplyTheCoreIsTooLateForIsNotLost() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        found = { gate.await() }
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 50)
        actions().read(act(), 50)
        assertEquals(listOf(TAG to "reply_in_field", TAG to "read_failed"), push.answered.toList())
        gate.complete(Unit)
        reply = { QuickReply.InField }
        laters.single().invoke()
        assertEquals(listOf(MARKER_TEXT) to listOf(0L), fields.toList() to bounds.toList())
        // Nobody is signed in any more: said after all.
        push.answered.clear()
        found = {}
        reply = { QuickReply.NotSent(ErrorInfo(ErrorKind.NotSignedIn, null)) }
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 0)
        laters[1]()
        assertEquals(listOf("reply_in_field", "reply_not_sent"), push.answered.map { it.second })
        assertEquals(1, fields.size)
        // Nor is it called there when the core fails.
        push.answered.clear()
        reply = { error("core") }
        actions().reply(act(), MARKER_TEXT, locked = false, boundMs = 0)
        laters[2]()
        assertEquals(listOf("reply_in_field", "reply_not_sent"), push.answered.map { it.second })
        assertEquals(1, fields.size)
    }

    /** What was posted counts as listed until the system lists it, and one taken away does not. */
    @Test
    fun whatWasJustPostedStandsThere() {
        var now = 0L
        val posted = JustPosted<String> { now }
        assertEquals("listed", posted.of(TAG, "listed"))
        posted.put(TAG, "new")
        assertEquals("new", posted.of(TAG, null))
        assertEquals("the list is behind", "new", posted.of(TAG, "old"))
        assertNull(posted.of("acc|r2", null))
        now = 1_001
        assertEquals("listed", posted.of(TAG, "listed"))
        assertNull("the person took it away", posted.of(TAG, null))
        posted.put(TAG, "again")
        posted.drop(TAG)
        assertNull(posted.of(TAG, null))
    }

    /** A line of the app's stands under its room, also when the notification is gone. */
    @Test
    fun aTitleNamesTheRoom() {
        fun of(thread: String?, name: String?, sender: String?) =
            when (val t = PushRules.titleOf(PushAct("acc", "u1", "r1", thread, "m1", sender, null, name, 1, reply = true))) {
                is PushText.Plain -> t.text
                is PushText.Localized -> "${t.text.key} ${t.text.args.map { (it.value as TextValue.Text).value }}"
                null -> null
            }
        assertEquals("dev", of(null, "dev", "bob"))
        assertEquals("mobile.push.thread_title [dev]", of("t1", "dev", "bob"))
        assertEquals("bob", of(null, null, "bob"))
        assertNull(of("t1", null, null))
    }

    /** A field that is alive gets the text behind its own, as the core's draft does. */
    @Test
    fun aComposerTakesTheText() {
        val c = Composer()
        c.append("one")
        assertEquals("one", c.state.value.draftText)
        c.append("/two")
        assertEquals("one\n/two", c.state.value.draftText)
        // As the core's: a command the person typed stays one, where it is seen.
        val command = Composer()
        command.append("/leave")
        assertEquals("/leave", command.state.value.draftText)
    }

    private companion object {
        const val TAG = "acc|r1"
    }
}
