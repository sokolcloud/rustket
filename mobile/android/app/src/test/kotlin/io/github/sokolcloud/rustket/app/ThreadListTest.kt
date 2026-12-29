package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Participant
import io.github.sokolcloud.rustket.ffi.PreviewKind
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomPreview
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.ThreadListRow
import io.github.sokolcloud.rustket.ffi.ThreadListSnapshot
import io.github.sokolcloud.rustket.ffi.ThreadMark
import io.github.sokolcloud.rustket.waitUntil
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

/** One list the fake facade opened: its query, its observer, and what its calls answer. */
class FakeList(val filter: ThreadFilter, val text: String, val observer: ThreadListObserver) : ThreadListHandle {
    val calls = CopyOnWriteArrayList<String>()

    @Volatile var detached = false
    var moreAnswer: suspend () -> Boolean = { true }
    var followAnswer: suspend (String, Boolean) -> Unit = { _, _ -> }

    override suspend fun loadMore(): Boolean {
        calls += "more"
        return moreAnswer()
    }

    override suspend fun followThread(tmid: String, follow: Boolean) {
        calls += "follow:$tmid|$follow"
        followAnswer(tmid, follow)
    }

    override fun detach() {
        calls += "detach"
        detached = true
    }
}

/** The room handle's `thread_list`: records every open; an open may wait for the test ([gate]) or throw ([refuse]). */
class FakeLists : ThreadListOpener {
    val opened = CopyOnWriteArrayList<FakeList>()
    @Volatile var gate: CompletableDeferred<Unit>? = null
    @Volatile var refuse: FfiException? = null

    override suspend fun open(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle {
        val list = FakeList(filter, text, observer)
        // The first snapshot comes before the call returns, as the facade publishes it.
        observer.onThreads(snapshot(filter, loading = true))
        gate?.await()
        refuse?.let { throw it }
        opened += list
        return list
    }
}

fun listRow(
    id: String,
    following: FollowState = FollowState.NOT_FOLLOWING,
    followers: List<Participant> = emptyList(),
    count: ULong = followers.size.toULong(),
    unread: ThreadMark? = null,
) = ThreadListRow(
    id,
    Author("u1", "alice", "Alice", "https://chat.example.com/avatar/alice", false),
    1_000,
    RoomPreview(PreviewKind.TEXT, text("mobile.text", "text" to "parent $id"), 1_000),
    3u,
    2_000,
    followers,
    count,
    following,
    unread,
)

fun snapshot(
    filter: ThreadFilter = ThreadFilter.ALL,
    vararg rows: ThreadListRow,
    version: ULong = 1u,
    more: Boolean = false,
    loading: Boolean = false,
    error: ErrorInfo? = null,
) = ThreadListSnapshot("R", filter, version, rows.toList(), rows.size.toULong(), more, loading, error)

/** The Threads button and the thread list: rules, the session's states, navigation, texts. */
class ThreadListTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val lists = FakeLists()
    private val key = OpenThreadList("a", "R")

    @After
    fun stop() = scope.cancel()

    private fun session(start: ThreadQuery = ThreadQuery(), pauseMs: Long = 50, room: suspend () -> ThreadListOpener = { lists }) =
        ThreadListSession(
            key = key,
            scope = CoroutineScope(scope.coroutineContext + SupervisorJob()),
            room = room,
            post = { posted += it },
            log = {},
            start = start,
            pauseMs = pauseMs,
        ).also { it.start() }

    /**
     * List [n] is opened and the session has taken its handle. The fake records a list before
     * its open returns, so the record alone does not say that a tap, a page or a close reaches it.
     */
    private fun waitOpened(s: ThreadListSession, n: Int = 1) = waitUntil("list $n") { lists.opened.size == n && s.attached }

    // The button

