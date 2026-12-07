package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.ThreadMark
import io.github.sokolcloud.rustket.waitUntil
import java.time.LocalDate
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

/** Threads on Android: navigation, the read rule, the also-send box, the texts, the button, the session. */
class ThreadsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<io.github.sokolcloud.rustket.ffi.LocalizedText>()

    @After
    fun stop() = scope.cancel()

    // Navigation

    private val room = OpenRoom("a", "R")
    private val thread = OpenThread("a", "R", "P")

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("a", "b"), AccountPhase.SignedIn, false)

    @Test
    fun aThreadShowsOverItsRoomAndBackReturnsToTheRoom() {
        val nav = NavState(selected = "a", room = room, thread = thread)
        val screen = decide(nav)
        assertEquals(Screen.Thread("a", "R", "P"), screen)
        val back = ScreenRules.back(nav, screen)!!
        assertEquals(NavState(selected = "a", room = room), back)
        assertEquals(Screen.Room("a", "R"), decide(back))
        // Back from the room closes both.
        assertNull(ScreenRules.back(nav, Screen.Room("a", "R"))!!.thread)
    }

    @Test
    fun anotherRoomOrASignOutClosesTheThread() {
        val nav = NavState(selected = "a", room = room, thread = thread)
        // Another room (a link, a notification): the thread is not over it.
        val other = ScreenRules.normal(nav.copy(room = OpenRoom("a", "X")))
        assertNull(other.thread)
        assertEquals(Screen.Room("a", "X"), decide(other))
        // A thread of a room not on screen is never shown.
        assertEquals(Screen.Home("a"), decide(NavState(selected = "a", thread = thread)))
        assertNull(ScreenRules.thread(NavState(selected = "a", thread = thread)))
        // Signed out: the room goes, its thread with it.
        assertNull(ScreenRules.normal(nav.copy(room = null)).thread)
        assertEquals(thread, ScreenRules.thread(nav))
    }

    @Test
    fun savedStateKeepsTheThreadOnlyOverItsRoom() {
        val saved = SavedNav.of(NavState(selected = "a", room = room, thread = thread))
        assertEquals(thread, saved.thread)
        assertEquals(Screen.Thread("a", "R", "P"), decide(saved.applyTo(NavState())))
        // A room of another workspace is not restored, nor its thread.
        val stale = SavedNav("b", room, null, thread).applyTo(NavState())
        assertNull(stale.room)
        assertNull(stale.thread)
    }

    // The read rule

    private fun cond(
        onScreen: Boolean = true,
        loaded: Boolean = true,
        jumping: Boolean = false,
        listed: Boolean = true,
        newest: String? = "r3",
        laidOut: Boolean = true,
    ) = ThreadMarker.Conditions(onScreen, loaded, jumping, listed, newest, laidOut)

    @Test
    fun theMarkerNeedsEveryCondition() {
        for (c in listOf(
            cond(onScreen = false),
            cond(loaded = false),
            cond(jumping = true),
            cond(listed = false),
            cond(newest = null),
            cond(laidOut = false),
        )) {
            assertFalse(c.toString(), ThreadMarker().due(c, 0))
        }
        assertTrue(ThreadMarker().due(cond(), 0))
    }

    @Test
    fun theMarkerCallsOncePerNewestRowAndListing() {
        val m = ThreadMarker()
        assertTrue(m.due(cond(), 0))
        // While the call runs: nothing more.
        assertFalse(m.due(cond(), 1))
        m.answered(true, 2)
        assertFalse(m.due(cond(), 3))
        // A newer row, laid out: again.
        assertFalse(m.due(cond(newest = "r4", laidOut = false), 4))
        assertTrue(m.due(cond(newest = "r4"), 5))
        m.answered(true, 6)
        // Unlisted, then listed again with the same newest row: again.
        assertFalse(m.due(cond(newest = "r4", listed = false), 7))
        assertTrue(m.due(cond(newest = "r4"), 8))
    }

    @Test
    fun aFailedMarkIsTriedAgainNotBeforeFiveSeconds() {
        val m = ThreadMarker()
        assertTrue(m.due(cond(), 1_000))
        m.answered(false, 1_000)
        assertFalse(m.due(cond(), 1_000 + ThreadMarker.RETRY_MS - 1))
        assertTrue(m.due(cond(), 1_000 + ThreadMarker.RETRY_MS))
    }

    // The also-send box

    @Test
    fun theAlsoSendBoxFollowsTheFacadeUnlessTheUserChangedIt() {
        val box = AlsoSendBox()
        box.observe(null)
        assertFalse(box.checked.value)
        box.observe(true)
        assertTrue(box.checked.value)
        // Set once: a later value does not change it.
        box.observe(false)
        assertTrue(box.checked.value)
        // After a send: from the value again.
        box.sent(false)
        assertFalse(box.checked.value)

        val touched = AlsoSendBox()
        touched.set(true)
        touched.observe(false)
        assertTrue("the user's change wins", touched.checked.value)
        touched.sent(null)
        assertTrue(touched.checked.value)
        touched.observe(false)
        assertFalse("after a send the facade's value applies", touched.checked.value)
    }

    // Texts

    @Test
    fun theNewRefusalAndClosingHaveTheirSentences() {
        assertEquals(text("mobile.refusal.threads_off"), ErrorText.refusal(Refusal.THREADS_OFF, null))
        assertEquals(text("mobile.refusal.threads_off"), ErrorText.room(FfiException.Refused(Refusal.THREADS_OFF)))
        assertEquals(text("mobile.refusal.message_gone"), ErrorText.room(FfiException.Refused(Refusal.MESSAGE_GONE)))
        assertEquals(text("mobile.thread.closed_gone"), ThreadRules.gone())
    }

    @Test
    fun theSummaryAndInThreadTexts() {
        assertEquals(text("room_timeline.last_reply", "time" to "10:15"), ThreadRules.lastReply("10:15"))
        assertEquals(text("room_timeline.in_thread"), ThreadRules.inThread(""))
        assertEquals(text("room_timeline.in_thread_of", "text" to "hello"), ThreadRules.inThread("hello"))
        assertEquals(text("room_panel.thread_replies", "count" to 3L), ThreadRules.replies(3u))
        assertEquals(text("room_timeline.rc_thread_dot_mention"), ThreadRules.markLabel(ThreadMark(BadgeVariant.MENTION, true)))
        assertEquals(text("room_timeline.rc_thread_dot_all"), ThreadRules.markLabel(ThreadMark(BadgeVariant.GROUP_MENTION, true)))
        assertEquals(text("room_timeline.rc_thread_dot_unread"), ThreadRules.markLabel(ThreadMark(BadgeVariant.THREAD, true)))
        assertNull(ThreadRules.markLabel(ThreadMark(BadgeVariant.MENTION, false)))
        assertEquals(listOf(MenuItem.REPLY_THREAD, MenuItem.QUOTE, MenuItem.COPY_TEXT), MenuRules.entries(listOf(MessageAction.REPLY_IN_THREAD, MessageAction.QUOTE), true))
    }

    @Test
    fun theUnreadThreadsButtonFromAHeader() {
        assertNull(ThreadRules.button(header()))
        assertNull(ThreadRules.button(null))
        assertEquals(ThreadButton("t1", 2u, BadgeTone.UNREAD), ThreadRules.button(header(unreadThreads = listOf("t1", "t2"))))
        val mention = Indicator(5u, BadgeVariant.MENTION, false, true, false)
        assertEquals(
            ThreadButton("t1", 5u, BadgeTone.MENTION),
            ThreadRules.button(header(unreadThreads = listOf("t1", "t2"), threadsUnread = mention)),
        )
    }

    // The thread's list and session

    private fun info(parent: MessageRow? = message("P", 1), default: Boolean? = null, error: io.github.sokolcloud.rustket.ffi.ErrorInfo? = null) =
        ThreadInfo("P", parent, error, text("room_panel.thread"), 2u, FollowState.FOLLOWING, default)

    @Test
    fun theParentIsAboveTheRepliesWithThePagingRowBetween() {
        val snapshot = timeline(message("r1", 2), message("r2", 3), more = true, thread = info())
        val keys = TimelineView.of(snapshot, ZoneId.of("UTC")).items.map { it.key }.reversed()
        assertEquals(listOf("m:P", "thread:divider", "top"), keys.take(3))
        assertEquals("m:r2", keys.last())
        // All loaded: no "start of the conversation" between them.
        val all = TimelineView.of(timeline(message("r1", 2), thread = info()), ZoneId.of("UTC")).items.map { it.key }
        assertFalse("top" in all)
        // No parent yet: a progress line until the first page is in; a failure with its error.
        val loading = TimelineView.of(timeline(loading = true, thread = info(parent = null)), ZoneId.of("UTC")).items
        assertTrue(loading.any { it is TimelineItem.ThreadHead && it.error == null })
        val hidden = TimelineView.of(timeline(thread = info(parent = null)), ZoneId.of("UTC")).items
        assertFalse(hidden.any { it is TimelineItem.ThreadHead })
    }

    private val handle = FakeRoom()

    private fun threadSession(focus: ThreadFocus = ThreadFocus.None, open: suspend (RoomObserver) -> RoomHandle = {
        handle.observer = it
        handle
    }): RoomSession = RoomSession(
        key = OpenRoom("S", "R"),
        scope = CoroutineScope(scope.coroutineContext + SupervisorJob()),
        appScope = scope,
        open = open,
        zone = { ZoneId.of("UTC") },
        post = { posted += it },
        log = {},
        draftPauseMs = 10,
        focus = focus,
        thread = OpenThread("S", "R", "P"),
    ).also { it.start { true } }

    @Test
    fun aThreadSendsWithTheBoxAndMarksReadWhenItsNewestReplyWasOnScreen() = runBlocking<Unit> {
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info(default = true), unreadThreads = listOf("P")))
        s.alsoSend.checked.await("box from the facade") { it }
        s.composer.edit("hi", s.composer.state.value.version, 2, 2)
        s.send(s.composer, SendAvailability.ALLOWED)
        waitUntil("sent") { "send:hi|also" in handle.calls }
        // The screen goes to the own reply (a jump: no mark meanwhile).
        val bottom = s.scroll.await("to the bottom") { it != null }!!
        s.scrolled(bottom)
        // Not on screen: no mark; on screen with the newest reply laid out: one mark.
        s.layout(listOf(OnScreen("r1", false)), 1u)
        assertFalse("read:false" in handle.calls)
        s.screen(true)
        s.layout(listOf(OnScreen("r1", false)), 1u)
        waitUntil("marked") { "read:false" in handle.calls }
        s.layout(listOf(OnScreen("r1", false)), 1u)
        assertEquals(1, handle.calls.count { it == "read:false" })
        s.close()
    }

    @Test
    fun aGoneThreadClosesWithItsSentenceAndARefusedOpenWithItsOwn() = runBlocking<Unit> {
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        assertEquals(RoomPhase.Closed(text("mobile.thread.closed_gone")), s.phase.await("closed") { it is RoomPhase.Closed })
        s.close()
        val refused = threadSession(open = { throw FfiException.Refused(Refusal.THREADS_OFF) })
        assertEquals(RoomPhase.Closed(text("mobile.refusal.threads_off")), refused.phase.await("refused") { it is RoomPhase.Closed })
        refused.close()
    }

    @Test
    fun aReplyToGoToIsAskedForOnlyWhenTheFirstPageHoldsIt() = runBlocking<Unit> {
        val s = threadSession(focus = ThreadFocus.Row("r2"))
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), message("r2", 3), thread = info()))
        assertEquals(ScrollTarget.Row("r2", newViewing = true), s.scroll.await("scroll") { it != null }!!.target)
        s.close()
        val missing = threadSession(focus = ThreadFocus.Row("old"))
        missing.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info()))
        missing.view.await("view") { it.messages == 1 }
        assertNull(missing.scroll.value)
        missing.close()
    }

    // Fix round (A7m review)

    @Test
    fun aThreadOpensAsItsOwnThreadAndAnUnsentReplyByItsParent() {
        // The parent's summary, a sent reply's "Replied in a thread", the button: the thread is the parent's.
        assertEquals(ThreadOpen("P", "P"), ThreadRules.opening(message("P", 1)))
        assertEquals(ThreadOpen("r1", "P"), ThreadRules.opening(message("r1", 2, tmid = "P", inThread = "")))
        // An own reply still sending, or failed, has no id the server knows: opened by the parent.
        assertEquals(ThreadOpen("P", "P"), ThreadRules.opening(message("c1", 3, me = true, tmid = "P", inThread = "", delivery = Delivery.Sending)))
        val failed = Delivery.Failed(ErrorInfo(ErrorKind.Network, null))
        assertEquals(ThreadOpen("P", "P"), ThreadRules.opening(message("c2", 4, me = true, tmid = "P", inThread = "", delivery = failed)))
        // The saved state keeps the thread's own id with the message it was opened by.
        val byReply = OpenThread("a", "R", "r1", tmid = "P")
        val saved = SavedNav.of(NavState(selected = "a", room = room, thread = byReply))
        val screen = decide(saved.applyTo(NavState()))
        assertEquals(Screen.Thread("a", "R", "r1", "P"), screen)
        assertEquals(byReply, (screen as Screen.Thread).key)
    }

    @Test
    fun aRoomThatEndsSaysItOnceNotAlsoForItsThread() {
        // Gone or signed out: both handles end, the room's screen says it.
        assertTrue(ThreadRules.roomEnds(text("mobile.room.closed_gone")))
        assertTrue(ThreadRules.roomEnds(text("mobile.room.closed_signed_out")))
        // The thread's own end, or a refused open: the thread says it.
        assertFalse(ThreadRules.roomEnds(ThreadRules.gone()))
        assertFalse(ThreadRules.roomEnds(text("mobile.refusal.threads_off")))
    }

    @Test
    fun theLastReplySaysItsDayWhenItIsNotToday() {
        val zone = ZoneId.of("Asia/Bangkok")
        val today = LocalDate.of(2026, 12, 7)
        val time = { ms: Long -> "time $ms" }
        val stamp = { ms: Long -> "stamp $ms" }
        // 2026-12-07 11:04 and 2026-12-06 23:30 in Bangkok (UTC+7).
        val todayMs = java.time.ZonedDateTime.of(2026, 12, 7, 11, 4, 0, 0, zone).toInstant().toEpochMilli()
        val lastNightMs = java.time.ZonedDateTime.of(2026, 12, 6, 23, 30, 0, 0, zone).toInstant().toEpochMilli()
        assertEquals("time $todayMs", ThreadRules.lastReplyTime(todayMs, today, zone, time, stamp))
        assertEquals("stamp $lastNightMs", ThreadRules.lastReplyTime(lastNightMs, today, zone, time, stamp))
    }

    @Test
    fun aReplyLaidOutWhileAMarkIsAnsweredIsMarkedAfterIt() = runBlocking<Unit> {
        val answer = CompletableDeferred<Unit>()
        handle.readAnswer = { answer.await() }
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info(), unreadThreads = listOf("P")))
        s.view.await("r1") { it.snapshot?.rows?.size == 1 }
        s.screen(true)
        s.layout(listOf(OnScreen("r1", false)), 1u)
        waitUntil("marking for r1") { "read:false" in handle.calls }
        // Bob's r2 comes and is laid out while the call is out; the server lists the thread again.
        handle.publish(timeline(message("r1", 2), message("r2", 3), thread = info(), unreadThreads = listOf("P")))
        s.view.await("r2") { it.snapshot?.rows?.size == 2 }
        s.layout(listOf(OnScreen("r1", false), OnScreen("r2", false)), 1u)
        assertEquals(1, handle.calls.count { it == "read:false" })
        answer.complete(Unit)
        waitUntil("marked again for r2") { handle.calls.count { it == "read:false" } == 2 }
        s.close()
    }
}
