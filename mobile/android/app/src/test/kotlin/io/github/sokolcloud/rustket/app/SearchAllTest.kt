package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.MessageSearchObserver
import io.github.sokolcloud.rustket.ffi.MessageSearchSnapshot
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.SearchClosedReason
import io.github.sokolcloud.rustket.ffi.SearchGroup
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPhase
import io.github.sokolcloud.rustket.ffi.SearchStop
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** A snapshot of the search of every room, as the facade publishes it. */
fun allSnap(
    serial: ULong,
    phase: SearchPhase = SearchPhase.Searching,
    done: UInt = 0u,
    total: UInt = 0u,
    failed: UInt = 0u,
    encrypted: UInt = 0u,
    skipped: UInt = 0u,
    hits: UInt = 0u,
    groups: List<SearchGroup> = emptyList(),
    more: UInt = 0u,
) = MessageSearchSnapshot(serial, phase, done, total, failed, encrypted, skipped, hits, groups, more)

/** Room [rid]'s group with its first [shown] hits ("rid-0", …) of [count]. */
fun allGroup(rid: String, shown: Int = 1, count: UInt = shown.toUInt(), cut: Boolean = false, prefix: String = rid) =
    SearchGroup(rid, "Room $rid", RoomKind.Channel, "", (0 until shown).map { hit("$prefix-$it") }, count, cut)

/**
 * The facade's search of every room: `set_query` answers the next serial once its first snapshot
 * is published (`snapshot()` answers it; the observer gets it only when [deliverOnQuery]), a
 * refusal by [refuse], a call held by its text's gate.
 */
class FakeAllRooms : AllRoomsHandle {
    val queries = CopyOnWriteArrayList<String>()
    val answered = CopyOnWriteArrayList<String>()
    val hitCalls = CopyOnWriteArrayList<Pair<String, ULong>>()
    val detached = AtomicInteger()
    val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val serials = AtomicLong(0)

    @Volatile var observer: MessageSearchObserver? = null

    @Volatile var published: MessageSearchSnapshot = allSnap(0u, SearchPhase.Idle)

    @Volatile var refuse: (String) -> Exception? = { null }

    @Volatile var deliverOnQuery = false

    /** What `room_hits` answers. */
    @Volatile var hitsAnswer: (String, ULong) -> List<SearchHit> = { rid, _ -> (0 until 8).map { hit("$rid-all-$it") } }

    override suspend fun setQuery(text: String): ULong {
        queries += text
        try {
            gates[text]?.await()
            refuse(text)?.let { throw it }
            val s = serials.incrementAndGet().toULong()
            published = allSnap(s, if (text.isBlank()) SearchPhase.Idle else SearchPhase.Searching)
            if (deliverOnQuery) observer?.onSearch(published)
            return s
        } finally {
            answered += text
        }
    }

    /** Runs inside `snapshot()` after it read what it answers (a publish that overtakes the read). */
    @Volatile var onSnapshot: (() -> Unit)? = null

    override fun snapshot(): MessageSearchSnapshot {
        val s = published
        onSnapshot?.invoke()
        return s
    }

    override fun roomHits(rid: String, serial: ULong): List<SearchHit> {
        hitCalls += rid to serial
        return hitsAnswer(rid, serial)
    }

    override fun detach() {
        detached.incrementAndGet()
    }

    /** Publishes [s] as the facade does: `snapshot()` answers it, then the observer gets it. */
    fun publish(s: MessageSearchSnapshot) {
        published = s
        observer!!.onSearch(s)
    }

    fun gate(text: String): CompletableDeferred<Unit> = CompletableDeferred<Unit>().also { gates[text] = it }
}

/**
 * The search of every room: the pause and the keyboard's action, a blank field, which snapshot is
 * shown, the old results dimmed, expanding and folding, `NotConnected` asked again once, a text
 * too long, the handle's open and end, what starts a search (and what does not), the restore.
 */
class SearchAllTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val fake = FakeAllRooms()
    private val opens = AtomicInteger()
    private val logs = CopyOnWriteArrayList<String>()

    @Volatile private var openError: Exception? = null

    @Volatile private var now = 1_000L

    /** The pauses asked of the model, each released by the test ([release]). */
    private val pauses = CopyOnWriteArrayList<Long>()
    private val releases = Channel<Unit>(Channel.UNLIMITED)

    @After
    fun stop() = scope.cancel()

    private fun model(start: String = "", heldPause: Boolean = false, observers: MutableList<MessageSearchObserver>? = null): SearchAll {
        val job = SupervisorJob(scope.coroutineContext[Job])
        return SearchAll(
            "s",
            CoroutineScope(scope.coroutineContext + job),
            open = { obs ->
                opens.incrementAndGet()
                openError?.let { throw it }
                observers?.add(obs)
                fake.observer = obs
                fake
            },
            log = { logs += it },
            start = start,
            pause = { ms ->
                pauses += ms
                if (heldPause) withTimeout(10_000) { releases.receive() }
            },
            clock = { now },
        )
    }

    /** A model shown with its handle open. */
    private fun shownModel(heldPause: Boolean = false): SearchAll {
        val m = model(heldPause = heldPause)
        m.shown()
        waitUntil("the handle open") { fake.observer != null && !m.state.value.opening }
        return m
    }

    /**
     * [m] (its pause not held: the text is asked as it is typed; a search action after it could
     * race a quick refusal and rightly ask again) shows [text]'s first snapshot, then [then].
     */
    private suspend fun searched(m: SearchAll, text: String, then: (ULong) -> MessageSearchSnapshot): ULong {
        m.type(text)
        val st = m.state.await("$text's first snapshot") { it.shown?.serial != null && !it.asking && fake.answered.contains(text) }
        val serial = st.shown!!.serial
        fake.publish(then(serial))
        m.state.await("$text's results") { it.shown === fake.published }
        return serial
    }

    @Test
    fun aTextIsAskedAfterThePauseAndAtOnceOnTheSearchAction() = runBlocking<Unit> {
        val m = shownModel(heldPause = true)
        m.type("foo")
        waitUntil("the pause started") { pauses.isNotEmpty() }
        assertEquals("the screen's pause", SearchAllRules.PAUSE_MS, pauses[0])
        // A window in which nothing may be asked: the pause has not ended.
        Thread.sleep(50)
        assertTrue(fake.queries.isEmpty())
        releases.send(Unit)
        waitUntil("foo asked") { fake.queries == listOf("foo") }
        m.state.await("foo shown") { it.shown != null && !it.asking }
        // The keyboard's action asks a text waiting for its pause at once (the pause never ends).
        m.type("bar")
        waitUntil("bar's pause") { pauses.size == 2 }
        m.submit()
        waitUntil("bar asked") { fake.queries == listOf("foo", "bar") }
        m.state.await("bar shown") { it.query == "bar" && !it.asking }
        // A pause of a text already asked does nothing when it ends.
        releases.send(Unit)
        Thread.sleep(50)
        assertEquals(listOf("foo", "bar"), fake.queries.toList())
        // The keyboard's action on a search that runs leaves it alone.
        m.submit()
        Thread.sleep(50)
        assertEquals(listOf("foo", "bar"), fake.queries.toList())
    }

    @Test
    fun aBlankFieldClearsTheScreenAtOnceAndEndsTheSearch() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, done = 1u, total = 3u, hits = 1u, groups = listOf(allGroup("A"))) }
        assertTrue(m.state.value.items.isNotEmpty())
        // The blank text's call is held: what shows comes from the field alone.
        val blank = fake.gate("")
        m.type("   ")
        // At once: nothing of foo's stays on screen.
        val s = m.state.value
        assertNull(s.shown)
        assertTrue(s.items.isEmpty())
        assertFalse(s.asking)
        assertEquals(SearchAllBody.HINT, SearchAllRules.body(s))
        // The running search ends (a blank text asks the server nothing).
        waitUntil("the blank text sent") { fake.queries.lastOrNull() == "" }
        // A late snapshot of foo's search is not shown.
        fake.observer!!.onSearch(allSnap(1u, groups = listOf(allGroup("B"))))
        Thread.sleep(50)
        assertTrue(m.state.value.items.isEmpty())
        // The blank query's answer: `Idle`, still nothing but the hint.
        blank.complete(Unit)
        val idle = m.state.await("idle") { it.shown?.phase == SearchPhase.Idle }
        assertTrue(idle.items.isEmpty())
        assertEquals(SearchAllBody.HINT, SearchAllRules.body(idle))
        assertEquals(SearchAllStatus(), SearchAllRules.status(idle))
    }

    @Test
    fun onlyTheNewestSerialIsShownAndTheOldResultsStayDimmedMeanwhile() = runBlocking<Unit> {
        val m = shownModel(heldPause = true)
        m.type("foo")
        m.submit()
        m.state.await("foo shown") { it.shown != null && !it.asking }
        fake.publish(allSnap(1u, done = 1u, total = 4u, hits = 1u, groups = listOf(allGroup("A"))))
        m.state.await("foo's group") { it.items.isNotEmpty() }
        val fooItems = m.state.value.items
        // A newer text: foo's results stay, dimmed, and take no more snapshots.
        m.type("bar")
        assertTrue(m.state.value.asking)
        assertSame(fooItems, m.state.value.items)
        assertTrue(SearchAllRules.dimmed(m.state.value))
        fake.publish(allSnap(1u, done = 2u, total = 4u, hits = 2u, groups = listOf(allGroup("A"), allGroup("C"))))
        Thread.sleep(50)
        assertSame("an older serial's snapshot is not shown", fooItems, m.state.value.items)
        // Bar's call answers late; its first snapshot comes to the observer before the serial is known.
        val gate = fake.gate("bar")
        fake.deliverOnQuery = true
        releases.send(Unit)
        waitUntil("bar asked") { "bar" in fake.queries }
        assertSame(fooItems, m.state.value.items)
        gate.complete(Unit)
        // Read with `snapshot()` once the serial is known.
        val st = m.state.await("bar shown") { it.shown?.serial == 2uL }
        assertFalse(st.asking)
        // Bar has nothing to show yet: foo's lines stay, dimmed.
        assertSame(fooItems, st.items)
        assertTrue(SearchAllRules.dimmed(st))
        assertEquals("foo", st.query)
        // Only serial 2 from now on.
        fake.observer!!.onSearch(allSnap(1u, groups = listOf(allGroup("Z"))))
        fake.publish(allSnap(2u, hits = 1u, groups = listOf(allGroup("B"))))
        val b = m.state.await("bar's group") { s -> s.items.any { it.key == "g:B" } }
        assertTrue(b.items.none { it.key == "g:Z" || it.key == "g:A" })
        assertFalse(SearchAllRules.dimmed(b))
        assertEquals("bar", b.query)
    }

    @Test
    fun expandFoldAndAskAgainOnlyWhenTheCountChanged() = runBlocking<Unit> {
        val m = shownModel()
        val serial = searched(m, "foo") { allSnap(it, hits = 9u, groups = listOf(allGroup("A", shown = 5, count = 8u), allGroup("B"))) }
        val toggle = m.state.value.items.filterIsInstance<AllItem.Toggle>().single()
        assertEquals(AllItem.Toggle("A", 8u, false, "Room A"), toggle)
        // B has one hit: no toggle.
        m.expand("A")
        waitUntil("A's hits asked") { fake.hitCalls.size == 1 }
        assertEquals("A" to serial, fake.hitCalls[0])
        m.state.await("A listed whole") { s -> s.items.count { it is AllItem.Hit && it.rid == "A" } == 8 }
        assertEquals(AllItem.Toggle("A", 8u, true, "Room A"), m.state.value.items.filterIsInstance<AllItem.Toggle>().single())
        // A new snapshot with the same count: not asked again, still whole.
        fake.publish(allSnap(serial, hits = 10u, groups = listOf(allGroup("A", shown = 5, count = 8u), allGroup("B"), allGroup("C"))))
        m.state.await("C") { s -> s.items.any { it.key == "g:C" } }
        assertEquals(8, m.state.value.items.count { it is AllItem.Hit && it.rid == "A" })
        Thread.sleep(50)
        assertEquals(1, fake.hitCalls.size)
        // A changed count: asked again.
        fake.hitsAnswer = { rid, _ -> (0 until 9).map { hit("$rid-all-$it") } }
        fake.publish(allSnap(serial, hits = 11u, groups = listOf(allGroup("A", shown = 5, count = 9u), allGroup("B"), allGroup("C"))))
        waitUntil("A asked again") { fake.hitCalls.size == 2 }
        m.state.await("A's nine") { s -> s.items.count { it is AllItem.Hit && it.rid == "A" } == 9 }
        // Fold: the five again.
        m.fold("A")
        val folded = m.state.value
        assertEquals(5, folded.items.count { it is AllItem.Hit && it.rid == "A" })
        assertEquals(AllItem.Toggle("A", 9u, false, "Room A"), folded.items.filterIsInstance<AllItem.Toggle>().single())
        // An empty answer (a newer snapshot is coming): the five stay, asked again with the next one.
        fake.hitsAnswer = { _, _ -> emptyList() }
        m.expand("A")
        waitUntil("asked") { fake.hitCalls.size == 3 }
        Thread.sleep(50)
        assertEquals(5, m.state.value.items.count { it is AllItem.Hit && it.rid == "A" })
        fake.hitsAnswer = { rid, _ -> (0 until 9).map { hit("$rid-all-$it") } }
        fake.publish(allSnap(serial, hits = 11u, groups = listOf(allGroup("A", shown = 5, count = 9u), allGroup("B"), allGroup("C", shown = 1))))
        waitUntil("asked with the next snapshot") { fake.hitCalls.size == 4 }
        m.state.await("whole again") { s -> s.items.count { it is AllItem.Hit && it.rid == "A" } == 9 }
        // A new query starts folded.
        searched(m, "bar") { allSnap(it, hits = 6u, groups = listOf(allGroup("A", shown = 5, count = 6u))) }
        assertTrue(m.state.value.expanded.isEmpty())
        assertEquals(5, m.state.value.items.count { it is AllItem.Hit })
    }

    @Test
    fun notConnectedIsAskedAgainOnceTheAccountIsOnlineAndOnlyOnce() = runBlocking<Unit> {
        val m = shownModel()
        m.connection(false, text("connection.offline"))
        fake.refuse = { FfiException.NotConnected() }
        m.type("foo")
        m.state.await("offline") { it.problem == SearchAllProblem.Offline(true) }
        assertEquals(1, fake.queries.size)
        assertEquals(listOf(text("mobile.search_all.offline")), SearchAllRules.status(m.state.value).lines)
        // Online: asked again, once; refused again.
        m.connection(true, null)
        waitUntil("asked again") { fake.answered.size == 2 }
        m.state.await("offline, for the user now") { it.problem == SearchAllProblem.Offline(false) }
        assertEquals(listOf(text("mobile.search_all.offline_manual")), SearchAllRules.status(m.state.value).lines)
        // Neither another return online nor a later one asks it again.
        m.connection(false, text("connection.offline"))
        m.connection(true, null)
        m.connection(false, text("connection.offline"))
        m.connection(true, null)
        Thread.sleep(50)
        assertEquals(listOf("foo", "foo"), fake.queries.toList())
        // "Search again" is the user's.
        fake.refuse = { null }
        m.searchAgain()
        m.state.await("foo shown") { it.shown != null && it.problem == null }
        assertEquals(3, fake.queries.size)
        // Online again with nothing refused: nothing asked.
        m.connection(false, text("connection.offline"))
        m.connection(true, null)
        Thread.sleep(50)
        assertEquals(3, fake.queries.size)
    }

    @Test
    fun aTextTooLongIsNotAskedAndSaysSo() = runBlocking<Unit> {
        val m = shownModel()
        fake.refuse = { FfiException.InvalidArgument("too long") }
        m.type("foo")
        m.state.await("too long") { it.problem == SearchAllProblem.TooLong }
        assertEquals(listOf(text("mobile.search_all.too_long")), SearchAllRules.status(m.state.value).lines)
        assertEquals(StatusAction.NONE, SearchAllRules.status(m.state.value).action)
        // Nothing asked again by itself.
        m.connection(true, null)
        Thread.sleep(50)
        assertEquals(listOf("foo"), fake.queries.toList())
        // The field takes no more than the facade does: a longer paste is cut.
        val long = "x".repeat(SearchAllRules.MAX_TEXT + 10)
        m.type(long)
        assertEquals(SearchAllRules.MAX_TEXT, m.state.value.text.length)
    }

    @Test
    fun signedOutLeavesTheScreenAndNothingIsShownAfterIt() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, groups = listOf(allGroup("A"))) }
        val shown = m.state.value.items
        fake.observer!!.onClosed(SearchClosedReason.SIGNED_OUT)
        m.left.await("left") { it }
        waitUntil("detached") { fake.detached.get() == 1 }
        fake.observer!!.onSearch(allSnap(1u, groups = listOf(allGroup("B"))))
        Thread.sleep(50)
        assertSame(shown, m.state.value.items)
    }

    @Test
    fun replacedDropsTheHandleAndANewOneOpensWhenTheScreenIsNextShown() = runBlocking<Unit> {
        val observers = CopyOnWriteArrayList<MessageSearchObserver>()
        val m = model(observers = observers)
        m.shown()
        waitUntil("open") { observers.size == 1 && !m.state.value.opening }
        searched(m, "foo") { allSnap(it, groups = listOf(allGroup("A"))) }
        val old = observers[0]
        old.onClosed(SearchClosedReason.REPLACED)
        waitUntil("detached") { fake.detached.get() == 1 }
        assertFalse(m.left.value)
        // Nothing said; the old observer is not heard any more.
        assertNull(m.state.value.problem)
        old.onSearch(allSnap(1u, groups = listOf(allGroup("B"))))
        Thread.sleep(50)
        assertTrue(m.state.value.items.none { it.key == "g:B" })
        assertEquals(1, opens.get())
        // Shown again: a new handle, nothing asked.
        m.shown()
        waitUntil("reopened") { observers.size == 2 && !m.state.value.opening }
        assertEquals(listOf("foo"), fake.queries.toList())
        old.onSearch(allSnap(1u, groups = listOf(allGroup("B"))))
        Thread.sleep(50)
        assertTrue(m.state.value.items.none { it.key == "g:B" })
    }

    @Test
    fun theHandleOpensOnceWhenShownAndIsDetachedOnceAtTheEnd() = runBlocking<Unit> {
        val m = model()
        // Not before the screen is shown.
        Thread.sleep(50)
        assertEquals(0, opens.get())
        m.shown()
        waitUntil("open") { !m.state.value.opening && fake.observer != null }
        // A rotation, Back from a room: the screen is shown again; nothing new opens, nothing is asked.
        m.shown()
        m.shown()
        Thread.sleep(50)
        assertEquals(1, opens.get())
        assertTrue(fake.queries.isEmpty())
        m.close()
        m.close()
        assertEquals(1, fake.detached.get())
        // Nothing after the end.
        m.shown()
        m.type("foo")
        m.submit()
        Thread.sleep(50)
        assertEquals(1, opens.get())
        assertTrue(fake.queries.isEmpty())
    }

    @Test
    fun noSearchStartsOnAReturnToTheScreenOrFromTheBackground() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, SearchPhase.Stopped(SearchStop.NOT_CONNECTED), done = 2u, total = 5u, hits = 1u, groups = listOf(allGroup("A"))) }
        assertEquals(1, fake.queries.size)
        // Back from a room, a rotation: shown again.
        m.shown()
        // The app came back from the background: online again.
        m.connection(false, text("connection.offline"))
        m.connection(true, null)
        Thread.sleep(50)
        assertEquals(1, fake.queries.size)
        // The results found so far stay; "Search again" is offered.
        val status = SearchAllRules.status(m.state.value)
        assertEquals(StatusAction.SEARCH_AGAIN, status.action)
        assertTrue(m.state.value.items.isNotEmpty())
        m.searchAgain()
        waitUntil("asked again") { fake.queries.size == 2 }
    }

    @Test
    fun aRestoredTextIsAskedOnceWhenTheScreenIsShown() = runBlocking<Unit> {
        val m = model(start = "foo")
        assertEquals("foo", m.state.value.text)
        // A restored (or handed over) text never takes the focus.
        assertFalse(m.takeFocus())
        Thread.sleep(50)
        assertTrue(fake.queries.isEmpty())
        m.shown()
        m.state.await("foo shown") { it.shown != null && !it.asking }
        m.shown()
        Thread.sleep(50)
        assertEquals(listOf("foo"), fake.queries.toList())
        // An empty one takes it, once.
        val e = model()
        assertTrue(e.takeFocus())
        assertFalse(e.takeFocus())
    }

    @Test
    fun aFailedOpenSaysWhyWithRetryAndAsksTheTextOnceOpen() = runBlocking<Unit> {
        openError = FfiException.NotSignedIn()
        val m = model(start = "foo")
        m.shown()
        val st = m.state.await("failed") { it.problem is SearchAllProblem.OpenFailed }
        assertEquals(StatusAction.RETRY, SearchAllRules.status(st).action)
        // Shown again: no second open by itself.
        m.shown()
        Thread.sleep(50)
        assertEquals(1, opens.get())
        openError = null
        m.retryOpen()
        m.state.await("foo shown") { it.shown != null && it.problem == null && !it.asking }
        assertEquals(2, opens.get())
        assertEquals(listOf("foo"), fake.queries.toList())
    }

    @Test
    fun theProgressSentenceChangesAtMostEveryFewSecondsWhileASearchRuns() = runBlocking<Unit> {
        val m = shownModel(heldPause = true)
        m.type("foo")
        m.submit()
        val serial = m.state.await("foo") { it.shown != null && !it.asking }.shown!!.serial
        fake.publish(allSnap(serial, done = 1u, total = 50u))
        m.state.await("1 of 50") { it.progress == 1u to 50u }
        assertEquals(text("search.progress", "done" to 1L, "total" to 50L), SearchAllRules.status(m.state.value).lines[0])
        assertNull(SearchAllRules.status(m.state.value).spoken)
        // Within the wait: the bar moves, the sentence does not.
        now += 1_000
        fake.publish(allSnap(serial, done = 2u, total = 50u))
        m.state.await("2 published") { it.shown?.roomsDone == 2u }
        assertEquals(1u to 50u, m.state.value.progress)
        // The screen shows the current numbers; a screen reader is told the ones last announced.
        val within = SearchAllRules.status(m.state.value)
        assertEquals(2f / 50f, within.fraction)
        assertEquals(text("search.progress", "done" to 2L, "total" to 50L), within.lines[0])
        assertEquals(text("search.progress", "done" to 1L, "total" to 50L), within.spoken)
        // Its wait over, the sentence takes the newest counts.
        // (The typing pause before it may or may not have started: the keyboard's action ended it.)
        waitUntil("the flush waits for the rest of its interval") { SearchAllRules.PROGRESS_EVERY_MS - 1_000 in pauses }
        now += 4_000
        releases.send(Unit)
        m.state.await("2 of 50") { it.progress == 2u to 50u }
        assertNull(SearchAllRules.status(m.state.value).spoken)
        // A new phase shows at once.
        now += 10
        fake.publish(allSnap(serial, SearchPhase.Waiting, done = 3u, total = 50u))
        m.state.await("waiting") { it.shown?.phase == SearchPhase.Waiting }
        assertEquals(text("mobile.search_all.waiting"), SearchAllRules.status(m.state.value).lines[0])
        fake.publish(allSnap(serial, SearchPhase.Done, done = 50u, total = 50u, hits = 3u))
        m.state.await("done") { it.shown?.phase == SearchPhase.Done }
        assertEquals(text("mobile.search_all.found", "count" to 3L), SearchAllRules.status(m.state.value).lines[0])
    }

    @Test
    fun anObserverCallAfterTheEndIsIgnoredAndThrowsNothing() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, groups = listOf(allGroup("A"))) }
        val obs = fake.observer!!
        val items = m.state.value.items
        m.close()
        obs.onSearch(allSnap(1u, groups = listOf(allGroup("B"))))
        obs.onClosed(SearchClosedReason.SIGNED_OUT)
        assertSame(items, m.state.value.items)
        assertFalse(m.left.value)
        assertEquals(1, fake.detached.get())
    }

    @Test
    fun aNewWordKeepsTheOldLinesDimmedUntilItHasAGroupOrEnds() = runBlocking<Unit> {
        val m = shownModel()
        val foo = searched(m, "foo") { allSnap(it, SearchPhase.Done, done = 3u, total = 3u, hits = 7u, groups = listOf(allGroup("A", shown = 5, count = 7u, cut = true))) }
        val fooItems = m.state.value.items
        m.type("bar")
        // Bar's call answered with its first snapshot: searching, no group yet. Foo's lines stay, dimmed.
        val first = m.state.await("bar's first snapshot") { it.shown?.serial == foo + 1u && !it.asking }
        assertSame(fooItems, first.items)
        assertTrue(first.stale)
        assertTrue(SearchAllRules.dimmed(first))
        assertEquals(SearchAllBody.LIST, SearchAllRules.body(first))
        // The status is bar's, and says that the lines are not.
        assertEquals(listOf(text("mobile.search_all.searching"), text("mobile.search_all.previous")), SearchAllRules.status(first).lines)
        // Offline the run stays at zero rooms: the lines stay.
        fake.publish(allSnap(foo + 1u, done = 0u, total = 26u))
        val zero = m.state.await("0 of 26") { it.shown?.roomsTotal == 26u }
        assertSame(fooItems, zero.items)
        assertTrue(SearchAllRules.dimmed(zero))
        assertEquals(text("search.progress", "done" to 0L, "total" to 26L), SearchAllRules.status(zero).lines[0])
        // "More in this room" of a stale line searches the room for the lines' own text; "Show all" asks nothing.
        assertEquals("foo", zero.query)
        assertEquals("bar", zero.text)
        m.expand("A")
        Thread.sleep(50)
        assertTrue(fake.hitCalls.isEmpty())
        assertTrue(m.state.value.expanded.isEmpty())
        // Bar's first group replaces them.
        fake.publish(allSnap(foo + 1u, done = 1u, total = 26u, hits = 1u, groups = listOf(allGroup("B"))))
        val b = m.state.await("bar's group") { s -> s.items.any { it.key == "g:B" } }
        assertEquals(listOf("g:B", "h:B:B-0"), b.items.map { it.key })
        assertFalse(b.stale)
        assertFalse(SearchAllRules.dimmed(b))
        assertEquals("bar", b.query)
        // A word that ends without a group: the lines stay dimmed until its end clears them.
        m.type("baz")
        val third = m.state.await("baz's first snapshot") { it.shown?.serial == foo + 2u && !it.asking }
        assertSame(b.items, third.items)
        assertTrue(SearchAllRules.dimmed(third))
        fake.publish(allSnap(foo + 2u, SearchPhase.Done, done = 26u, total = 26u))
        val end = m.state.await("baz ended") { it.shown?.phase == SearchPhase.Done && it.shown?.serial == foo + 2u }
        assertTrue(end.items.isEmpty())
        assertFalse(end.stale)
        assertEquals(SearchAllBody.NOTHING, SearchAllRules.body(end))
    }

    @Test
    fun theReadAfterTheAnswerNeverReplacesANewerSnapshot() = runBlocking<Unit> {
        val m = shownModel()
        // The run ends (published to the observer) between the read of `snapshot()` and its use.
        fake.onSnapshot = {
            fake.onSnapshot = null
            fake.publish(allSnap(fake.published.serial, SearchPhase.Done, done = 3u, total = 3u))
        }
        m.type("foo")
        m.state.await("foo's end") { it.shown?.phase == SearchPhase.Done }
        // A newer word's call waits until foo's call (and its read) is over.
        val gate = fake.gate("bar")
        m.type("bar")
        waitUntil("bar asked") { "bar" in fake.queries }
        assertEquals(SearchPhase.Done, m.state.value.shown?.phase)
        gate.complete(Unit)
    }

    @Test
    fun aRefusedNewWordDimsTheOldLines() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, SearchPhase.Done, done = 1u, total = 1u, hits = 1u, groups = listOf(allGroup("A"))) }
        fake.refuse = { t -> if (t == "bar") FfiException.Server("x") else null }
        m.type("bar")
        val st = m.state.await("refused") { it.problem is SearchAllProblem.Failed }
        assertEquals("foo", st.query)
        assertTrue(st.items.isNotEmpty())
        assertTrue(SearchAllRules.dimmed(st))
    }

    @Test
    fun aSearchTheFacadeReplacedLooksEndedAndAsksNothingUntilTheUserDoes() = runBlocking<Unit> {
        val observers = CopyOnWriteArrayList<MessageSearchObserver>()
        val m = model(observers = observers)
        m.shown()
        waitUntil("open") { observers.size == 1 && !m.state.value.opening }
        searched(m, "foo") { allSnap(it, done = 2u, total = 9u, hits = 6u, groups = listOf(allGroup("A", shown = 5, count = 6u))) }
        observers[0].onClosed(SearchClosedReason.REPLACED)
        waitUntil("detached") { fake.detached.get() == 1 }
        val status = SearchAllRules.status(m.state.value)
        assertFalse(status.searching)
        assertEquals(StatusAction.SEARCH_AGAIN, status.action)
        assertEquals(listOf(text("mobile.search_all.found", "count" to 6L), text("mobile.search_all.not_searched", "count" to 7L)), status.lines)
        // Shown again (Back from a room): a new handle, nothing asked.
        m.shown()
        waitUntil("reopened") { observers.size == 2 && !m.state.value.opening }
        // "Show all" asks nothing: its serial was the ended search's.
        m.expand("A")
        Thread.sleep(50)
        assertTrue(fake.hitCalls.isEmpty())
        assertEquals(listOf("foo"), fake.queries.toList())
        // The search action is not taken for a running search: the text asked anew.
        m.submit()
        waitUntil("asked again") { fake.queries.size == 2 }
    }

    @Test
    fun aHandleTheFacadeEndedIsDetachedEvenWhenTheScopeEndsFirst() = runBlocking<Unit> {
        val exec = Executors.newSingleThreadExecutor()
        try {
            val m = SearchAll(
                "s",
                CoroutineScope(SupervisorJob() + exec.asCoroutineDispatcher()),
                open = { obs ->
                    fake.observer = obs
                    fake
                },
                log = {},
            )
            m.shown()
            waitUntil("open") { fake.observer != null && !m.state.value.opening }
            // The model's dispatcher is busy: a task launched now cannot start before the scope ends.
            val busy = CountDownLatch(1)
            exec.execute { busy.await(10, TimeUnit.SECONDS) }
            fake.observer!!.onClosed(SearchClosedReason.SIGNED_OUT)
            m.close()
            busy.countDown()
            waitUntil("detached") { fake.detached.get() == 1 }
            Thread.sleep(50)
            assertEquals(1, fake.detached.get())
        } finally {
            exec.shutdown()
        }
    }

    @Test
    fun anAnswerForASerialNoLongerShownIsDropped() = runBlocking<Unit> {
        val m = shownModel()
        val first = AtomicLong(-1)
        val release = CountDownLatch(1)
        val oldAnswered = AtomicBoolean()
        fake.hitsAnswer = { rid, serial ->
            if (serial.toLong() == first.get()) {
                release.await(10, TimeUnit.SECONDS)
                (0 until 8).map { hit("$rid-old-$it") }.also { oldAnswered.set(true) }
            } else {
                (0 until 9).map { hit("$rid-new-$it") }
            }
        }
        first.set(searched(m, "foo") { allSnap(it, hits = 8u, groups = listOf(allGroup("A", shown = 5, count = 8u))) }.toLong())
        m.expand("A")
        waitUntil("foo's A asked") { fake.hitCalls.size == 1 }
        searched(m, "bar") { allSnap(it, hits = 9u, groups = listOf(allGroup("A", shown = 5, count = 9u))) }
        m.expand("A")
        m.state.await("bar's A whole") { s -> s.items.count { it is AllItem.Hit } == 9 }
        // Foo's answer comes late: not shown.
        release.countDown()
        waitUntil("foo's answer") { oldAnswered.get() }
        Thread.sleep(50)
        val hits = m.state.value.items.filterIsInstance<AllItem.Hit>()
        assertEquals(9, hits.size)
        assertTrue(hits.all { "-new-" in it.hit.messageId })
    }

    @Test
    fun aSpaceTypedAfterTheWordAsksNothing() = runBlocking<Unit> {
        val m = shownModel()
        searched(m, "foo") { allSnap(it, groups = listOf(allGroup("A"))) }
        m.type("foo ")
        m.type(" foo ")
        // The same text: no new query (nothing dimmed, nothing asked).
        assertFalse(m.state.value.asking)
        Thread.sleep(50)
        assertEquals(listOf("foo"), fake.queries.toList())
    }

    @Test
    fun aLateSnapshotOfAnOldHandleIsNotShownAfterAReopen() = runBlocking<Unit> {
        val fakes = CopyOnWriteArrayList<FakeAllRooms>()
        val m = SearchAll(
            "s",
            CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job])),
            open = { obs -> FakeAllRooms().also { it.observer = obs; fakes += it } },
            log = {},
            pause = {},
        )
        m.shown()
        waitUntil("open") { fakes.size == 1 && !m.state.value.opening }
        m.type("foo")
        m.state.await("foo") { !it.asking && it.shown === fakes[0].published }
        fakes[0].publish(allSnap(1u, hits = 1u, groups = listOf(allGroup("A"))))
        m.state.await("A") { s -> s.items.any { it.key == "g:A" } }
        val old = fakes[0].observer!!
        old.onClosed(SearchClosedReason.REPLACED)
        m.shown()
        waitUntil("reopened") { fakes.size == 2 && !m.state.value.opening }
        m.type("bar")
        // The new handle's serials start again at 1.
        m.state.await("bar") { !it.asking && it.shown === fakes[1].published && it.shown?.serial == 1uL }
        fakes[1].publish(allSnap(1u, hits = 1u, groups = listOf(allGroup("B"))))
        m.state.await("B") { s -> s.items.any { it.key == "g:B" } }
        old.onSearch(allSnap(1u, hits = 1u, groups = listOf(allGroup("Z"))))
        Thread.sleep(50)
        assertTrue(m.state.value.items.none { it.key == "g:Z" })
    }

    @Test
    fun theLinesOfAHandleThatEndedAreNeverTakenForANewHandlesQuery() = runBlocking<Unit> {
        val fakes = CopyOnWriteArrayList<FakeAllRooms>()
        val m = SearchAll(
            "s",
            CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job])),
            open = { obs -> FakeAllRooms().also { it.observer = obs; fakes += it } },
            log = {},
            pause = {},
        )
        m.shown()
        waitUntil("open") { fakes.size == 1 && !m.state.value.opening }
        // Room B's whole list is held until the handle has ended.
        val releaseB = CountDownLatch(1)
        val bAnswered = AtomicBoolean()
        fakes[0].hitsAnswer = { rid, _ ->
            if (rid == "B") {
                releaseB.await(10, TimeUnit.SECONDS)
                bAnswered.set(true)
            }
            (0 until 8).map { hit("foo-$rid-$it") }
        }
        m.type("foo")
        m.state.await("foo") { !it.asking && it.shown === fakes[0].published }
        val fooGroups = listOf(allGroup("A", shown = 5, count = 8u, cut = true, prefix = "foo-A"), allGroup("B", shown = 5, count = 8u, prefix = "foo-B"))
        fakes[0].publish(allSnap(1u, SearchPhase.Done, hits = 16u, groups = fooGroups))
        m.state.await("A") { s -> s.items.any { it.key == "g:A" } }
        m.expand("A")
        m.state.await("A whole") { s -> s.items.count { it is AllItem.Hit && it.rid == "A" } == 8 }
        m.expand("B")
        waitUntil("B asked") { fakes[0].hitCalls.any { it.first == "B" } }
        val whole = m.state.value
        assertEquals(setOf("A", "B"), whole.expanded)
        // The list stood on A's sixth hit when the screen left (a room opened from a hit).
        m.place = SearchAllPlace(6, 12, "h:A:foo-A-5", 1u)
        fakes[0].observer!!.onClosed(SearchClosedReason.REPLACED)
        // The ended handle's lines keep their items and text, without a serial; Back finds the same line.
        val ended = m.state.await("ended") { it.lines.serial == null }
        assertSame(whole.items, ended.items)
        assertEquals("foo", ended.query)
        assertFalse(SearchAllRules.toggles(ended))
        assertEquals(6 to 12, SearchAllPlaces.start(m.place, ended.lines))
        // B's answer of the ended handle comes now: nothing of it is shown.
        releaseB.countDown()
        waitUntil("B answered") { bAnswered.get() }
        Thread.sleep(50)
        assertSame(ended.lines, m.state.value.lines)
        m.shown()
        waitUntil("reopened") { fakes.size == 2 && !m.state.value.opening }
        fakes[1].hitsAnswer = { rid, _ -> (0 until 8).map { hit("bar-$rid-all-$it") } }
        m.type("bar")
        // Bar is asked as serial 1, like foo: its first snapshot (no group) keeps foo's lines, dimmed.
        val first = m.state.await("bar first") { !it.asking && it.shown === fakes[1].published && it.shown?.serial == 1uL }
        assertSame(whole.items, first.items)
        assertTrue(first.stale)
        assertTrue(SearchAllRules.dimmed(first))
        assertFalse(SearchAllRules.toggles(first))
        // "More in this room" of a stale line searches for foo.
        assertTrue(first.items.any { it is AllItem.More })
        assertEquals("foo", first.query)
        // Bar's first group replaces them: bar's own lines, A folded, nothing of foo.
        fakes[1].publish(allSnap(1u, hits = 8u, groups = listOf(allGroup("A", shown = 5, count = 8u, cut = true, prefix = "bar-A"))))
        val bar = m.state.await("bar A") { s -> s.items.any { it is AllItem.Hit && it.hit.messageId == "bar-A-0" } }
        assertFalse(SearchAllRules.dimmed(bar))
        assertEquals("bar", bar.query)
        assertTrue(bar.expanded.isEmpty())
        assertTrue(bar.items.filterIsInstance<AllItem.Hit>().none { it.hit.messageId.startsWith("foo") })
        assertTrue(SearchAllRules.toggles(bar))
        // Bar's "Show all" asks the new handle.
        m.expand("A")
        val barWhole = m.state.await("bar A whole") { s -> s.items.count { it is AllItem.Hit } == 8 }
        assertEquals(listOf("A" to 1uL), fakes[1].hitCalls.toList())
        assertTrue(barWhole.items.filterIsInstance<AllItem.Hit>().all { it.hit.messageId.startsWith("bar-A-all-") })
    }

    @Test
    fun notConnectedWhileTheAccountReadsOnlineIsAskedAgainAtOnceAndOnlyOnce() = runBlocking<Unit> {
        val m = shownModel()
        m.connection(true, null)
        fake.refuse = { FfiException.NotConnected() }
        m.type("foo")
        // Asked again at once (the account reads online), refused again: for the user now.
        val st = m.state.await("offline, for the user") { it.problem == SearchAllProblem.Offline(false) }
        assertEquals(listOf(text("mobile.search_all.offline_manual")), SearchAllRules.status(st).lines)
        assertEquals(StatusAction.SEARCH_AGAIN, SearchAllRules.status(st).action)
        waitUntil("answered twice") { fake.answered.size == 2 }
        m.connection(false, text("connection.offline"))
        m.connection(true, null)
        Thread.sleep(50)
        assertEquals(listOf("foo", "foo"), fake.queries.toList())
        // A retry that is taken shows its results.
        val refusals = AtomicInteger()
        fake.refuse = { if (refusals.getAndIncrement() == 0) FfiException.NotConnected() else null }
        m.type("bar")
        m.state.await("bar shown") { !it.asking && it.problem == null && it.shown?.phase == SearchPhase.Searching }
        assertEquals(listOf("foo", "foo", "bar", "bar"), fake.queries.toList())
    }

    @Test
    fun anUnexpectedExceptionEndsInRetryOrSearchAgain() = runBlocking<Unit> {
        openError = IllegalStateException("destroyed secret")
        val m = model(start = "foo")
        m.shown()
        val failed = m.state.await("open failed") { it.problem is SearchAllProblem.OpenFailed }
        assertFalse(failed.opening)
        assertEquals(StatusAction.RETRY, SearchAllRules.status(failed).action)
        openError = null
        m.retryOpen()
        m.state.await("foo shown") { it.shown != null && !it.asking && it.problem == null }
        fake.refuse = { IllegalStateException("destroyed secret") }
        m.type("bar")
        val st = m.state.await("bar failed") { it.problem is SearchAllProblem.Failed }
        assertFalse(st.asking)
        assertEquals(StatusAction.SEARCH_AGAIN, SearchAllRules.status(st).action)
        assertTrue(logs.any { "IllegalStateException" in it })
        assertTrue(logs.none { "secret" in it || "destroyed" in it })
    }

    @Test
    fun unknownRoomOpensANewHandleOnceForAnAsk() = runBlocking<Unit> {
        val m = shownModel()
        fake.refuse = { FfiException.UnknownRoom() }
        m.type("foo")
        val st = m.state.await("failed") { it.problem is SearchAllProblem.Failed }
        assertEquals(StatusAction.SEARCH_AGAIN, SearchAllRules.status(st).action)
        Thread.sleep(50)
        assertEquals(2, opens.get())
        assertEquals(listOf("foo", "foo"), fake.queries.toList())
    }

    @Test
    fun noLogLineCarriesTheTextOrAHit() = runBlocking<Unit> {
        val m = shownModel()
        fake.refuse = { FfiException.Server("secret words") }
        m.type("secret words")
        m.state.await("failed") { it.problem is SearchAllProblem.Failed }
        assertTrue(logs.isNotEmpty())
        assertTrue(logs.none { "secret" in it })
    }
}
