package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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

    override suspend fun sendText(text: String): String {
        calls += "send:$text"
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

    override suspend fun markRead(includeThreads: Boolean) {
        calls += "read:$includeThreads"
        check()
    }

    override fun detach() {
        calls += "detach"
    }
}

/** The open room: one handle, its visibility, its reports, sending, a failed row's actions. */
class RoomSessionTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun session(ready: suspend () -> Boolean = { true }, open: suspend (RoomObserver) -> RoomHandle = {
        room.observer = it
        room
    }): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            open,
            { ZoneId.of("UTC") },
            { posted += it },
            {},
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
        assertEquals(text("room_composer.too_long", "max" to "5000"), refused.error)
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
        // "Mark read" on it: the bar comes back, nothing breaks.
        val unread = row("R", indicator = Indicator(0u, null, dot = false, highlighted = true, marked = true))
        s.markRead(unread)
        s.dismissed.await("not dismissed") { it == null }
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
                throw FfiException.InvalidArgument("x")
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
        assertEquals(text("mobile.composer.refused"), posted.single())
    }

    @Test
    fun markReadLeavesThreadsAndHidesTheBarUntilSomethingNewComes() = runBlocking<Unit> {
        val s = opened()
        val unread = row("R", indicator = Indicator(0u, null, dot = false, highlighted = true, marked = true))
        s.markRead(unread)
        assertEquals(Dismissal.of(unread), s.dismissed.value)
        // As the desktop's bar: without threads, which the phone cannot show.
        waitUntil("marked") { "read:false" in room.calls }
        // Read: the mark is done; the same unread look again later is a new unread state.
        s.rowChanged(unread.copy(indicator = unread.indicator.copy(marked = false, highlighted = false)))
        assertNull(s.dismissed.value)
        s.markRead(unread)
        s.rowChanged(unread)
        assertEquals(Dismissal.of(unread), s.dismissed.value)
        s.rowChanged(unread.copy(lastActivityMs = 2_000L))
        assertNull(s.dismissed.value)
    }

    @Test
    fun theJumpLoadsOlderPagesUntilTheFirstUnreadIsLoaded() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true))
        s.view.await("view") { it.messages == 2 }
        // The page reaches the observer only after `load_older` returned.
        room.older = {
            Thread {
                Thread.sleep(200)
                room.publish(timeline(message("o", 1), message("mine", 2, me = true), message("u", 3), divider = "u", more = true))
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
        room.publish(timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true))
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
        assertFalse(s.dividerSeen.value)
        s.layout(listOf(OnScreen("u", false)), 1u)
        assertTrue(s.dividerSeen.value)
        // A reset: the first view of the new timeline has no rows yet.
        room.publish(timeline(epoch = 2u, loading = true, divider = "u"))
        s.view.await("epoch 2") { it.epoch == 2uL }
        assertFalse(s.dividerSeen.value)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The old list still on screen is no report about the new timeline.
        s.layout(listOf(OnScreen("u", false)), 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The new list's rows are reported, also those that were on screen before.
        room.publish(timeline(message("a", 1), message("u", 2), epoch = 2u, divider = "u"))
        s.view.await("rows") { it.messages == 2 && it.epoch == 2uL }
        s.layout(listOf(OnScreen("u", false)), 2u)
        assertEquals(2, room.calls.count { it == "shown:u" })
        assertTrue(s.dividerSeen.value)
    }

    @Test
    fun theDividerBelowTheRowsOnScreenIsTracked() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), divider = "u"))
        s.view.await("view") { it.messages == 3 }
        s.layout(listOf(OnScreen("a", false)), 1u)
        assertTrue(s.dividerBelow.value)
        s.layout(listOf(OnScreen("b", false), OnScreen("u", false)), 1u)
        assertFalse(s.dividerBelow.value)
    }

    @Test
    fun theComposerLinesAndRefusalsHaveTheirSentences() {
        assertNull(SendText.blocked(SendAvailability.ALLOWED))
        val lines = SendAvailability.entries.filter { it != SendAvailability.ALLOWED }.map { SendText.blocked(it)!! }
        assertEquals("each reason its own sentence", lines.size, lines.toSet().size)
        lines.forEach(::assertResolvable)
        assertEquals(text("mobile.composer.encrypted"), SendText.failure(ErrorInfo(ErrorKind.EncryptionRequired, null)))
        assertEquals(text("mobile.composer.refused"), SendText.failure(ErrorInfo(ErrorKind.InvalidArgument, "x")))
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
        assertEquals("hi", c.begin(SendAvailability.ALLOWED))
        c.type("x")
        assertNull("one send at a time", c.begin(SendAvailability.ALLOWED))
        c.refused(text("mobile.composer.refused"))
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
        assertEquals("burst1", c.begin(SendAvailability.ALLOWED))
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
        assertEquals("too long", c.begin(SendAvailability.ALLOWED))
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
    fun afterMarkReadANewMessageBelowIsTheFirstUnreadNotTheOldDivider() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        val rows = (1..5).map { message("r$it", it.toLong()) }.toTypedArray()
        room.publish(timeline(*rows, divider = "r2"))
        s.view.await("view") { it.messages == 5 }
        assertEquals(FirstUnread("r2", false), s.firstUnread.value)
        s.markRead(row("R", indicator = Indicator(0u, null, dot = false, highlighted = true, marked = true)))
        waitUntil("marked") { "read:false" in room.calls }
        assertEquals(FirstUnread(null, false), s.firstUnread.value)
        // Scrolled up to r2..r3; bob posts; the facade keeps its divider on r2 while the room is visible.
        s.layout(listOf(OnScreen("r2", false), OnScreen("r3", false)), 1u)
        room.publish(timeline(*rows, message("n", 6), divider = "r2"))
        s.firstUnread.await("after the mark") { it.id == "n" }
        // Below the rows on screen: no bar (the button to the bottom counts it); not seen yet.
        assertTrue(s.dividerBelow.value)
        assertFalse(s.dividerSeen.value)
        // Its row on screen: seen.
        s.layout(listOf(OnScreen("r5", false), OnScreen("n", false)), 1u)
        assertTrue(s.dividerSeen.value)
        // The facade moves its divider (the room shown again): the mark is over.
        room.publish(timeline(*rows, message("n", 6), message("m", 7), divider = "m"))
        s.firstUnread.await("facade's") { it.id == "m" }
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
        assertNull(s.firstUnread.value.id)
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
}