    @Test
    fun theThreadsButtonShowsWhileThreadsAreOnWithTheRoomListsIndicator() {
        assertNull(ThreadListRules.button(null))
        assertNull(ThreadListRules.button(header(threads = false, unreadThreads = listOf("t1"))))
        val none = ThreadListRules.button(header())!!
        assertEquals(ThreadsButton(null, null, false), none)
        assertEquals(ThreadQuery(ThreadFilter.ALL), ThreadListRules.startQuery(none))
        val mention = ThreadListRules.button(header(unreadThreads = listOf("t1"), threadsUnread = Indicator(5u, BadgeVariant.MENTION, false, true, false)))!!
        assertEquals(ThreadsButton(Badge(5u, BadgeTone.MENTION), null, true), mention)
        assertEquals(ThreadQuery(ThreadFilter.UNREAD), ThreadListRules.startQuery(mention))
        // A dot without a number, as a room row draws it.
        val dot = ThreadListRules.button(header(threadsUnread = Indicator(0u, BadgeVariant.THREAD, true, false, false)))!!
        assertEquals(ThreadsButton(null, BadgeTone.THREAD, true), dot)
        assertEquals(ThreadFilter.UNREAD, ThreadListRules.startQuery(dot).filter)
        // Unread ids without an indicator still open on "Unread".
        assertTrue(ThreadListRules.button(header(unreadThreads = listOf("t1")))!!.unread)
    }

    // The session

    @Test
    fun aListOpensWithItsQueryAndShowsItsSnapshots() = runBlocking<Unit> {
        val s = session(ThreadQuery(ThreadFilter.UNREAD, "  hello "))
        waitOpened(s)
        val list = lists.opened[0]
        // The facade gets the trimmed text; the field keeps what was typed.
        assertEquals(ThreadFilter.UNREAD to "hello", list.filter to list.text)
        assertEquals("  hello ", s.state.value.query.text)
        assertEquals(ListFooter.LOADING, ThreadListRules.footer(s.state.value))
        list.observer.onThreads(snapshot(ThreadFilter.UNREAD, listRow("t1"), version = 2u))
        val shown = s.state.await("rows") { it.list?.rows?.size == 1 }
        assertEquals(ListFooter.NONE, ThreadListRules.footer(shown))
        list.observer.onThreads(snapshot(ThreadFilter.UNREAD, version = 3u))
        assertEquals(ListFooter.EMPTY, ThreadListRules.footer(s.state.await("empty") { it.list?.version == 3uL }))
        s.close()
        assertTrue(list.detached)
    }

