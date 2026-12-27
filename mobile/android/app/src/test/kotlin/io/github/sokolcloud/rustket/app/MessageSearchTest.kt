package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun hit(
    id: String,
    text: String = "text $id",
    threadId: String? = null,
    files: UInt = 0u,
    edited: Boolean = false,
    name: String = "Bob",
    username: String? = "bob",
) = SearchHit(id, threadId, 1_000L, Author("u-bob", username, name, "https://chat.example.com/avatar/bob", false), text, files, edited)

/**
 * A room's message search: which answer belongs to which text, no call for a blank or too long
 * text, the keyboard's action, paging by `next_offset` once per reach, each failure and its
 * Retry, a rate limit's wait, the rows' marks, a restored text.
 */
class MessageSearchTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val answered = CopyOnWriteArrayList<String>()
    private val cancelled = CopyOnWriteArrayList<String>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val modelJobs = CopyOnWriteArrayList<Job>()

    /** Three hits named after the text and offset, a next page at offset + 25 below 50 (never by the count of hits). */
    @Volatile private var answer: (String, UInt) -> SearchPage = { t, o ->
        SearchPage((0 until 3).map { hit("$t-$o-$it") }, (o + 25u).takeIf { it < 50u })
    }

    /** Gates whose call ignores its cancellation (its answer comes late, as a call already on its way). */
    private val stubborn = ConcurrentHashMap.newKeySet<String>()

    private fun key(t: String, o: UInt) = "$t|$o"

    @After
    fun stop() = scope.cancel()

    private fun model(pauseMs: Long = 20, start: String = "", front: Boolean = true): MessageSearch {
        val job = SupervisorJob(scope.coroutineContext[Job])
        modelJobs += job
        return MessageSearch(OpenRoom("s", "R"), CoroutineScope(scope.coroutineContext + job), pauseMs, { t, o ->
            val k = key(t, o)
            asked += k
            try {
                gates[k]?.let { g -> if (k in stubborn) withContext(NonCancellable) { g.await() } else g.await() }
                answer(t, o)
            } catch (e: kotlinx.coroutines.CancellationException) {
                cancelled += k
                throw e
            } finally {
                answered += k
            }
        }, {}, start, front)
    }

    /** Every call of the models has run to its end (its answer handled or dropped). */
    private fun settled() = modelJobs.all { j -> j.children.none { it.isActive } }

    private fun gate(t: String, o: UInt): CompletableDeferred<Unit> = CompletableDeferred<Unit>().also { gates[key(t, o)] = it }

    @Test
    fun aBlankTextAsksNothingAndShowsTheHint() = runBlocking<Unit> {
        val m = model()
        assertEquals(SearchFooter.HINT, MessageSearchRules.footer(m.state.value))
        m.type("   ")
        assertEquals(SearchFooter.HINT, MessageSearchRules.footer(m.state.value))
        assertFalse(m.state.value.loading)
        m.type("a")
        m.state.await("a's hits") { it.loaded }
        m.type("")
        assertEquals(SearchFooter.HINT, MessageSearchRules.footer(m.state.value))
        assertTrue(m.state.value.hits.isEmpty())
        // Nothing is waiting to be asked either (the keyboard's action asks nothing).
        assertFalse(m.state.value.loading)
        m.submit()
        assertFalse(m.state.value.loading)
        m.type("b")
        m.state.await("b's hits") { it.loaded && it.asked == "b" }
        // The blank texts in between were never asked.
        assertEquals(listOf("a|0", "b|0"), asked.toList())
    }

    @Test
    fun aNewerTextCancelsTheRunningCallAndAnOlderAnswerIsNeverShown() = runBlocking<Unit> {
        val m = model()
        val foo = gate("foo", 0u)
        m.type("foo")
        waitUntil("foo asked") { "foo|0" in asked }
        // Typing on: foo's call is cancelled, its hits will never show.
        m.type("bar")
        waitUntil("foo cancelled") { "foo|0" in cancelled }
        m.state.await("bar's hits") { it.loaded && it.asked == "bar" }
        assertEquals(listOf("bar-0-0", "bar-0-1", "bar-0-2"), m.state.value.hits.map { it.messageId })
        foo.complete(Unit)
        // A call that ignored its cancellation answers late: dropped.
        stubborn += "baz|0"
        val baz = gate("baz", 0u)
        m.type("baz")
        waitUntil("baz asked") { "baz|0" in asked }
        m.type("qux")
        m.state.await("qux's hits") { it.loaded && it.asked == "qux" }
        baz.complete(Unit)
        waitUntil("baz answered") { "baz|0" in answered }
        waitUntil("the late answer handled") { settled() }
        assertEquals("qux", m.state.value.asked)
        assertEquals(listOf("qux-0-0", "qux-0-1", "qux-0-2"), m.state.value.hits.map { it.messageId })
        // Spaces around the text are not a new text.
        m.type(" qux ")
        assertEquals("qux", m.state.value.asked)
        assertTrue(m.state.value.loaded)
    }

    @Test
    fun aNewTextDropsTheHitsShownAtOnce() = runBlocking<Unit> {
        val m = model()
        m.type("one")
        m.state.await("one's hits") { it.loaded }
        gate("two", 0u)
        m.type("two")
        val s = m.state.value
        assertEquals("two", s.asked)
        assertTrue(s.hits.isEmpty())
        assertEquals(SearchFooter.LOADING, MessageSearchRules.footer(s))
    }

    @Test
    fun theKeyboardsActionAsksAtOnce() = runBlocking<Unit> {
        // A pause no test waits for: only the action asks.
        val m = model(pauseMs = 600_000)
        m.type("now")
        m.submit()
        m.state.await("its hits") { it.loaded && it.asked == "now" }
        assertEquals(listOf("now|0"), asked.toList())
        // Answered: the action asks nothing more.
        m.submit()
        assertFalse(m.state.value.loading)
    }

    @Test
    fun theFieldTakesAtMostTheFacadesLongestText() = runBlocking<Unit> {
        val m = model()
        m.type("x".repeat(300))
        assertEquals(MessageSearchRules.MAX_TEXT, m.state.value.text.length)
        m.state.await("hits") { it.loaded }
        assertEquals(listOf("x".repeat(256) + "|0"), asked.toList())
        // A surrogate pair counts as one character and is never cut in half.
        assertTrue(MessageSearchRules.askable("😀".repeat(256)))
        assertFalse(MessageSearchRules.askable("😀".repeat(257)))
        assertFalse(MessageSearchRules.askable("  "))
    }

    @Test
    fun pagesAreAskedAtNextOffsetOncePerReach() = runBlocking<Unit> {
        val m = model()
        m.type("p")
        m.state.await("first page") { it.loaded }
        assertEquals(25u, m.state.value.nextOffset)
        val second = gate("p", 25u)
        m.reachedEnd()
        waitUntil("the second page asked") { "p|25" in asked }
        assertEquals(SearchFooter.MORE, MessageSearchRules.footer(m.state.value))
        // Reached again while the page is asked: nothing more (counted after its answer).
        m.reachedEnd()
        second.complete(Unit)
        m.state.await("second page") { it.hits.size == 6 && !it.loading }
        // At 25, not at the 3 hits shown; once for two reaches.
        assertEquals(listOf("p|0", "p|25"), asked.toList())
        assertNull(m.state.value.nextOffset)
        // The end of all hits: nothing more is asked, nothing is shown after the hits.
        m.reachedEnd()
        assertFalse(m.state.value.loading)
        assertEquals(SearchFooter.NONE, MessageSearchRules.footer(m.state.value))
        assertEquals(2, asked.size)
    }

    @Test
    fun aRepeatedHitOfAFurtherPageIsShownOnce() {
        val shown = listOf(hit("a"), hit("b"))
        assertEquals(listOf("a", "b", "c"), MessageSearchRules.append(shown, listOf(hit("b"), hit("c"))).map { it.messageId })
    }

    @Test
    fun anEmptyFirstPageIsNothingFoundUnlessMoreFollow() = runBlocking<Unit> {
        answer = { _, o -> if (o == 0u) SearchPage(emptyList(), 25u) else SearchPage(emptyList(), null) }
        val m = model()
        m.type("none")
        m.state.await("first page") { it.loaded }
        // The server left out a whole page: more may follow.
        assertEquals(SearchFooter.NONE, MessageSearchRules.footer(m.state.value))
        assertTrue(MessageSearchRules.reached(m.state.value, lastVisible = 0, laidOut = 1))
        m.reachedEnd()
        m.state.await("the end") { it.loaded && !it.loading && it.nextOffset == null }
        assertEquals(SearchFooter.NOTHING, MessageSearchRules.footer(m.state.value))
    }

    @Test
    fun theEndIsReachedOnlyOnALayoutOfTheHitsShown() {
        val s = MessageSearchState(asked = "t", hits = listOf(hit("a"), hit("b")), nextOffset = 25u, loaded = true)
        assertTrue(MessageSearchRules.reached(s, lastVisible = 2, laidOut = 3))
        assertTrue(MessageSearchRules.reached(s, lastVisible = 1, laidOut = 3))
        assertFalse(MessageSearchRules.reached(s, lastVisible = 0, laidOut = 3))
        // A layout from before the hits came.
        assertFalse(MessageSearchRules.reached(s, lastVisible = 0, laidOut = 1))
        assertFalse(MessageSearchRules.reached(s.copy(loading = true), 2, 3))
        assertFalse(MessageSearchRules.reached(s.copy(nextOffset = null), 2, 3))
        assertFalse(MessageSearchRules.reached(s.copy(error = SearchFailure(text("errors.network"), true)), 2, 3))
    }

    /** The members and the files: their field and chips are the list's first items. */
    @Test
    fun theItemsAboveTheRowsDoNotMoveTheEnd() {
        val s = MessageSearchState(asked = "t", hits = listOf(hit("a"), hit("b")), nextOffset = 25u, loaded = true)
        // Three items, two rows, the end line.
        fun reached(last: Int?, laidOut: Int) = MessageSearchRules.reached(s, last, laidOut, before = 3)
        assertTrue(reached(5, 6))
        assertTrue(reached(4, 6))
        assertFalse(reached(3, 6))
        assertFalse(reached(null, 6))
        // A layout from before the rows came: its end line is on screen, but not theirs.
        assertFalse(reached(3, 4))
        assertFalse(reached(2, 3))
    }

    private suspend fun failed(e: FfiException, text: String = "t"): MessageSearch {
        answer = { _, _ -> throw e }
        val m = model()
        m.type(text)
        m.state.await("failed") { it.error != null }
        return m
    }

    @Test
    fun anEncryptedRoomSaysWhyWithoutRetry() = runBlocking<Unit> {
        val m = failed(FfiException.Refused(Refusal.ENCRYPTED))
        assertEquals(SearchFailure(text("e2e.search_hint"), retry = false), m.state.value.error)
        assertEquals(SearchFooter.FAILED, MessageSearchRules.footer(m.state.value))
        m.retry()
        assertFalse(m.state.value.loading)
        assertEquals(1, asked.size)
    }

    @Test
    fun theOtherReasonsOfARefusalAreSaidInTheirOwnWords() = runBlocking<Unit> {
        val asks = failed(FfiException.Refused(Refusal.MAYBE_ENCRYPTED))
        assertEquals(SearchFailure(text("e2e.search_asks"), retry = false), asks.state.value.error)
        val unknown = failed(FfiException.Refused(Refusal.ENCRYPTION_UNKNOWN))
        assertEquals(SearchFailure(text("e2e.search_unknown"), retry = true), unknown.state.value.error)
    }

    @Test
    fun aRoomTheUserMayNotReadSaysWhyWithoutRetry() = runBlocking<Unit> {
        val m = failed(FfiException.Refused(Refusal.NOT_ALLOWED))
        assertEquals(SearchFailure(text("mobile.search.not_allowed"), retry = false), m.state.value.error)
    }

    @Test
    fun aPatternTheServerCouldNotRunKeepsTheText() = runBlocking<Unit> {
        val m = failed(FfiException.InvalidArgument("bad"), text = "/a[/")
        assertEquals(SearchFailure(text("mobile.search.invalid"), retry = false), m.state.value.error)
        assertEquals("/a[/", m.state.value.text)
        // A changed text is asked again.
        answer = { t, _ -> SearchPage(listOf(hit(t)), null) }
        m.type("/a/")
        m.state.await("hits") { it.loaded && it.asked == "/a/" }
        assertNull(m.state.value.error)
    }

    @Test
    fun theUsualErrorsOfferRetry() = runBlocking<Unit> {
        val m = failed(FfiException.Network("down"))
        assertEquals(SearchFailure(text("errors.network"), retry = true), m.state.value.error)
        assertTrue(m.state.value.canRetry)
        answer = { t, o -> SearchPage(listOf(hit("$t-$o")), null) }
        m.retry()
        m.state.await("hits") { it.loaded }
        assertEquals(listOf("t|0", "t|0"), asked.toList())
        assertEquals(SearchFailure(text("mobile.invite.not_connected"), true), MessageSearchRules.failure(FfiException.NotConnected()))
        assertEquals(SearchFailure(text("errors.timeout"), true), MessageSearchRules.failure(FfiException.Timeout()))
    }

    @Test
    fun aFurtherPagesFailureKeepsTheHitsAndRetriesThatPage() = runBlocking<Unit> {
        answer = { t, o -> if (o == 0u) SearchPage(listOf(hit("$t-0")), 25u) else throw FfiException.Timeout() }
        val m = model()
        m.type("t")
        m.state.await("first page") { it.loaded }
        m.reachedEnd()
        m.state.await("failed") { it.error != null }
        assertEquals(SearchFooter.ERROR, MessageSearchRules.footer(m.state.value))
        assertEquals(listOf("t-0"), m.state.value.hits.map { it.messageId })
        // A reach does not ask a failed page again; Retry does.
        m.reachedEnd()
        assertEquals(2, asked.size)
        answer = { t, o -> SearchPage(listOf(hit("$t-$o")), null) }
        m.retry()
        m.state.await("second page") { it.hits.size == 2 && !it.loading }
        assertEquals(listOf("t|0", "t|25", "t|25"), asked.toList())
    }

    @Test
    fun aRateLimitOffersNoRetryBeforeItsWait() = runBlocking<Unit> {
        // A wait no test outlasts: Retry stays off however slow the machine.
        val m = failed(FfiException.RateLimited(600_000uL))
        assertTrue(m.state.value.error!!.retry)
        assertFalse(m.state.value.canRetry)
        // Before the wait is over a tap asks nothing.
        m.retry()
        assertFalse(m.state.value.loading)
        assertEquals(1, asked.size)
    }

    @Test
    fun aRateLimitOffersRetryAfterItsWaitAndAsksNothingByItself() = runBlocking<Unit> {
        val m = failed(FfiException.RateLimited(200uL))
        assertEquals(SearchFailure(text("mobile.error.rate_limited_seconds", "count" to 1L), retry = true), m.state.value.error)
        m.state.await("Retry enabled") { it.canRetry }
        waitUntil("the wait's job ended") { settled() }
        assertEquals(1, asked.size)
        answer = { t, o -> SearchPage(listOf(hit("$t-$o")), null) }
        m.retry()
        m.state.await("hits") { it.loaded }
        assertEquals(2, asked.size)
    }

    @Test
    fun aRestoredTextIsAskedAgain() = runBlocking<Unit> {
        val m = model(start = "kept")
        assertEquals("kept", m.state.value.text)
        m.state.await("its hits") { it.loaded && it.asked == "kept" }
        assertEquals(listOf("kept|0"), asked.toList())
        // A restored text does not take the focus.
        assertFalse(m.takeFocus())
    }

    @Test
    fun aTextRestoredBehindItsRoomIsAskedOnlyInFront() = runBlocking<Unit> {
        val m = model(start = "kept", front = false)
        assertEquals("kept", m.state.value.text)
        assertFalse(m.state.value.loading)
        // A wait that bounds a window in which nothing may be asked (the pause is 20 ms).
        kotlinx.coroutines.delay(200)
        assertTrue(asked.isEmpty())
        m.toFront()
        m.state.await("its hits") { it.loaded && it.asked == "kept" }
        // Once: in front again later, nothing more.
        m.toFront()
        assertEquals(listOf("kept|0"), asked.toList())
        assertFalse(m.takeFocus())
    }

    @Test
    fun closingCancelsTheCallAndShowsNothingMore() = runBlocking<Unit> {
        gate("c", 0u)
        val m = model()
        m.type("c")
        waitUntil("asked") { "c|0" in asked }
        m.close()
        waitUntil("cancelled") { "c|0" in cancelled }
        assertFalse(m.state.value.loaded)
    }

    @Test
    fun theFieldTakesTheFocusOnceWhenTheSearchOpens() {
        val m = model()
        assertTrue(m.takeFocus())
        assertFalse(m.takeFocus())
        // Opened with a text (restored after a process death, also behind its room): never.
        assertFalse(model(start = "kept", front = false).takeFocus())
    }

    @Test
    fun theRowsMarks() {
        // A file alone: no text, the files' count is its content.
        val file = hit("f", text = "", files = 2u)
        assertNull(MessageSearchRules.body(file))
        assertEquals(text("mobile.search.files", "count" to 2L), MessageSearchRules.files(file))
        assertNull(MessageSearchRules.files(hit("a")))
        assertEquals(text("room_render.edited"), MessageSearchRules.edited(hit("e", edited = true)))
        assertNull(MessageSearchRules.edited(hit("a")))
        assertEquals(text("room_timeline.in_thread"), MessageSearchRules.inThread(hit("t", threadId = "P")))
        assertNull(MessageSearchRules.inThread(hit("a")))
        assertEquals("text a", MessageSearchRules.body(hit("a")))
        // The author by name, else by user name.
        assertEquals("Bob", MessageSearchRules.author(hit("a").author))
        assertEquals("bob", MessageSearchRules.author(hit("a", name = "").author))
    }

    @Test
    fun theStateNeverWritesOutTheTextOrTheHits() {
        val s = MessageSearchState(text = "secret words", asked = "secret words", hits = listOf(hit("a", text = "hidden body")))
        assertFalse(s.toString().contains("secret"))
        assertFalse(s.toString().contains("hidden"))
    }
}
