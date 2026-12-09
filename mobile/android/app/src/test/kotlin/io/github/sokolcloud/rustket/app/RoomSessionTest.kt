package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.WhoReacted
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A room handle that records what the app asks; sends answer when the test says so. */
class FakeRoom : RoomHandle {
    val calls = CopyOnWriteArrayList<String>()
    var sendAnswer: () -> String = { "id" }
    var retryAnswer: CompletableDeferred<Unit>? = null
    var observer: RoomObserver? = null

    fun publish(t: TimelineSnapshot) = observer!!.onTimeline(t)

    override fun setVisible(visible: Boolean) {
        calls += "visible:$visible"
    }

    override fun messageShown(id: String) {
        calls += "shown:$id"
    }

    /** What a page brings (the test publishes it), and what `load_older` answers. */
    var older: () -> Unit = {}
    var olderAnswer = true

    /** The handle was released: every call throws as UniFFI does on a destroyed object. */
    @Volatile
    var released = false

    private fun check() {
        if (released) throw IllegalStateException("released")
    }

    override suspend fun loadOlder(): Boolean {
        calls += "older"
        check()
        older()
        return olderAnswer
    }

    override suspend fun send(text: String, quoting: List<String>, alsoToRoom: Boolean): String {
        calls += (if (quoting.isEmpty()) "send:$text" else "send:$text|quoting:${quoting.joinToString(",")}") +
            (if (alsoToRoom) "|also" else "")
        check()
        return sendAnswer()
    }

    override suspend fun retrySend(id: String) {
        calls += "retry:$id"
        retryAnswer?.await()
    }

    override fun discard(id: String) {
        calls += "discard:$id"
    }

    /** What `mark_read` waits for before it answers (each call). */
    var readAnswer: suspend () -> Unit = {}

    override suspend fun markRead(includeThreads: Boolean) {
        calls += "read:$includeThreads"
        check()
        readAnswer()
    }

    /** The core's draft of the room. */
    @Volatile
    var coreDraft = ""

    override suspend fun draft(): String {
        check()
        return coreDraft
    }

    /** Every text the app set as the core's draft, in order. */
    val drafts = CopyOnWriteArrayList<String>()

    override fun setDraft(text: String) {
        coreDraft = text
        drafts += text
    }

    override fun detach() {
        calls += "detach"
    }

    /** What `thread_list` answers (may throw); every call is recorded. */
    var threadListAnswer: suspend (ThreadFilter, String, ThreadListObserver) -> ThreadListHandle = { _, _, _ -> throw FfiException.UnknownRoom() }

    override suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle {
        calls += "threads:$filter|$text"
        check()
        return threadListAnswer(filter, text, observer)
    }

    /** What `follow_thread` waits for before it answers (each call; may throw). */
    var followAnswer: suspend (String, Boolean) -> Unit = { _, _ -> }

    override suspend fun followThread(id: String, follow: Boolean) {
        calls += "follow:$id|$follow"
        check()
        followAnswer(id, follow)
    }

    /** What the message actions answer (each may throw); every call is recorded. */
    var actionsAnswer: suspend (String) -> List<MessageAction> = { MessageAction.entries }
    var reactAnswer: suspend (String, String, Boolean) -> Unit = { _, _, _ -> }
    var whoAnswer: suspend (String) -> WhoReacted = { WhoReacted(emptyList(), 0u) }
    var linkAnswer: suspend (String) -> String = { "https://chat.example.com/channel/room?msg=$it" }
    var sourceAnswer: suspend (String) -> String = { "source $it" }
    var editAnswer: suspend (String, String) -> Unit = { _, _ -> }
    var deleteAnswer: suspend (String) -> Unit = {}

    override suspend fun messageActions(id: String): List<MessageAction> {
        calls += "actions:$id"
        check()
        return actionsAnswer(id)
    }

    override suspend fun react(id: String, reaction: String, on: Boolean) {
        calls += "react:$id|$reaction|$on"
        check()
        reactAnswer(id, reaction, on)
    }

    override suspend fun whoReacted(id: String): WhoReacted {
        calls += "who:$id"
        check()
        return whoAnswer(id)
    }

    override suspend fun messageLink(id: String): String {
        calls += "link:$id"
        check()
        return linkAnswer(id)
    }

    override suspend fun editSource(id: String): String {
        calls += "source:$id"
        check()
        return sourceAnswer(id)
    }

