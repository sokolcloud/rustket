package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FileKind
import io.github.sokolcloud.rustket.ffi.FileRow
import io.github.sokolcloud.rustket.ffi.FilesPage
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.ThreadFilter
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A room whose words to search for stay on the phone (`RoomEncryption.search`): what the room's
 * search, its thread list and its files say for each reason, that nothing typed is asked under
 * it, and that the field comes back when it goes.
 */
class SearchBlockTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val room = OpenRoom("s", "R")
    @Volatile private var gate: CompletableDeferred<Unit>? = null

    @After
    fun stop() = scope.cancel()

    private fun search(start: String = "") = MessageSearch(room, scope, 20, { t, o ->
        asked += "$t|$o"
        gate?.await()
        SearchPage(listOf(hit("$t-$o")), 25u)
    }, {}, start)

    private fun files() = RoomFiles(room, scope, 20, { q ->
        asked += "${q.kind}|${q.text}|${q.offset}"
        FilesPage(emptyList<FileRow>(), null)
    }, {})

    @Test
    fun eachReasonHasItsTrueSentence() {
        val words = SearchBlock.entries.map { why ->
            listOf(SearchBlockRules.title(why), SearchBlockRules.sentence(why), SearchBlockRules.sentence(why, files = true)).map { it.key }
        }
        assertEquals(
            listOf(
                listOf("e2e.search_hint", "e2e.search_encrypted", "e2e.search_encrypted_files"),
                listOf("e2e.search_not_yet", "e2e.search_asks", "e2e.search_asks"),
                listOf("e2e.search_not_yet", "e2e.search_asks_here", "e2e.search_asks_here"),
                listOf("e2e.search_not_yet", "e2e.search_unknown", "e2e.search_unknown"),
            ),
            words,
        )
        // The button stands only where nothing else asks.
        assertEquals(
            listOf(null, null, "e2e.search_allow", null),
            SearchBlock.entries.map { SearchBlockRules.agree(it)?.key },
        )
    }

    /** All three places have the button, after the sentence, and a tap counts as on the question over the composer. */
    @Test
    fun theButtonStandsUnderTheSentence() {
        fun source(name: String) = java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui/$name.kt").readText()
        val ui = source("MessageSearch")
        for (place in listOf("private fun SearchOff(", "fun SearchOffNote(")) {
            val body = ui.substringAfter(place).substringBefore("\n}")
            assertTrue(place, body.indexOf("SearchBlockRules.sentence(") in 0 until body.indexOf("SearchAgree(core, room, why,"))
        }
        val button = ui.substringAfter("private fun SearchAgree(").substringBefore("\n}")
        assertTrue("if (takesTap()) session.writeUnencrypted(UnencryptedReason.ROOM_OFF)" in button)
        assertTrue("enabled = !busy" in button)
        assertTrue("SearchOffNote(core, " in source("ThreadListScreen"))
        assertTrue("SearchOffNote(core, " in source("RoomDetails"))
    }

    /** The header's word is taken from a room's timeline, not from the handle's placeholder. */
    @Test
    fun theHeaderSaysTheReason() {
        assertNull(SearchBlockRules.of(null))
        val h = header()
        val shown = timeline()
        for (why in listOf(null) + SearchBlock.entries) {
            val t = shown.copy(header = h.copy(encryption = h.encryption.copy(search = why)))
            assertEquals(SearchBlockRules.Known(why), SearchBlockRules.of(t))
        }
        assertNull(SearchBlockRules.of(shown.copy(epoch = 0uL, version = 0uL, header = h.copy(avatarUrl = ""))))
    }

    @Test
    fun aSearchLosesItsHitsAndItsWordsWhenTheRoomBecomesEncrypted() = runBlocking<Unit> {
        for (why in listOf(SearchBlock.ENCRYPTED, SearchBlock.ASKS, SearchBlock.ASKS_HERE)) {
            asked.clear()
            val m = search()
            m.type("words")
            m.state.await("found") { it.loaded }
            m.block(why)
            val s = m.state.value
            assertEquals(why, s.block)
            assertEquals("", s.text)
            assertTrue(s.hits.isEmpty() && s.nextOffset == null && !s.loading)
            m.reachedEnd()
            m.retry()
            m.submit()
            m.type("more")
            assertEquals("", m.state.value.text)
            m.block(null)
            assertNull(m.state.value.block)
            assertEquals(SearchFooter.HINT, MessageSearchRules.footer(m.state.value))
            // The field is back.
            m.type("again")
            m.state.await("asked again") { it.loaded }
            assertEquals(listOf("words|0", "again|0"), asked.toList())
        }
    }

    @Test
    fun anAnswerUnderWayWhenTheReasonComesIsDropped() = runBlocking<Unit> {
        val g = CompletableDeferred<Unit>().also { gate = it }
        val m = search()
        m.type("words")
        waitUntil("asked") { asked.size == 1 }
        m.block(SearchBlock.ENCRYPTED)
        // Given up at once: its answer finds nobody.
        assertEquals(false to "", m.state.value.let { it.loading to it.asked })
        g.complete(Unit)
        gate = null
        m.block(null)
        m.type("next")
        val s = m.state.await("the next one") { it.loaded }
        assertEquals(listOf("next-0"), s.hits.map { it.messageId })
    }

    /** A text restored while only saved rooms are shown waits until the room is known. */
    @Test
    fun wordsWaitWhileItIsNotKnownYet() = runBlocking<Unit> {
        val m = search()
        m.block(SearchBlock.UNKNOWN)
        m.type("nothing")
        assertEquals("", m.state.value.text)
        m.block(null)
        m.type("words")
        m.state.await("found") { it.loaded }
        m.block(SearchBlock.UNKNOWN)
        assertEquals("words" to "", m.state.value.let { it.text to it.asked })
        assertTrue(m.state.value.hits.isEmpty())
        m.block(null)
        m.state.await("asked again") { it.loaded }
        assertEquals(listOf("words|0", "words|0"), asked.toList())
        // Known, and encrypted: the words go.
        m.block(SearchBlock.UNKNOWN)
        m.block(SearchBlock.ENCRYPTED)
        m.block(null)
        assertEquals("", m.state.value.text)
        assertEquals(2, asked.size)
    }

    @Test
    fun theFilesStayWithoutTheName() = runBlocking<Unit> {
        val m = files()
        m.state.await("all") { it.loaded }
        m.type("note")
        m.state.await("by name") { it.loaded && it.asked == "note" }
        m.block(SearchBlock.ENCRYPTED)
        m.state.await("without the name") { it.loaded && it.asked.isEmpty() }
        m.type("plan")
        m.filter(FileKind.IMAGES)
        m.state.await("a type alone") { it.loaded && it.filter == FileKind.IMAGES }
        m.block(null)
        m.type("plan")
        m.state.await("by name again") { it.loaded && it.asked == "plan" }
        assertEquals(listOf("ALL||0", "ALL|note|0", "ALL||0", "IMAGES||0", "IMAGES|plan|0"), asked.toList())
    }

    @Test
    fun theThreadsStayWithoutTheFilterText() = runBlocking<Unit> {
        val lists = FakeLists()
        val s = ThreadListSession(OpenThreadList("a", "R"), scope, { lists }, {}, {}, ThreadQuery(ThreadFilter.ALL, "words"), 20)
        fun opened(n: Int) = waitUntil("list $n") { lists.opened.size == n && s.attached }
        s.start()
        opened(1)
        s.block(SearchBlock.ASKS)
        opened(2)
        assertTrue(lists.opened[0].detached)
        assertEquals("", s.state.value.query.text)
        s.type("more")
        assertEquals("", s.state.value.query.text)
        s.setFilter(ThreadFilter.UNREAD)
        opened(3)
        s.block(null)
        s.type("again")
        opened(4)
        // Not known yet: the text waits and is asked once it is.
        s.block(SearchBlock.UNKNOWN)
        opened(5)
        assertEquals("again", s.state.value.query.text)
        s.block(null)
        opened(6)
        assertEquals(listOf("words", "", "", "again", "", "again"), lists.opened.map { it.text })
        assertEquals(ThreadFilter.UNREAD, lists.opened.last().filter)
        // A list without a text is not opened anew.
        s.type("")
        opened(7)
        s.block(SearchBlock.ENCRYPTED)
        assertEquals(7, lists.opened.size)
        assertEquals(false, lists.opened.last().detached)
        s.close()
    }
}
