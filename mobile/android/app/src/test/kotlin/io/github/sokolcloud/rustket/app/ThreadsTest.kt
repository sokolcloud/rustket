package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FollowState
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
        // A plain dot has words too, whatever its colour.
        for (v in BadgeVariant.entries) assertEquals(text("room_timeline.rc_thread_dot_unread"), ThreadRules.markLabel(ThreadMark(v, false)))
        assertEquals(listOf(MenuItem.REPLY_THREAD, MenuItem.QUOTE, MenuItem.COPY_TEXT), MenuRules.entries(listOf(MessageAction.REPLY_IN_THREAD, MessageAction.QUOTE), true))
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

    private fun threadSession(
        focus: ThreadFocus = ThreadFocus.None,
        online: kotlinx.coroutines.flow.Flow<AccountLink> = kotlinx.coroutines.flow.emptyFlow(),
        open: suspend (RoomObserver) -> RoomHandle = {
            handle.observer = it
            handle
        },
    ): RoomSession = RoomSession(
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
        online = online,
    ).also { it.start { true } }

    @Test
    fun aThreadSendsWithTheBox() = runBlocking<Unit> {
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info(default = true), unreadThreads = listOf("P")))
        s.alsoSend.checked.await("box from the facade") { it }
        s.composer.edit("hi", s.composer.state.value.version, 2, 2)
        s.send(s.composer, SendAvailability.Allowed)
        waitUntil("sent") { "send:hi|also" in handle.calls }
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

    // Threads part two: the facade's read rule

    private fun shown(id: String) = handle.calls.count { it == "shown:$id" }

    @Test
    fun aThreadReportsItsRowsAsARoomDoesAndNeverMarksItself() = runBlocking<Unit> {
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), message("r2", 3), thread = info(), unreadThreads = listOf("P")))
        s.view.await("rows") { it.snapshot?.rows?.size == 2 }
        val rows = listOf(OnScreen("P", false), OnScreen("r1", false), OnScreen("r2", false))
        // Not on screen: nothing reported.
        s.layout(rows, 1u)
        assertTrue(handle.calls.none { it.startsWith("shown:") })
        // On screen: visible, every row laid out reported once, the parent included.
        s.screen(true)
        assertTrue("visible:true" in handle.calls)
        s.layout(rows, 1u)
        s.layout(rows, 1u)
        assertEquals(listOf(1, 1, 1), listOf(shown("P"), shown("r1"), shown("r2")))
        // Left and shown again: a new viewing, reported again.
        s.screen(false)
        assertEquals("visible:false", handle.calls.last())
        s.screen(true)
        s.layout(rows, 1u)
        assertEquals(2, shown("r2"))
        // A reload (a new epoch): the old list's layout counts nothing, the new one's again.
        handle.publish(timeline(message("r1", 2), message("r2", 3), epoch = 2u, thread = info(), unreadThreads = listOf("P")))
        s.view.await("reloaded") { it.epoch == 2uL }
        s.layout(rows, 1u)
        assertEquals(2, shown("r2"))
        s.layout(rows, 2u)
        assertEquals(3, shown("r2"))
        // The app never marks a thread by itself.
        assertTrue(handle.calls.none { it.startsWith("read:") })
        s.close()
    }

    @Test
    fun savedRepliesReplacedByThePageAreReportedAgain() = runBlocking<Unit> {
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        val before = s.viewing.value
        handle.publish(timeline(message("r1", 2), more = true, loading = true, thread = info(), saved = true))
        s.view.await("saved replies") { it.snapshot?.savedRows == true }
        val rows = listOf(OnScreen("P", false), OnScreen("r1", false))
        s.layout(rows, 1u)
        assertEquals(listOf(1, 1), listOf(shown("P"), shown("r1")))
        handle.publish(timeline(message("r1", 2), thread = info()))
        s.viewing.await("laid out again") { it == before + 1 }
        s.layout(rows, 1u)
        assertEquals(listOf(2, 2), listOf(shown("P"), shown("r1")))
        assertTrue(handle.calls.none { it.startsWith("read:") })
        s.close()
    }

    @Test
    fun theRowsOnScreenAreReportedAgainAfterAReconnect() = runBlocking<Unit> {
        val online = kotlinx.coroutines.flow.MutableSharedFlow<AccountLink>(extraBufferCapacity = 8)
        val s = threadSession(online = online)
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info()))
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        s.screen(true)
        val rows = listOf(OnScreen("r1", false))
        s.layout(rows, 1u)
        assertEquals(1, shown("r1"))
        val before = s.viewing.value
        online.subscriptionCount.await("watching the connection") { it > 0 }
        // Connected, then not, then again (the sync idle throughout).
        online.tryEmit(AccountLink(online = true))
        online.tryEmit(AccountLink(online = false))
        online.tryEmit(AccountLink(online = true))
        // The reconnect's snapshots (the facade catches up): the screen lays out again.
        waitUntil("a new viewing") {
            handle.publish(timeline(message("r1", 2), message("r2", 3), thread = info()))
            s.viewing.value > before
        }
        s.layout(rows + OnScreen("r2", false), 1u)
        assertEquals(2, shown("r1"))
        assertEquals(1, shown("r2"))
        s.close()
    }

    @Test
    fun theRowsOnScreenAreReportedAgainWhenTheReconnectsSyncEndsWithNoNewSnapshot() = runBlocking<Unit> {
        val online = kotlinx.coroutines.flow.MutableSharedFlow<AccountLink>(extraBufferCapacity = 8)
        val s = threadSession(online = online)
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = info()))
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        s.screen(true)
        val rows = listOf(OnScreen("r1", false))
        s.layout(rows, 1u)
        assertEquals(1, shown("r1"))
        online.subscriptionCount.await("watching the connection") { it > 0 }
        online.tryEmit(AccountLink(online = true))
        online.tryEmit(AccountLink(online = false))
        val before = s.viewing.value
        // Back: the facade's resync starts its new viewing and its sync; nothing in the thread
        // changed, so no timeline snapshot comes. Once the sync is idle the rows are reported again.
        online.tryEmit(AccountLink(online = true, syncIdle = false))
        online.tryEmit(AccountLink(online = true, syncIdle = true))
        waitUntil("a new viewing") { s.viewing.value > before }
        s.layout(rows, 1u)
        assertEquals(2, shown("r1"))
        s.close()
    }

    @Test
    fun theRowsAreReportedAgainWhenTheSyncIsIdleWhileOnline() {
        val offline = AccountLink(online = false, syncIdle = false)
        val loading = AccountLink(online = true, syncIdle = false)
        val idle = AccountLink(online = true)
        assertTrue(ReconnectRules.reportNow(loading, idle))
        // Offline (a sync that failed meanwhile ends while the link is down): not yet.
        assertFalse(ReconnectRules.reportNow(offline, AccountLink(online = false)))
        // Idle again at once with the link back (the sync's states were not seen apart).
        assertTrue(ReconnectRules.reportNow(offline, idle))
        assertFalse(ReconnectRules.reportNow(idle, idle))
        assertFalse(ReconnectRules.reportNow(null, idle))
        assertFalse(ReconnectRules.reportNow(idle, loading))
        assertTrue(ReconnectRules.reconnected(AccountLink(online = false), loading))
        assertFalse(ReconnectRules.reconnected(loading, idle))
        assertFalse(ReconnectRules.reconnected(null, idle))
    }

    @Test
    fun theRoomHandleIsHiddenWhileAThreadCoversIt() {
        // The thread's screen replaces the room's (ScreenRules), whose Presence then says gone.
        val nav = NavState(selected = "a", room = room, thread = thread)
        assertEquals(Screen.Thread("a", "R", "P"), decide(nav))
        val roomHandle = FakeRoom()
        val presence = RoomPresence({ roomHandle.setVisible(it) }, covered = false)
        presence.resumed(true)
        presence.focused(true)
        assertEquals("visible:true", roomHandle.calls.last())
        presence.gone()
        assertEquals("visible:false", roomHandle.calls.last())
        // Back to the room: a new presence of its screen shows it again.
        val again = RoomPresence({ roomHandle.setVisible(it) }, covered = false)
        again.resumed(true)
        again.focused(true)
        assertEquals("visible:true", roomHandle.calls.last())
    }

    // Focusing a reply

    @Test
    fun aFocusedReplyIsPagedToWithNothingReportedUntilTheListIsThere() = runBlocking<Unit> {
        val s = threadSession(focus = ThreadFocus.Row("r1"))
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        // The older page comes when the test says so.
        val gate = java.util.concurrent.CountDownLatch(1)
        handle.older = {
            gate.await()
            handle.publish(timeline(message("r1", 1), message("r2", 2), message("r3", 3), thread = info()))
        }
        handle.publish(timeline(message("r2", 2), message("r3", 3), more = true, thread = info()))
        s.view.await("first page") { it.snapshot?.rows?.size == 2 }
        // The newest replies are laid out first: not reported, also while the page is asked for.
        s.layout(listOf(OnScreen("r2", false), OnScreen("r3", false)), 1u)
        waitUntil("paging") { "older" in handle.calls }
        s.layout(listOf(OnScreen("r2", false), OnScreen("r3", false)), 1u)
        gate.countDown()
        val request = s.scroll.await("to the reply") { it != null }!!
        assertEquals(ScrollTarget.Row("r1", newViewing = true), request.target)
        assertEquals(1, handle.calls.count { it == "older" })
        s.layout(listOf(OnScreen("r2", false), OnScreen("r3", false)), 1u)
        assertTrue(handle.calls.none { it.startsWith("shown:") })
        assertTrue(s.focusing)
        // The screen's jump to it ends the focus with the rows where it landed.
        s.beginJump()
        s.endJump(listOf(OnScreen("P", false), OnScreen("r1", false)), 1u)
        s.scrolled(request)
        assertFalse(s.focusing)
        assertEquals(listOf(0, 1, 1), listOf(shown("r3"), shown("r1"), shown("P")))
        s.close()
    }

    @Test
    fun aReplyNeverFoundShowsTheNewestRepliesReportedFromThen() = runBlocking<Unit> {
        val s = threadSession(focus = ThreadFocus.Row("gone"))
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        val viewing = s.viewing.value
        handle.publish(timeline(message("r1", 2), more = false, thread = info()))
        s.viewing.await("laid out again") { it > viewing }
        assertFalse(s.focusing)
        assertNull("no jump", s.scroll.value)
        assertTrue("no page past the start", "older" !in handle.calls)
        // The focus ends by the timeline itself; the view the list is laid out from comes on its own.
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        s.layout(listOf(OnScreen("r1", false)), 1u)
        assertEquals(1, shown("r1"))
        s.close()
    }

    @Test
    fun aFailedPageEndsTheFocusAtTheNewestReplies() = runBlocking<Unit> {
        val s = threadSession(focus = ThreadFocus.Row("old"))
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        handle.older = { throw FfiException.RateLimited(5_000u) }
        handle.publish(timeline(message("r1", 2), more = true, thread = info()))
        waitUntil("focus ended") { !s.focusing }
        assertEquals(1, handle.calls.count { it == "older" })
        assertNull(s.scroll.value)
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        s.layout(listOf(OnScreen("r1", false)), 1u)
        assertEquals(1, shown("r1"))
        // A list that could not go to a reply it was asked for also ends the focus.
        val t = threadSession(focus = ThreadFocus.Row("r1"))
        t.phase.await("open") { it == RoomPhase.Open }
        t.screen(true)
        handle.publish(timeline(message("r1", 2), message("r2", 3), thread = info()))
        val request = t.scroll.await("to the reply") { it != null }!!
        assertTrue(t.focusing)
        t.scrolled(request, reached = false)
        assertFalse(t.focusing)
        t.view.await("rows") { it.snapshot?.rows?.size == 2 }
        t.layout(listOf(OnScreen("r2", false)), 1u)
        assertEquals(1, shown("r2"))
        s.close()
        t.close()
    }

    // The bell

    private fun infoWith(following: FollowState?) =
        ThreadInfo("P", message("P", 1), null, text("room_panel.thread"), 2u, following, null)

    @Test
    fun theBellShowsWhatTheSnapshotSays() {
        assertNull(ThreadRules.bell(null, emptySet()))
        assertNull("no bell offered", ThreadRules.bell(infoWith(null), emptySet()))
        val following = ThreadRules.bell(infoWith(FollowState.FOLLOWING), emptySet())!!
        assertEquals(text("room_panel.thread_following"), following.label)
        assertEquals(listOf(false), following.choices)
        assertFalse(following.busy)
        val not = ThreadRules.bell(infoWith(FollowState.NOT_FOLLOWING), emptySet())!!
        assertEquals(text("room_panel.thread_not_following"), not.label)
        assertEquals(listOf(true), not.choices)
        // Unknown: neither state, both actions.
        val unknown = ThreadRules.bell(infoWith(FollowState.UNKNOWN), emptySet())!!
        assertNull(unknown.label)
        assertEquals(listOf(true, false), unknown.choices)
        // In flight: off.
        assertTrue(ThreadRules.bell(infoWith(FollowState.FOLLOWING), setOf("P"))!!.busy)
        assertFalse(ThreadRules.bell(infoWith(FollowState.FOLLOWING), setOf("Q"))!!.busy)
    }

    @Test
    fun theBellCallsOnceAtATimeAndSaysAFailure() = runBlocking<Unit> {
        val answer = CompletableDeferred<Unit>()
        handle.followAnswer = { _, _ -> answer.await() }
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2), thread = infoWith(FollowState.NOT_FOLLOWING)))
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        s.followThread(true)
        s.actions.following.await("in flight") { "P" in it }
        s.followThread(true)
        // The call starts in a coroutine of its own: it is waited for, not expected at once.
        waitUntil("called") { handle.calls.any { it.startsWith("follow:") } }
        assertEquals("follow:P|true", handle.calls.first { it.startsWith("follow:") })
        // No change of the app's own: the snapshot still says not following.
        assertEquals(FollowState.NOT_FOLLOWING, s.timeline.value?.thread?.following)
        answer.complete(Unit)
        s.actions.following.await("answered") { it.isEmpty() }
        // The second tap made no call.
        assertEquals(1, handle.calls.count { it.startsWith("follow:") })
        assertTrue(posted.isEmpty())
        // A failure says so, and the bell takes taps again.
        handle.followAnswer = { _, _ -> throw FfiException.RateLimited(1_000u) }
        s.followThread(false)
        waitUntil("said") { ThreadRules.followFailed() in posted }
        s.actions.following.await("answered") { it.isEmpty() }
        assertEquals("follow:P|false", handle.calls.last { it.startsWith("follow:") })
        s.close()
    }

    @Test
    fun theMenuFollowsAndUnfollowsTheThreadOfAMessage() = runBlocking<Unit> {
        assertEquals(
            listOf(MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.FOLLOW),
            MenuRules.entries(listOf(MessageAction.QUOTE, MessageAction.FOLLOW), true),
        )
        assertEquals(listOf(MenuItem.UNFOLLOW, MenuItem.DELETE), MenuRules.entries(listOf(MessageAction.UNFOLLOW, MessageAction.DELETE), false))
        val s = threadSession()
        s.phase.await("open") { it == RoomPhase.Open }
        handle.publish(timeline(message("r1", 2, tmid = "P"), thread = infoWith(FollowState.UNKNOWN)))
        s.view.await("rows") { it.snapshot?.rows?.size == 1 }
        handle.actionsAnswer = { listOf(MessageAction.QUOTE, MessageAction.FOLLOW, MessageAction.UNFOLLOW) }
        val reply = message("r1", 2, tmid = "P")
        s.actions.openMenu(reply, MessageModels.of(reply, null), true)
        val menu = s.actions.menu.await("filled") { it is MenuState.Open && it.entries != null } as MenuState.Open
        assertEquals(listOf(MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.FOLLOW, MenuItem.UNFOLLOW), menu.entries)
        waitUntil("armed") { s.actions.choose(MenuItem.FOLLOW) != null }
        // A reply's id follows its thread; the thread's bell is off meanwhile.
        waitUntil("followed") { "follow:r1|true" in handle.calls }
        s.close()
    }

    // Texts of part two

    @Test
    fun thePartTwoTexts() {
        assertEquals(text("room_panel.thread_new_replies", "count" to "3"), ThreadRules.newBelow(3, thread = true))
        assertEquals(text("room_timeline.new_messages", "count" to "3"), ThreadRules.newBelow(3, thread = false))
        assertEquals(text("room_timeline.act_follow"), ThreadRules.followAction(true))
        assertEquals(text("room_timeline.act_unfollow"), ThreadRules.followAction(false))
        assertEquals(text("room_panel.thread_follow_failed"), ThreadRules.followFailed())
        assertEquals(text("mobile.thread.follow_bell"), ThreadRules.bellName())
        assertEquals("room_timeline.act_follow", MenuItem.FOLLOW.key)
        assertEquals("room_timeline.act_unfollow", MenuItem.UNFOLLOW.key)
    }

    @Test
    fun theSummaryShowsAtMostThreeFaces() {
        val people = (1..5).map { io.github.sokolcloud.rustket.ffi.Participant("u$it", "https://chat.example.com/avatar/uid/u$it") }
        val summary = io.github.sokolcloud.rustket.ffi.ThreadSummary(4u, 10L, people, FollowState.FOLLOWING, null)
        assertEquals(listOf("u1", "u2", "u3"), ThreadRules.faces(summary).map { it.userId })
        assertEquals(emptyList<io.github.sokolcloud.rustket.ffi.Participant>(), ThreadRules.faces(summary.copy(participants = emptyList())))
    }

    @Test
    fun theAlsoSendBoxGoesBesideTheFieldInALowWindowWithTheKeyboardUp() {
        assertTrue(ThreadRules.alsoSendInline(QuoteBars.LOW_WINDOW_DP - 1, keyboard = true))
        assertFalse(ThreadRules.alsoSendInline(QuoteBars.LOW_WINDOW_DP - 1, keyboard = false))
        assertFalse(ThreadRules.alsoSendInline(QuoteBars.LOW_WINDOW_DP, keyboard = true))
    }
}