    @Test
    fun aNewPillIsANewListAndTheOldOnesLateWordsAreDropped() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        val first = lists.opened[0]
        first.observer.onThreads(snapshot(ThreadFilter.ALL, listRow("old"), version = 2u))
        s.state.await("old rows") { it.list?.rows?.size == 1 }
        val before = s.state.value.generation
        s.setFilter(ThreadFilter.FOLLOWING)
        // Detached at once, and the screen shows no row of it.
        assertTrue(first.detached)
        assertNull(s.state.value.list?.rows?.firstOrNull())
        assertTrue(s.state.value.generation > before)
        waitUntil("second") { lists.opened.size == 2 }
        val second = lists.opened[1]
        assertEquals(ThreadFilter.FOLLOWING, second.filter)
        // A late snapshot of the list left is never shown (a callback sets the state before it returns).
        first.observer.onThreads(snapshot(ThreadFilter.ALL, listRow("late"), version = 9u))
        first.observer.onClosed(RoomClosedReason.GONE)
        assertTrue(s.state.value.list?.rows.orEmpty().none { it.id == "late" })
        assertEquals(ThreadFilter.FOLLOWING, s.state.value.list?.filter)
        second.observer.onThreads(snapshot(ThreadFilter.FOLLOWING, listRow("new"), version = 2u))
        assertEquals("new", s.state.await("new rows") { it.list?.rows?.isNotEmpty() == true }.list!!.rows[0].id)
        assertNull(s.closedWhy.value)
        // The same pill again changes nothing.
        s.setFilter(ThreadFilter.FOLLOWING)
        assertFalse(second.detached)
        s.close()
    }

    @Test
    fun anOpenThatAnswersAfterTheUserMovedOnIsDetached() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        lists.gate = gate
        val s = session()
        s.state.await("first snapshot") { it.list != null }
        s.setFilter(ThreadFilter.UNREAD)
        lists.gate = null
        gate.complete(Unit)
        waitUntil("both answered") { lists.opened.size == 2 }
        val all = lists.opened.first { it.filter == ThreadFilter.ALL }
        val unread = lists.opened.first { it.filter == ThreadFilter.UNREAD }
        waitUntil("the stale list detached") { all.detached }
        assertFalse(unread.detached)
        assertEquals(ThreadFilter.UNREAD, s.state.value.list!!.filter)
        s.close()
    }

    @Test
    fun theFooterAloneTakesTheListsPlaceUntilTheListHasRows() {
        val q = ThreadQuery()
        val loading = ThreadListState(query = q, listed = q)
        // Loading, "No threads", a failed open: no list is drawn, only the footer in its place.
        assertFalse(ThreadListRules.showsRows(loading))
        assertFalse(ThreadListRules.showsRows(loading.copy(list = snapshot(loading = true))))
        assertFalse(ThreadListRules.showsRows(loading.copy(list = snapshot())))
        assertFalse(ThreadListRules.showsRows(loading.copy(failed = text("mobile.refusal.threads_off"))))
        // The first page: the list is drawn with its rows, so it starts at the first one.
        val first = loading.copy(list = snapshot(ThreadFilter.ALL, listRow("t1"), more = true))
        assertTrue(ThreadListRules.showsRows(first))
        assertTrue(ThreadListRules.showsRows(first.copy(paging = true)))
        assertTrue(ThreadListRules.showsRows(first.copy(list = first.list!!.copy(error = ErrorInfo(ErrorKind.Network, null)))))
        // A list not laid out yet is not at its end: the open asks for one page only.
        assertFalse(ThreadListRules.endInView(null, 0))
        assertFalse(ThreadListRules.wantsMore(first, ThreadListRules.endInView(null, 0)))
        assertFalse(ThreadListRules.endInView(9, 26))
        assertTrue(ThreadListRules.endInView(25, 26))
        assertTrue(ThreadListRules.wantsMore(first, ThreadListRules.endInView(25, 26)))
    }

    @Test
    fun nothingIsOpenedWhileTypingGoesOn() = runBlocking<Unit> {
        // A pause no test waits out: a fixed wait then only bounds a window in which nothing may happen.
        val s = session(pauseMs = 60_000)
        waitOpened(s)
        val first = lists.opened[0]
        s.type("h")
        Thread.sleep(150)
        assertEquals(1, lists.opened.size)
        s.type("he")
        s.type("hel")
        // While typing goes on the old list stays.
        Thread.sleep(150)
        assertEquals(1, lists.opened.size)
        assertFalse(first.detached)
        assertEquals("hel", s.state.value.query.text)
        assertEquals("", s.state.value.listed.text)
        s.close()
    }

    @Test
    fun typingIsANewListOnceItPauses() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        val first = lists.opened[0]
        // One keystroke: a slow test thread cannot make a pause between two of them.
        s.type("hel")
        assertEquals("hel", s.state.value.query.text)
        waitUntil("searched") { lists.opened.size == 2 }
        assertEquals("hel", lists.opened[1].text)
        // The list left is detached by the coroutine that asked for the new one, right after it.
        waitUntil("the first list detached") { first.detached }
        assertEquals("hel", s.state.value.listed.text)
        // White space the facade trims asks for the same list: none is made.
        s.type("hel ")
        s.state.await("listed follows") { it.listed.text == "hel " }
        assertEquals(2, lists.opened.size)
        // The field keeps at most what the facade takes.
        s.type("x".repeat(ThreadListRules.MAX_TEXT + 5))
        assertEquals(ThreadListRules.MAX_TEXT, s.state.value.query.text.length)
        s.close()
    }

    @Test
    fun aPillWhileASearchWaitsIsOneNewListWithTheTextTypedSoFar() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        s.type("hello")
        s.setFilter(ThreadFilter.UNREAD)
        // On a slow machine the pause may end before the pill: the text's list then comes first
        // and the pill's after it, so the test looks at the last list, not at a count.
        val pill = ThreadFilter.UNREAD to "hello"
        waitUntil("pill") { lists.opened.lastOrNull()?.let { (it.filter to it.text) == pill } == true }
        val opened = lists.opened.size
        // No second list of the same query later: the wait bounds a window in which nothing may happen.
        Thread.sleep(500)
        assertEquals(opened, lists.opened.size)
        assertEquals(1, lists.opened.count { (it.filter to it.text) == pill })
        s.close()
    }

    @Test
    fun theNextPageIsAskedForAtTheEndOneAtATimeAndAFailedOneWaitsForRetry() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        val list = lists.opened[0]
        val answer = CompletableDeferred<Boolean>()
        list.moreAnswer = { answer.await() }
        list.observer.onThreads(snapshot(ThreadFilter.ALL, listRow("t1"), version = 2u, more = true))
        val page = s.state.await("page") { it.list?.version == 2uL }
        assertFalse(ThreadListRules.wantsMore(page, atEnd = false))
        assertTrue(ThreadListRules.wantsMore(page, atEnd = true))
        s.loadMore()
        s.loadMore()
        val paging = s.state.await("paging") { it.paging }
        assertEquals(ListFooter.LOADING, ThreadListRules.footer(paging))
        assertFalse(ThreadListRules.wantsMore(paging, atEnd = true))
        // The page is asked for in a coroutine of its own: it is waited for, not expected at once.
        waitUntil("asked") { list.calls.isNotEmpty() }
        // The page failed: the list says so, and only "Retry" asks again.
        val failed = ErrorInfo(ErrorKind.Network, null)
        list.observer.onThreads(snapshot(ThreadFilter.ALL, listRow("t1"), version = 3u, more = true, error = failed))
        answer.completeExceptionally(FfiException.Network("down"))
        val shown = s.state.await("error") { !it.paging && it.list?.error != null }
        // The second call asked for nothing.
        assertEquals(listOf("more"), list.calls.toList())
        assertEquals(ListFooter.ERROR, ThreadListRules.footer(shown))
        assertFalse(ThreadListRules.wantsMore(shown, atEnd = true))
        assertTrue(posted.isEmpty())
        list.moreAnswer = { true }
        s.loadMore()
        waitUntil("retried") { list.calls.count { it == "more" } == 2 }
        list.observer.onThreads(snapshot(ThreadFilter.ALL, listRow("t1"), listRow("t2"), version = 4u, more = false))
        val done = s.state.await("done") { it.list?.version == 4uL && !it.paging }
        assertFalse(ThreadListRules.wantsMore(done, atEnd = true))
        s.close()
    }

    @Test
    fun aRefusedOpenShowsItsSentenceWithRetryAndALostRoomLeaves() = runBlocking<Unit> {
        lists.refuse = FfiException.Refused(Refusal.THREADS_OFF)
        val s = session()
        val failed = s.state.await("failed") { it.failed != null }
        assertEquals(text("mobile.refusal.threads_off"), failed.failed)
        assertEquals(ListFooter.FAILED, ThreadListRules.footer(failed))
        assertFalse(ThreadListRules.wantsMore(failed, atEnd = true))
        lists.refuse = null
        s.retryOpen()
        waitUntil("opened again") { lists.opened.size == 1 }
        assertNull(s.state.value.failed)
        s.close()
        // The room's handle is gone: the screen leaves (the room's own end says why).
        val gone = session(room = { throw FfiException.UnknownRoom() })
        assertEquals(text("mobile.room.closed_gone"), gone.closedWhy.await("left") { it != null })
        gone.close()
    }

    @Test
    fun theFacadeEndingTheListMakesTheScreenLeaveAndCloseDetaches() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        val list = lists.opened[0]
        list.observer.onClosed(RoomClosedReason.SIGNED_OUT)
        assertEquals(text("mobile.room.closed_signed_out"), s.closedWhy.await("closed") { it != null })
        assertTrue(ThreadRules.roomEnds(s.closedWhy.value!!))
        s.close()
        assertTrue(list.detached)
        // Nothing reaches a closed session.
        s.setFilter(ThreadFilter.UNREAD)
        s.type("x")
        s.loadMore()
        s.follow("t1", true)
        Thread.sleep(200)
        assertEquals(1, lists.opened.size)
        assertEquals(listOf("detach"), list.calls.toList())
    }

    @Test
    fun theBellOfARowCallsOnceAtATimeAndSaysAFailureOfTheListShown() = runBlocking<Unit> {
        val s = session()
        waitOpened(s)
        val list = lists.opened[0]
        val answer = CompletableDeferred<Unit>()
        list.followAnswer = { _, _ -> answer.await() }
        val row = listRow("t1", FollowState.NOT_FOLLOWING)
        s.follow("t1", true)
        s.following.await("busy") { "t1" in it }
        assertEquals(Bell(FollowState.NOT_FOLLOWING, busy = true), ThreadListRules.bell(row, s.following.value))
        s.follow("t1", true)
        answer.complete(Unit)
        s.following.await("done") { it.isEmpty() }
        assertEquals(listOf("follow:t1|true"), list.calls.toList())
        assertTrue(posted.isEmpty())
        // A failure is said, the bell keeps what the snapshot says.
        for ((e, sentence) in listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "room_panel.thread_follow_failed",
            FfiException.NotConnected() to "room_panel.thread_follow_failed",
            FfiException.Network("cut") to "mobile.action.maybe_done",
            IllegalStateException("x") to "mobile.action.maybe_done",
        )) {
            posted.clear()
            list.followAnswer = { _, _ -> throw e }
            s.follow("t1", false)
            waitUntil("said") { posted.size == 1 }
            assertEquals(text(sentence), posted[0])
            s.following.await("done") { it.isEmpty() }
        }
        // A failure of a list the user already left is not.
        val slow = CompletableDeferred<Unit>()
        list.followAnswer = { _, _ -> slow.await() }
        s.follow("t2", true)
        s.following.await("busy t2") { "t2" in it }
        s.setFilter(ThreadFilter.UNREAD)
        slow.completeExceptionally(FfiException.UnknownRoom())
        s.following.await("t2 done") { "t2" !in it }
        assertEquals(1, posted.size)
        s.close()
    }

    @Test
    fun theScrollIsKeptForTheSameListOnly() {
        val s = session()
        s.keepScroll(s.state.value.generation, 12, 40)
        assertEquals(ListScroll(s.state.value.generation, 12, 40), s.scrollFor(s.state.value.generation))
        assertEquals(ListScroll(s.state.value.generation + 1, 0, 0), s.scrollFor(s.state.value.generation + 1))
        s.close()
    }

    // Rows and texts

    @Test
    fun aRowShowsTwoFacesAndTheOthersOrTheCount() {
        val p = (1..3).map { Participant("u$it", "https://chat.example.com/avatar/u$it") }
        val many = ThreadListRules.followers(listRow("t", followers = p.take(2), count = 7u))
        assertEquals(p.take(2), many.faces)
        assertEquals("+5", many.more)
        assertEquals(text("room_panel.followers", "count" to 7L), many.count)
        val two = ThreadListRules.followers(listRow("t", followers = p.take(2)))
        assertNull(two.more)
        // No face kept (a long id): the count in words.
        val noFaces = ThreadListRules.followers(listRow("t", count = 4u))
        assertTrue(noFaces.faces.isEmpty())
        assertNull(noFaces.more)
        assertEquals(text("room_panel.followers", "count" to 4L), noFaces.count)
        assertNull(ThreadListRules.followers(listRow("t")).count)
        assertEquals(Bell(FollowState.UNKNOWN, busy = false), ThreadListRules.bell(listRow("t", FollowState.UNKNOWN), emptySet()))
        assertEquals(listOf(true, false), ThreadListRules.bell(listRow("t", FollowState.UNKNOWN), emptySet()).choices)
    }

    @Test
    fun theListTexts() {
        assertEquals(text("room_panel.all"), ThreadListRules.filterLabel(ThreadFilter.ALL))
        assertEquals(text("room_panel.following"), ThreadListRules.filterLabel(ThreadFilter.FOLLOWING))
        assertEquals(text("room_panel.unread"), ThreadListRules.filterLabel(ThreadFilter.UNREAD))
        assertEquals(text("room_panel.replies", "count" to "3"), ThreadListRules.replies(3u))
        assertEquals(text("room_panel.last_reply", "time" to "10:15"), ThreadListRules.lastReply("10:15"))
        assertEquals(text("mobile.thread_list.failed"), ThreadListRules.failed())
        assertEquals(text("mobile.room.closed_gone"), ThreadListRules.closedText(RoomClosedReason.GONE))
    }

    // Navigation

    private val room = OpenRoom("a", "R")

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("a", "b"), AccountPhase.SignedIn, false)

    @Test
    fun roomThenListThenThreadAndBackTheSameWay() {
        val inRoom = NavState(selected = "a", room = room)
        val list = ScreenRules.openThreadList(inRoom, key)
        assertEquals(Screen.ThreadList("a", "R"), decide(list))
        // A thread opened from the list covers it; the list stays (its session lives on).
        val thread = OpenThread("a", "R", "t1")
        val over = ScreenRules.openThread(list, thread, fromList = true)
        assertEquals(Screen.Thread("a", "R", "t1"), decide(over))
        assertEquals(key, ScreenRules.threadList(over))
        val back = ScreenRules.back(over, decide(over))!!
        assertEquals(list, back)
        assertEquals(inRoom, ScreenRules.back(back, decide(back)))
        // A thread opened from the room returns to the room.
        val fromRoom = ScreenRules.openThread(inRoom, thread, fromList = false)
        assertEquals(inRoom, ScreenRules.back(fromRoom, decide(fromRoom)))
        // A list of another room is not opened over this one.
        assertEquals(inRoom, ScreenRules.openThreadList(inRoom, OpenThreadList("a", "X")))
        // Back from the room closes all.
        assertEquals(NavState(selected = "a"), ScreenRules.back(over, Screen.Room("a", "R")))
    }

    @Test
    fun anotherRoomAnAccountSwitchAndASignOutCloseTheList() {
        val over = NavState(selected = "a", room = room, threadList = key, thread = OpenThread("a", "R", "t1"))
        // Another room: the list and its thread go with the room.
        val other = ScreenRules.normal(over.copy(room = OpenRoom("a", "X")))
        assertNull(other.threadList)
        assertNull(other.thread)
        // A sign-out takes the room away.
        assertNull(ScreenRules.normal(over.copy(room = null)).threadList)
        // Another workspace: its own screens show, and its home has no list.
        assertEquals(Screen.Home("b"), decide(over.copy(selected = "b")))
    }

    @Test
    fun theListComesBackWithItsQueryAfterAProcessDeath() {
        val nav = NavState(selected = "a", room = room, threadList = key, thread = OpenThread("a", "R", "t1"))
        val saved = SavedNav.of(nav, ThreadQuery(ThreadFilter.FOLLOWING, "bug"))
        assertEquals(ThreadQuery(ThreadFilter.FOLLOWING, "bug"), saved.listQuery)
        val restored = saved.applyTo(NavState())
        assertEquals(key, restored.threadList)
        assertEquals(Screen.Thread("a", "R", "t1"), decide(restored))
        assertEquals(Screen.ThreadList("a", "R"), decide(ScreenRules.back(restored, decide(restored))!!))
        // No list: no query saved.
        assertNull(SavedNav.of(nav.copy(threadList = null), ThreadQuery()).listQuery)
        // A list saved for a room that is not restored is dropped.
        assertNull(SavedNav("b", room, null, threadList = key).applyTo(NavState()).threadList)
    }
}