    override suspend fun edit(id: String, text: String) {
        calls += "edit:$id|$text"
        check()
        editAnswer(id, text)
        calls += "edit answered:$id|$text"
    }

    override suspend fun deleteMessage(id: String) {
        calls += "delete:$id"
        check()
        deleteAnswer(id)
    }
}

/** The open room: one handle, its visibility, its reports, sending, a failed row's actions. */
class RoomSessionTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun session(
        ready: suspend () -> Boolean = { true },
        composer: Composer = Composer(),
        draftPauseMs: Long = 10,
        open: suspend (RoomObserver) -> RoomHandle = {
            room.observer = it
            room
        },
    ): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            open,
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            composer,
            draftPauseMs,
        )
        s.start(ready)
        return s
    }

    private fun opened(): RoomSession = session().also { s ->
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
    }

    @Test
    fun theRoomIsVisibleOnlyWhileOnScreenAndOpenAndReportsGoOnlyThen() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val s = session(ready = { gate.await(); true })
        // On screen before the handle exists: nothing yet.
        s.screen(true)
        s.layout(listOf(OnScreen("a", false)), 1u)
        assertTrue(room.calls.isEmpty())
        gate.complete(Unit)
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("a", 1), message("b", 2), message("c", 3)))
        s.view.await("view") { it.messages == 3 }
        // Opened: visible; a layout from before it is not reported, the screen lays out again.
        assertEquals(listOf("visible:true"), room.calls.toList())
        assertEquals(1L, s.viewing.value)
        s.layout(listOf(OnScreen("a", false)), 1u)
        s.layout(listOf(OnScreen("a", false), OnScreen("b", false)), 1u)
        assertEquals(listOf("visible:true", "shown:a", "shown:b"), room.calls.toList())
        // Paused (background, screen off, another screen): hidden at once, nothing reported.
        s.screen(false)
        s.layout(listOf(OnScreen("c", false)), 1u)
        assertEquals(listOf("visible:true", "shown:a", "shown:b", "visible:false"), room.calls.toList())
        assertFalse(s.visible.value)
        // Back: visible again; only what is laid out from now on counts (a new viewing).
        s.screen(true)
        assertEquals(listOf("visible:true"), room.calls.drop(4))
        assertEquals(2L, s.viewing.value)
        s.layout(listOf(OnScreen("c", false)), 1u)
        assertEquals(listOf("visible:true", "shown:c"), room.calls.drop(4))
        // A layout of a list drawn from another timeline is no report.
        s.layout(listOf(OnScreen("x", false)), 7u)
        assertFalse("shown:x" in room.calls)
        // Closed: detached once, nothing afterwards.
        s.close()
        s.close()
        s.screen(true)
        s.layout(listOf(OnScreen("d", false)), 1u)
        s.discard("m")
        assertEquals(1, room.calls.count { it == "detach" })
        assertEquals("detach", room.calls.last())
    }

    @Test
    fun anAppMadeJumpStartsANewViewingWithTheRowsWhereItLanded() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(*(1..10).map { message("r$it", it.toLong()) }.toTypedArray()))
        s.view.await("view") { it.messages == 10 }
        s.layout(listOf(OnScreen("r1", false), OnScreen("r2", false)), 1u)
        room.calls.clear()
        // "To the latest": what the list lays out while it moves is no report; the rows passed
        // over (r3 to r8) must not lie between rows of one viewing.
        s.beginJump()
        s.layout(listOf(OnScreen("r5", false)), 1u)
        s.endJump(listOf(OnScreen("r9", false), OnScreen("r10", false)), 1u)
        assertEquals(listOf("visible:false", "visible:true", "shown:r9", "shown:r10"), room.calls.toList())
        // Hidden meanwhile: no visibility call, nothing reported.
        s.screen(false)
        room.calls.clear()
        s.beginJump()
        s.endJump(listOf(OnScreen("r1", false)), 1u)
        assertTrue(room.calls.isEmpty())
    }

    @Test
    fun theTopAsksForOlderMessagesOncePerReachJudgedOnTheDrawnTimeline() = runBlocking<Unit> {
        val s = opened()
        val page = timeline(message("a", 1), message("b", 2), more = true)
        s.pageIfNeeded(true, page)
        s.pageIfNeeded(true, page)
        s.pageIfNeeded(true, page)
        waitUntil("asked") { "older" in room.calls }
        // A page that arrived but is not drawn: the drawn top is the same reach.
        s.pageIfNeeded(true, page)
        // Loading, failed, or the start: nothing.
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1), more = true, loading = true))
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1), more = true, error = ErrorInfo(ErrorKind.Network, null)))
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1)))
        s.pageIfNeeded(false, timeline(message("-1", -1), message("a", 1), more = true))
        Thread.sleep(100)
        assertEquals(1, room.calls.count { it == "older" })
        // The page drawn with the top still on screen: the next reach.
        s.pageIfNeeded(true, timeline(message("-2", -2), message("a", 1), more = true))
        waitUntil("asked again") { room.calls.count { it == "older" } == 2 }
    }

    @Test
    fun aRoomClosedWhileOpeningIsDetachedAtOnce() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val entered = CompletableDeferred<Unit>()
        val s = session(open = {
            entered.complete(Unit)
            gate.await()
            room.observer = it
            room
        })
        s.screen(true)
        entered.await()
        s.close()
        gate.complete(Unit)
        waitUntil("detached") { "detach" in room.calls }
        assertFalse("visible:true" in room.calls)
    }

    @Test
    fun aRoomTheFacadeEndsOrCannotOpenSaysWhy() = runBlocking<Unit> {
        val s = opened()
        room.observer!!.onClosed(RoomClosedReason.GONE)
        assertEquals(RoomPhase.Closed(text("mobile.room.closed_gone")), s.phase.await("closed") { it is RoomPhase.Closed })
        val failed = session(open = { throw FfiException.UnknownRoom() })
        assertEquals(RoomPhase.Closed(text("mobile.room.closed_gone")), failed.phase.await("closed") { it is RoomPhase.Closed })
        val other = session(open = { throw FfiException.Network("x") })
        val why = (other.phase.await("closed") { it is RoomPhase.Closed } as RoomPhase.Closed).why
        assertEquals("mobile.room.open_failed", why.key)
        listOf(why, text("mobile.room.closed_gone"), text("mobile.room.closed_signed_out")).forEach(::assertResolvable)
    }

    @Test
    fun aSendTakesTheTextOnceAndARefusalKeepsIt() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        c.type("  hello  ")
        val answer = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { answer.await() }; "id" }
        s.send(c, SendAvailability.ALLOWED)
        // The field empties at once and stays editable; a second tap while the first is under way does nothing.
        assertEquals("", c.state.value.text)
        assertTrue(c.state.value.sending)
        c.type("next")
        s.send(c, SendAvailability.ALLOWED)
        answer.complete(Unit)
        c.state.await("sent") { !it.sending }
        assertEquals(listOf("send:hello"), room.calls.filter { it.startsWith("send") })
        assertEquals("what was typed during the send stays", "next", c.state.value.text)
        // The own message is shown: the list goes to the bottom.
        assertEquals(ScrollTarget.Bottom, s.scroll.await("to the bottom") { it != null }?.target)
        // Refused (too long): the text comes back, with the limit, in front of what was typed since.
        c.type("long text")
        val refuse = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { refuse.await() }; throw FfiException.MessageTooLong(5000u) }
        s.send(c, SendAvailability.ALLOWED)
        c.type("more")
        refuse.complete(Unit)
        val refused = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals("long text\nmore", refused.text)
        assertEquals(text("room_composer.too_long", "count" to 5000L), refused.error)
        // Typing again clears the reason.
        c.type("long tex")
        assertNull(c.state.value.error)
    }

    @Test
    fun aSendOnAReleasedHandleGivesTheTextBack() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        c.type("hello")
        // The room was left (its handle released) between the tap and the call.
        room.released = true
        s.send(c, SendAvailability.ALLOWED)
        val back = c.state.await("given back") { !it.sending }
        assertEquals("hello", back.text)
        assertEquals(text("room_timeline.not_sent"), back.error)
        // "Mark read" on it: nothing breaks, nothing is said.
        s.markRead()
        waitUntil("asked") { "read:false" in room.calls }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aFailedRowIsRetriedOnceAtATimeAndCanBeDiscarded() = runBlocking<Unit> {
        val s = opened()
        val answer = CompletableDeferred<Unit>()
        room.retryAnswer = answer
        s.retrySend("m1")
        s.retrySend("m1")
        waitUntil("retry asked") { "retry:m1" in room.calls }
        assertEquals(setOf("m1"), s.retrying.value)
        answer.complete(Unit)
        s.retrying.await("retry answered") { it.isEmpty() }
        assertEquals(1, room.calls.count { it == "retry:m1" })
        s.discard("m2")
        assertTrue("discard:m2" in room.calls)
        // A retry refused because the row went out meanwhile says nothing; one still failed says why.
        room.retryAnswer = null
        room.publish(timeline(message("m3", 1), message("m4", 2, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))))
        s.view.await("rows") { it.messages == 2 }
        val refusing = object : RoomHandle by room {
            override suspend fun retrySend(id: String) {
                throw FfiException.Refused(Refusal.ROOM_NOT_WRITABLE)
            }
        }
        val t = session(open = { room.observer = it; refusing })
        t.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("m3", 1), message("m4", 2, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))))
        t.view.await("rows") { it.messages == 2 }
        t.retrySend("m3")
        t.retrying.await("answered") { it.isEmpty() }
        assertTrue(posted.isEmpty())
        t.retrySend("m4")
        waitUntil("said") { posted.size == 1 }
        // The header allows sending: the refusal's own sentence.
        assertEquals(text("mobile.refusal.room_not_writable"), posted.single())
    }

    @Test
    fun markReadLeavesThreads() = runBlocking<Unit> {
        val s = opened()
        s.markRead()
        // As the desktop's bar: without threads, which the phone cannot show. The bar goes when
        // the facade says the room waits for nothing (`reading`), not by a memory of the app.
        waitUntil("marked") { "read:false" in room.calls }
    }

    @Test
    fun theJumpLoadsOlderPagesUntilTheFirstUnreadIsLoaded() = runBlocking<Unit> {
        val s = opened()
        // Only the user's own row before the divider: the first unread may be older (row (b)).
        room.publish(
            timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true, reading = RoomReading.OLDER_MESSAGES),
        )
        s.view.await("view") { it.messages == 2 }
        // The page reaches the observer only after `load_older` returned.
        room.older = {
            Thread {
                Thread.sleep(200)
                room.publish(
                    timeline(
                        message("o", 1), message("mine", 2, me = true), message("u", 3),
                        divider = "u",
                        more = true,
                        reading = RoomReading.FIRST_UNREAD,
                        firstUnread = "u",
                    ),
                )
            }.start()
        }
        s.jumpToFirstUnread()
        val request = s.scroll.await("scroll") { it != null }
        assertEquals(ScrollTarget.Row("u"), request?.target)
        assertEquals(1, room.calls.count { it == "older" })
        s.scrolled(request!!)
        assertNull(s.scroll.value)
        assertEquals("u", s.highlight.value)
    }

    @Test
    fun aJumpWhosePageNeverComesStopsWithoutLooping() = runBlocking<Unit> {
        val s = opened()
        room.publish(
            timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true, reading = RoomReading.OLDER_MESSAGES),
        )
        s.view.await("view") { it.messages == 2 }
        // `false`: nothing loaded (a page loading elsewhere, which never ends here).
        room.olderAnswer = false
        s.jumpToFirstUnread()
        waitUntil("asked") { "older" in room.calls }
        Thread.sleep(2_500)
        assertEquals(1, room.calls.count { it == "older" })
        assertNull(s.scroll.value)
    }

    @Test
    fun aNewEpochForgetsWhatWasReportedAndReportsOnlyTheNewList() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u"))
        s.view.await("view") { it.messages == 2 }
        s.layout(listOf(OnScreen("u", false)), 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // A reset: the first view of the new timeline has no rows yet.
        room.publish(timeline(epoch = 2u, loading = true, divider = "u"))
        s.view.await("epoch 2") { it.epoch == 2uL }
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The old list still on screen is no report about the new timeline.
        s.layout(listOf(OnScreen("u", false)), 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The new list's rows are reported, also those that were on screen before.
        room.publish(timeline(message("a", 1), message("u", 2), epoch = 2u, divider = "u"))
        s.view.await("rows") { it.messages == 2 && it.epoch == 2uL }
        s.layout(listOf(OnScreen("u", false)), 2u)
        assertEquals(2, room.calls.count { it == "shown:u" })
    }

    @Test
    fun theFirstUnreadBelowTheRowsOnScreenIsTracked() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), divider = "u", firstUnread = "u"))
        s.view.await("view") { it.messages == 3 }
        s.layout(listOf(OnScreen("a", false)), 1u)
        assertTrue(s.view.value.firstBelow)
        s.layout(listOf(OnScreen("b", false), OnScreen("u", false)), 1u)
        assertFalse(s.view.value.firstBelow)
        // After a mark and a new message the facade's first unread is the new row, while its
        // divider stays on the read one: "below" follows the first unread.
        s.layout(listOf(OnScreen("u", false)), 1u)
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), message("n", 4), divider = "u", firstUnread = "n"))
        s.view.await("the new row below") { it.firstBelow }
        // Read (the facade names none): nothing below.
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), message("n", 4), divider = "u"))
        s.view.await("nothing below") { it.epoch == 1uL && it.messages == 4 && !it.firstBelow }
    }

    @Test
    fun theFirstUnreadOnScreenAndALastingWaitAreTracked() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u", firstUnread = "u", reading = RoomReading.FIRST_UNREAD))
        s.view.await("view") { it.messages == 2 }
        s.layout(listOf(OnScreen("a", false)), 1u)
        assertFalse(s.view.value.firstShown)
        s.layout(listOf(OnScreen("a", false), OnScreen("u", false)), 1u)
        assertTrue(s.view.value.firstShown)
        // A short wait shows as lasting only after a moment; any other state ends it.
        assertFalse(s.view.value.waitedLong)
        room.publish(timeline(message("a", 1), message("u", 2), reading = RoomReading.ASKING_SERVER))
        s.view.await("the wait lasted") { it.waitedLong }
        room.publish(timeline(message("a", 1), message("u", 2), reading = RoomReading.NOT_WAITING))
        s.view.await("no wait") { it.snapshot?.reading == RoomReading.NOT_WAITING && !it.waitedLong }
    }

    @Test
    fun aBarOnScreenStaysWhenItsRoomStartsCatchingUpAndANewOneWaits() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        fun bar() = s.view.value.bar(null, s.visible.value)
        suspend fun show(reading: RoomReading, firstUnread: String? = null) {
            room.publish(timeline(message("u", 1), message("a", 2), divider = "u", firstUnread = firstUnread, reading = reading))
            s.view.await("view in $reading") { it.snapshot?.reading == reading }
        }
        // The first unread "u" is above the row on screen: the bar shows.
        show(RoomReading.FIRST_UNREAD, "u")
        s.layout(listOf(OnScreen("a", false)), 1u)
        assertNotNull(bar())
        // A connection drop and its catch-up: the bar on screen stays, in the first view drawn
        // in the new state too, also when the reason changes again.
        show(RoomReading.CATCHING_UP, "u")
        assertNotNull("the bar stays at the drop", bar())
        show(RoomReading.ASKING_SERVER, "u")
        assertNotNull(bar())
        show(RoomReading.OLDER_MESSAGES)
        assertNotNull(bar())
        show(RoomReading.CATCHING_UP)
        assertNotNull("the bar stays at the drop", bar())
        // A bar not on screen yet shows a short wait only after a moment: a catch-up after a
        // second, a question to the server after the facade's three seconds.
        for (r in listOf(RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER)) {
            show(RoomReading.NOT_WAITING)
            assertNull(bar())
            val began = System.nanoTime()
            show(r)
            assertNull("not at once in $r", bar())
            s.view.await("the wait in $r lasted") { it.waitedLong }
            val waited = (System.nanoTime() - began) / 1_000_000
            assertTrue("$r waited $waited ms", waited >= UnreadBarRules.waitMs(r) - 50)
            assertNotNull(bar())
        }
        assertEquals(UnreadBarRules.SHORT_WAIT_MS, UnreadBarRules.waitMs(RoomReading.CATCHING_UP))
        assertTrue(UnreadBarRules.waitMs(RoomReading.ASKING_SERVER) > 3_000)
    }

    @Test
    fun aBarOnScreenNeverDropsOutForAFrameWhenItsRoomChangesState() = runBlocking<Unit> {
        // Every frame reads the bar from the latest value of each of its inputs. Sampled at every
        // emission of every input (unconfined: in the emitting thread, before anything else runs),
        // a bar on screen before and after a change of the room's state is never missing in
        // between: neither when a catch-up or a question to the server ends nor when one begins.
        fun snap(r: RoomReading) = when (r) {
            RoomReading.NOT_WAITING -> timeline(message("u", 1), message("a", 2), divider = "u", reading = r)
            RoomReading.OLDER_MESSAGES -> timeline(message("u", 1), message("a", 2), divider = "u", more = true, reading = r)
            else -> timeline(message("u", 1), message("a", 2), divider = "u", reading = r, firstUnread = "u")
        }
        val checked = mutableListOf<String>()
        for (p in RoomReading.entries) for (n in RoomReading.entries) {
            if (p == n || p == RoomReading.NOT_WAITING) continue
            val fake = FakeRoom()
            val s = session(open = { fake.observer = it; fake })
            s.phase.await("open") { it == RoomPhase.Open }
            s.screen(true)
            fun bar() = s.view.value.bar(null, s.visible.value) != null
            suspend fun show(r: RoomReading) {
                fake.publish(snap(r))
                s.view.await("view in $r") { it.snapshot?.reading == r }
            }
            show(RoomReading.NOT_WAITING)
            // The first unread "u" above the row on screen.
            s.layout(listOf(OnScreen("a", false)), 1u)
            // A short wait with its bar on screen begins under a bar.
            if (UnreadBarRules.shortWait(p)) show(RoomReading.FIRST_UNREAD)
            show(p)
            assertTrue("a bar in $p", bar())
            val seen = CopyOnWriteArrayList<Boolean>()
            val sampler = CoroutineScope(Dispatchers.Unconfined).launch {
                launch { s.view.collect { seen += bar() } }
                launch { s.visible.collect { seen += bar() } }
            }
            fake.publish(snap(n))
            s.view.await("view in $n") { it.snapshot?.reading == n }
            sampler.cancel()
            if (n == RoomReading.NOT_WAITING) {
                assertFalse("no bar once read", bar())
            } else {
                assertTrue("the bar stays from $p to $n", bar())
                assertFalse("no frame without the bar from $p to $n: $seen", false in seen)
                checked += "$p>$n"
            }
            s.close()
        }
        // Among them the four ends of a short wait under a bar.
        for (p in listOf(RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER)) {
            for (n in listOf(RoomReading.FIRST_UNREAD, RoomReading.OLDER_MESSAGES)) assertTrue("$p>$n" in checked)
        }
    }

    @Test
    fun theComposerLinesAndRefusalsHaveTheirSentences() {
        assertNull(SendText.blocked(SendAvailability.ALLOWED))
        val lines = SendAvailability.entries.filter { it != SendAvailability.ALLOWED }.map { SendText.blocked(it)!! }
        assertEquals("each reason its own sentence", lines.size, lines.toSet().size)
        lines.forEach(::assertResolvable)
        assertEquals(text("mobile.composer.encrypted"), SendText.failure(ErrorInfo(ErrorKind.EncryptionRequired, null)))
        // An empty text never leaves the composer; with quotes, the quoted message is what was refused.
        assertEquals(text("app.error"), SendText.failure(ErrorInfo(ErrorKind.InvalidArgument, "x")))
        assertEquals(
            text("mobile.composer.quote_unavailable"),
            SendText.failure(ErrorInfo(ErrorKind.InvalidArgument, "x"), quoting = true),
        )
        assertResolvable(SendText.failure(ErrorInfo(ErrorKind.MessageTooLong(5000u), null)))
        assertEquals(text("errors.network"), SendText.failure(ErrorInfo(ErrorKind.Network, null)))
    }

    @Test
    fun aBlankTextOrABlockedRoomSendsNothing() {
        val c = Composer()
        c.type("   \n ")
        assertFalse(c.state.value.canSend)
        assertNull(c.begin(SendAvailability.ALLOWED))
        c.type("hi")
        assertNull(c.begin(SendAvailability.READ_ONLY))
        assertEquals("hi", c.state.value.text)
        assertEquals("hi", c.begin(SendAvailability.ALLOWED)?.text)
        c.type("x")
        assertNull("one send at a time", c.begin(SendAvailability.ALLOWED))
        c.refused(text("mobile.refusal.other"))
        assertEquals("hi\nx", c.state.value.text)
        c.type("hi")
        // A restored draft fills only an empty composer.
        c.restore("other")
        assertEquals("hi", c.state.value.text)
        val fresh = Composer()
        fresh.restore("saved")
        assertEquals("saved", fresh.state.value.text)
        assertEquals(1L, fresh.state.value.version)
        // Not while a send is under way (its text may come back).
        val busy = Composer()
        busy.type("a")
        busy.begin(SendAvailability.ALLOWED)
        busy.restore("saved")
        assertEquals("", busy.state.value.text)
    }

    @Test
    fun aFailedRowHasItsLinesAndASentOrPendingRowNone() {
        // The failed row's lines (and its buttons) belong to Delivery.Failed only.
        val failed = RowTexts.failed(Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        assertEquals(listOf(text("room_timeline.not_sent"), text("errors.network")), failed)
        assertTrue(RowTexts.failed(Delivery.Sent).isEmpty())
        assertTrue(RowTexts.failed(Delivery.Sending).isEmpty())
        assertTrue(RetryRules.stillFailed(timeline(message("f", 1, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))), "f"))
        assertFalse(RetryRules.stillFailed(timeline(message("f", 1)), "f"))
        assertFalse(RetryRules.stillFailed(null, "f"))
    }

    @Test
    fun aKeyTypedOnATextTheSendTookNeverBringsItBack() {
        val c = Composer()
        c.type("burst1")
        val field = c.state.value.version
        assertEquals("burst1", c.begin(SendAvailability.ALLOWED)?.text)
        // The field, not drawn again yet, still holds the sent text: only the new letter counts.
        c.edit("burst1b", field)
        assertEquals("b", c.state.value.text)
        c.edit("burst1bc", field)
        assertEquals("bc", c.state.value.text)
        // A deletion in the old text is dropped; the field drawn again edits the new text.
        c.edit("burst", field)
        assertEquals("bc", c.state.value.text)
        val drawn = c.state.value.version
        c.edit("bcd", drawn, 3, 3)
        assertEquals("bcd", c.state.value.text)
        c.sent()
        assertEquals("bcd", c.state.value.text)
        assertFalse(c.state.value.sending)
        // The cursor is kept (a rotation rebuilds the field there).
        c.edit("bcd", c.state.value.version, 1, 2)
        assertEquals(1 to 2, c.state.value.selection())
        assertEquals(3 to 3, ComposerState("abc", selectionStart = 5, selectionEnd = 1).selection())
        // A draft is never in a log line through toString.
        assertFalse("bcd" in c.state.value.toString())
    }

    @Test
    fun aRefusalsReasonStaysUntilTheTextReallyChanges() {
        val c = Composer()
        c.type("too long")
        val typed = c.state.value.version
        assertEquals("too long", c.begin(SendAvailability.ALLOWED)?.text)
        val sending = c.state.value.version
        val reason = SendText.failure(ErrorInfo(ErrorKind.MessageTooLong(5000u), null))
        c.refused(reason)
        val back = c.state.value.version
        // The keyboard edits the rebuilt field by itself: its composing region, the cursor, the same text.
        c.edit("too long", back, 4, 8)
        c.edit("too long", back)
        // Late edits of the fields before (nothing typed): no change either.
        c.edit("", sending)
        c.edit("too long", typed)
        assertEquals(reason, c.state.value.error)
        assertEquals("too long", c.state.value.text)
        // The user changes the text: the reason goes.
        c.edit("too lon", back, 7, 7)
        assertNull(c.state.value.error)
        // A send again clears it as well.
        c.begin(SendAvailability.ALLOWED)
        c.refused(reason)
        assertEquals(reason, c.state.value.error)
        c.begin(SendAvailability.ALLOWED)
        assertNull(c.state.value.error)
    }

    @Test
    fun theCoreDraftComesInAndFollowsTheField() = runBlocking<Unit> {
        // Typed on another screen of this process: the core's draft fills the empty field.
        room.coreDraft = "kept in the core"
        val composer = Composer()
        val s = session(composer = composer)
        s.phase.await("open") { it == RoomPhase.Open }
        composer.state.await("the core's draft") { it.text == "kept in the core" }
        // The field's text goes to the core (the room list's mark), a send clears it.
        composer.type("typed here")
        waitUntil("the draft set") { room.coreDraft == "typed here" }
        s.send(composer, SendAvailability.ALLOWED)
        waitUntil("the draft cleared") { room.coreDraft == "" }
        // A field with text keeps it: the core's draft does not replace what was typed.
        room.coreDraft = "other"
        val typed = Composer().also { it.type("mine") }
        val t = session(composer = typed)
        t.phase.await("open") { it == RoomPhase.Open }
        waitUntil("mine set") { room.coreDraft == "mine" }
        assertEquals("mine", typed.state.value.text)
    }

    /**
     * Each change of the core's draft recomputes the room list: the field's text goes to the core
     * once typing pauses, when the room is hidden or left, and an emptied field at once, never
     * at every keystroke.
     */
    @Test
    fun theCoreDraftFollowsTheFieldWhenTypingPauses() = runBlocking<Unit> {
        val composer = Composer()
        // A pause longer than the test: only hiding, leaving or emptying the field sends.
        val s = session(composer = composer, draftPauseMs = 60_000)
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        composer.type("h")
        composer.type("he")
        composer.type("hel")
        Thread.sleep(300)
        assertTrue("sent while typing: ${room.drafts}", room.drafts.isEmpty())
        // Hidden (another screen over the room, the app in the background): sent now.
        s.screen(false)
        waitUntil("the draft on hiding") { room.drafts.toList() == listOf("hel") }
        s.screen(true)
        composer.type("hello")
        // An emptied field (a send, cleared by hand) at once.
        composer.type("")
        waitUntil("the draft cleared") { room.drafts.lastOrNull() == "" }
        assertEquals(listOf("hel", ""), room.drafts.toList())
        // Left: what was typed goes before the handle is released.
        composer.type("bye")
        s.close()
        assertEquals(listOf("hel", "", "bye"), room.drafts.toList())
        assertEquals("detach", room.calls.last())
    }

    @Test
    fun theDrawnDividerStaysWhenTheFacadeDropsIt() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u"))
        s.view.await("view") { it.messages == 2 }
        // A jump to the bottom shows the room again; read, the facade names no divider.
        room.publish(timeline(message("a", 1), message("u", 2), message("b", 3)))
        val kept = s.view.await("kept") { it.messages == 3 }
        assertTrue(kept.items.any { it == TimelineItem.Divider("u") })
        // A new timeline starts without it.
        room.publish(timeline(message("a", 1), message("u", 2), epoch = 2u))
        val fresh = s.view.await("epoch 2") { it.epoch == 2uL }
        assertFalse(fresh.items.any { it is TimelineItem.Divider })
    }

    @Test
    fun theListMemoryIsTheSessionsForOneTimeline() {
        val s = session(ready = { false })
        val one = s.listMemory(1u)
        assertTrue(one === s.listMemory(1u))
        val two = s.listMemory(2u)
        assertFalse(one === two)
        assertEquals(2uL, two.epoch)
    }

    @Test
    fun aDraftKeepsToItsUserAndFitsTheSavedState() {
        val owners = DraftOwners()
        assertFalse(owners.signedIn("S", "alice"))
        // The server ended the session; alice signs in again: her drafts stay.
        assertFalse(owners.signedIn("S", "alice"))
        // bob signs in there: alice's drafts go.
        assertTrue(owners.signedIn("S", "bob"))
        owners.forget("S")
        assertFalse(owners.signedIn("S", "carol"))
        assertNull(DraftRules.forSavedState(null))
        assertNull(DraftRules.forSavedState(""))
        assertEquals("short", DraftRules.forSavedState("short"))
        val long = "x".repeat(DraftRules.MAX_SAVED + 10)
        assertEquals(DraftRules.MAX_SAVED, DraftRules.forSavedState(long)!!.length)
        // A pair of surrogates is never cut in two.
        val emoji = "x".repeat(DraftRules.MAX_SAVED - 1) + "😀"
        assertEquals(DraftRules.MAX_SAVED - 1, DraftRules.forSavedState(emoji)!!.length)
    }

    @Test
    fun aChangedEditWaitsInTheRoomWhenItIsLeftWithoutTheQuestion() = runBlocking<Unit> {
        val composer = Composer()
        composer.type("draft")
        val s = session(composer = composer)
        s.phase.await("open") { it == RoomPhase.Open }
        s.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("changed")
        // A link or a notification switches the room: nobody was asked, nothing is lost.
        s.close()
        assertEquals("changed", composer.state.value.text)
        assertNotNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.draftText)
        // An unchanged edit goes with the room, the draft comes back.
        val t = session(composer = composer)
        t.phase.await("open") { it == RoomPhase.Open }
        composer.cancelEdit()
        t.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        t.close()
        assertNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.text)
    }
}
