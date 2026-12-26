package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptedMark
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * The page of a message's text: what it shows, over which screens it stands, how a copy of it is
 * marked, and that nothing of it is saved or logged; then, over [AppCore] with a real `Rustket`,
 * the REST stub and fake room handles, what closes it.
 */
class SelectTextTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val logged = CopyOnWriteArrayList<String>()
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            room("$rid/$tmid").also { it.observer = observer }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    private suspend fun signedIn(): String {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }.also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logged += it },
            searchPauseMs = 20,
            messageSearchPauseMs = 20,
            startCalls = calls,
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        return entry.serverId
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    private val room = OpenRoom("S", "A")
    private val thread = OpenThread("S", "A", "T")

    private fun page(room: OpenRoom = this.room, thread: OpenThread? = null, id: String = "m1", ts: Long = 5) =
        OpenText(room, thread, id, ts, "Bob", SECRET, cut = false, emptyMap())

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)

    // What it shows

    private suspend fun textOf(body: MessageBody) = CopyRules.text(body, "alice", { "at $it" }, { "said ${it.key}" })

    @Test
    fun itShowsTheWholeTextUnformatted() = runBlocking<Unit> {
        val long = "word ".repeat(20_000) + "end"
        val body = rich(block(BlockKind.Paragraph, 0, span("one ", bold = true), span("two")), block(BlockKind.Paragraph, 0, span(long)))
        val shown = textOf(body)
        assertEquals("one two\n$long", shown)
        assertEquals("said room_render.sys.uj", textOf(MessageBody.System(text("room_render.sys.uj"))))
        assertEquals("", textOf(MessageBody.Removed))
        assertEquals("", textOf(MessageBody.Encrypted(EncryptedReason.LOCKED)))
        val page = OpenText.of(room, null, message("m1", 5, body = body), shown)!!
        assertSame(shown, page.text)
        assertEquals("bob", page.author)
        assertFalse(page.cut)
        // The core kept the beginning: the page says so under it, not in it.
        val cut = OpenText.of(room, null, message("m1", 5, body = cutRich(block(BlockKind.Paragraph, 0, span("start")))), "start")!!
        assertTrue(cut.cut)
        assertEquals("start", cut.text)
        // Nothing to select from: no page.
        assertNull(OpenText.of(room, null, message("m1", 5, body = MessageBody.Removed), ""))
    }

    @Test
    fun aTextThePlatformCannotLayOutInTimeIsCut() {
        fun page(text: String) = OpenText.of(room, null, message("m1", 5), text)!!
        // Whole at the longest a row carries, in one line and in many, also without spaces in Chinese.
        for (part in listOf("the words of a message ", "the words of a message, a line long\n", "没有空格的长文本")) {
            val text = part.repeat(256 * 1024 / part.length)
            assertFalse(part, page(text).cut)
            assertEquals(part, text, page(text).text)
        }
        val lines = page("\n".repeat(262_144))
        assertTrue(lines.cut)
        assertEquals(SelectRules.MAX_LINES - 1, lines.text.length)
        val word = page("x".repeat(262_144))
        assertTrue(word.cut)
        assertEquals(SelectRules.MAX_RUN, word.text.length)
        // Several long words cost together.
        assertTrue(page(("x".repeat(15_000) + " ").repeat(3)).cut)
        assertFalse(page("x".repeat(SelectRules.MAX_RUN)).cut)
        // Never between the halves of a pair.
        val pairs = page("x" + "\uD83D\uDE00".repeat(20_000))
        assertTrue(pairs.cut)
        assertFalse(pairs.text.last().isHighSurrogate())
    }

    @Test
    fun aTextThePlatformHasToShapeIsCut() {
        fun end(text: String) = SelectRules.end(text)
        fun long(part: String) = part.repeat(256 * 1024 / part.length)
        // Emoji, symbols, right-to-left, Indic and Thai texts, also among Latin or Chinese ones; every kind long before it costs a second.
        for (part in listOf(
            "\uD83D\uDE00 ", "\u2714 ", "\u2600\uFE0F ", "1\uFE0F\u20E3 ", "مرحبا שלום hello ", "यह एक संदेश है ", "ข้อความ ที่ ยาว ", "오늘 회의는 ", "这是a一条b ",
            "\u2714\u2190\u2600", "\u0628\u05d1", "a\tb c\t", "\u200Ea ", "\u200Fa ", "\u061Ca ",
        )) {
            val end = end(long(part))
            assertTrue("$part: $end", end in SelectRules.MAX_SHAPED / 3..SelectRules.MAX_SHAPED * 2)
        }
        // What the app's own letters cover stays whole, with its marks and quotes; so do ideographs, and a text a person types.
        for (part in listOf("Привет, мир: «да» — нет… ", "Ελληνικά ", "Tiếng Việt ", "e\u0301a\u0300 ", "• one “two” €5 ", "没有空格的，长文本。")) {
            assertEquals(part, long(part).length, end(long(part)))
        }
        val typed = "यह एक संदेश है \uD83D\uDE00 \u2600\uFE0F ".repeat(250)
        assertEquals(typed.length, end(typed))
        // A table of 5,000 characters stays whole, even one of tabs only.
        for (part in listOf("name\t12\tyes\n", "\t")) {
            val table = part.repeat(5_000 / part.length)
            assertEquals(part, table.length, end(table))
        }
    }

    /** A cut parts nothing that is drawn as one, whatever the place the bound falls on. */
    @Test
    fun aCutPartsNoCharacter() {
        val family = "\uD83D\uDC69\u200D\uD83D\uDC67\u200D\uD83D\uDC66"
        val england = "\uD83C\uDFF4\uDB40\uDC67\uDB40\uDC62\uDB40\uDC65\uDB40\uDC6E\uDB40\uDC67\uDB40\uDC7F"
        for (one in listOf(
            "\uD83D\uDE00", "\u2600\uFE0F", "1\uFE0F\u20E3", family, "\u05E9\u05C1\u05B8", "\u0915\u093F",
            // A flag, a skin tone, a flag of tags, Hangul in its parts, joined Devanagari letters.
            "\uD83C\uDDEB\uD83C\uDDF7", "\uD83D\uDC4D\uD83C\uDFFD", england, "\u1112\u1161\u11AB", "\u0915\u094D\u0937",
        )) for (before in 0..12) {
            val text = "\u0628".repeat(before) + one.repeat(SelectRules.MAX_SHAPED)
            val end = SelectRules.end(text)
            assertTrue(end < text.length)
            assertEquals("$one after $before", 0, (end - before) % one.length)
        }
        // More marks than one character has: cut among them, still never in a pair.
        val marks = "\uD83D\uDE00" + "\uFE0F".repeat(SelectRules.MAX_SHAPED * 2)
        assertTrue(SelectRules.end(marks) in SelectRules.MAX_SHAPED / 2..SelectRules.MAX_SHAPED)
    }

    /** The heading names the message's author, on a line of its own under the title. */
    @Test
    fun theHeadingNamesTheAuthor() {
        val title = ui("SelectTextScreen.kt").substringAfter("fun SelectTextTitle(author: String) {").substringBefore("\n}")
        assertTrue(title.contains(Regex("Text\\(str\\(R.string.mobile_room_select_text_title\\).*\\R\\s+if \\(author.isNotBlank\\(\\)\\) \\{\\s+Text\\(\\s*author,")))
    }

    @Test
    fun aDecryptedMessagesPageMarksItsCopies() {
        assertEquals(emptyMap<String, Boolean>(), OpenText.of(room, null, message("m1", 5), "x")!!.extras)
        for (m in EncryptedMark.entries) {
            assertEquals("$m", EncryptionRules.clipExtras(), OpenText.of(room, null, message("m1", 5).copy(encrypted = m), "x")!!.extras)
        }
        val code = ui("SelectTextScreen.kt")
        // The bar's "Copy" is the page's own; what would change a text does nothing; Compose's selection is not used.
        assertTrue(code.contains("android.R.id.copy -> copy()"))
        assertTrue(code.contains("android.R.id.cut, android.R.id.paste, android.R.id.pasteAsPlainText, android.R.id.replaceText -> false"))
        assertTrue(code.contains("clipOf(\"message\", text.substring(from, to), extras)"))
        assertTrue(code.contains("SelectTextView(context, text.extras, place, tell)"))
        // One the clipboard refuses is said, in both places by the same rule.
        assertTrue(code.contains("ClipboardRules.refused { context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip) }"))
        assertTrue(code.contains(Regex("if \\(refused != null\\) \\{\\s+tell\\(refused\\)\\s+return false")))
        assertTrue(ui("MessageActions.kt").contains(Regex("val refused = ClipboardRules.refused \\{\\s+clipboard.setClipEntry\\(")))
        // A long press finds the word under it only in a text as it is.
        assertFalse(code.contains("Precomputed"))
        assertFalse(code.contains("SelectionContainer"))
        assertFalse(code.contains("autoLink"))
        // Both entries of the menu take their text from the same place.
        assertEquals(2, ui("MessageActions.kt").split("CopyRules.text(open.row.body, me, formats.stamp, resolver::resolve)").size - 1)
    }

    /** From Android 11 on an app sees no other app's entry for a selected text ("Translate") without asking. */
    @Test
    fun theManifestAsksForTheOtherAppsEntries() {
        val manifest = listOf("src/main", "app/src/main").map { java.io.File("$it/AndroidManifest.xml") }.first { it.exists() }.readText()
        assertTrue("android.intent.action.PROCESS_TEXT" in manifest.substringAfter("<queries>").substringBefore("</queries>"))
    }

    private fun ui(name: String): String = SourceGuard.stripComments(
        listOf("src/main", "app/src/main").map { java.io.File("$it/kotlin/io/github/sokolcloud/rustket/ui/$name") }.first { it.exists() }.readText(),
    )

    // Where it stands

    @Test
    fun itStandsOverTheRoomOrThreadOfItsMessageOnly() {
        val inRoom = NavState(selected = "S", room = room)
        val over = ScreenRules.openText(inRoom, page())
        assertEquals(Screen.SelectText(over.text!!), decide(over))
        assertEquals(inRoom, ScreenRules.back(over, decide(over)))
        val inThread = NavState(selected = "S", room = room, thread = thread)
        val overThread = ScreenRules.openText(inThread, page(thread = thread))
        assertEquals(Screen.SelectText(overThread.text!!), decide(overThread))
        assertEquals(inThread, ScreenRules.back(overThread, decide(overThread)))
        // Opened late, over another screen: nothing.
        for (nav in listOf(
            NavState(selected = "S"),
            NavState(selected = "S", room = OpenRoom("S", "B")),
            inThread,
            inRoom.copy(threadList = OpenThreadList("S", "A")),
            inRoom.copy(accountScreen = "S"),
            ScreenRules.openDetails(inRoom, room),
            ScreenRules.openMedia(inRoom, OpenMedia(room, null, MediaKind.PICTURE, "/x", "x")),
        )) assertNull("$nav", ScreenRules.openText(nav, page()).text)
        assertNull(ScreenRules.openText(inRoom, page(thread = thread)).text)
        // The page open stays the one shown.
        assertSame(over, ScreenRules.openText(over, page(id = "m2")))
        // Its room or thread leaves: so does it.
        assertNull(ScreenRules.normal(over.copy(room = null)).text)
        assertNull(ScreenRules.normal(over.copy(room = OpenRoom("S", "B"))).text)
        assertNull(ScreenRules.normal(overThread.copy(thread = null)).text)
        assertNull(ScreenRules.normal(over.copy(accountScreen = "S")).text)
        // The whole window, no panel under it on display.
        assertFalse(LayoutRules.besideList(decide(over)))
        assertNull(PanelRules.frontKey(over))
    }

    @Test
    fun nothingOfTheTextIsSavedOrPrinted() {
        val over = ScreenRules.openText(NavState(selected = "S", room = room), page())
        assertNotNull(over.text)
        val back = SavedNav.of(over).applyTo(NavState())
        assertEquals(Screen.Room("S", "A"), decide(back))
        for (shown in listOf(over.text.toString(), over.toString(), decide(over).toString(), SavedNav.of(over).toString())) {
            assertFalse(SECRET in shown)
            assertFalse("Bob" in shown)
        }
        val code = ui("SelectTextScreen.kt")
        assertEquals(listOf("rememberSaveable(saver = TextPlace.Saver)"), Regex("rememberSaveable\\([^)]*\\)").findAll(code).map { it.value }.toList())
        assertTrue(code.contains("Saver<TextPlace, Int>(save = { it.at }"))
        assertEquals("the page's and the text's", 2, code.split("isSaveEnabled = false").size - 1)
        assertTrue(code.contains("isSaveFromParentEnabled = false"))
    }

    // What closes it

    @Test
    fun aMessageIsGoneOnlyWhereItWouldStand() {
        fun watch(vararg seen: TimelineSnapshot) = TextWatch("m", 5).also { w -> for (s in seen) assertFalse(w.gone(s)) }
        val here = timeline(message("a", 1), message("m", 5))
        assertTrue(watch(here).gone(timeline(message("a", 1))))
        assertTrue(watch(here).gone(timeline(message("a", 1), message("m", 5, body = MessageBody.Removed))))
        // A new version of it is no other message.
        assertFalse(watch(here).gone(timeline(message("a", 1), message("m", 5, body = plain("new"), revision = 2u))))
        // The timeline anew: not loaded, saved rows, a page that does not reach back to it.
        assertFalse(watch(here).gone(timeline(epoch = 2u, loaded = false)))
        assertFalse(watch(here).gone(timeline(message("z", 9), epoch = 2u, saved = true, more = true)))
        assertFalse(watch(here).gone(timeline(message("z", 9), epoch = 2u, more = true)))
        assertFalse(watch(here).gone(timeline(epoch = 2u, more = true)))
        // One that does.
        assertTrue(watch(here).gone(timeline(message("a", 1), message("z", 9), epoch = 2u, more = true)))
        assertTrue(watch(here).gone(timeline(message("z", 9), epoch = 2u)))
        // Saved rows it stood among, then the server's.
        val saved = timeline(message("a", 1), message("m", 5), saved = true)
        assertFalse(watch(saved).gone(timeline(message("z", 9), more = true)))
        assertTrue(watch(saved).gone(timeline(message("a", 1), message("z", 9), more = true)))
        // It changed before the first page was in, which does not reach back to it and puts it out: it exists.
        val early = timeline(message("m", 5), loading = true, more = true)
        assertFalse(watch(early).gone(timeline(message("z", 9), more = true)))
        assertTrue(watch(early).gone(timeline(message("a", 1), message("z", 9), more = true)))
        assertTrue("deleted before the page", watch(early).gone(timeline(loading = true, more = true)))
        // The user's own unsent message, older than what is loaded, says nothing of what is.
        val unsent = message("own", 2, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        assertFalse(watch(here).gone(timeline(unsent, message("z", 9), epoch = 2u, more = true)))
        // A thread loaded anew, whose first message is asked for apart.
        fun thread(parent: MessageRow?) = ThreadInfo("m", parent, null, text("room_panel.thread"), 1u, FollowState.FOLLOWING, null)
        val replies = timeline(message("z", 9, tmid = "m"), thread = thread(message("m", 5)))
        assertFalse(watch(replies).gone(timeline(message("z", 9, tmid = "m"), epoch = 2u, thread = thread(null))))
        assertTrue(watch(replies).gone(timeline(message("z", 9, tmid = "m"), thread = thread(null))))
    }

    private suspend fun opened(rid: String = "A"): Pair<OpenText, RoomSession> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room(rid), rid)
        val s = onScreen(id, rid)
        room(rid).publish(timeline(message("m0", 1), message("m1", 5)))
        s.timeline.await("rows") { it?.rows?.size == 2 }
        val text = page(OpenRoom(id, rid))
        core.openText(text)
        assertEquals(Screen.SelectText(text), screen())
        return text to s
    }

    @Test
    fun itKeepsItsTextWhenTheMessageChangesAndGoesWithTheMessage() = runBlocking<Unit> {
        val (text, _) = opened()
        room("A").publish(timeline(message("m0", 1), message("m1", 5, body = plain("another"), revision = 2u)))
        core.session.value!!.timeline.await("the new version") { it!!.rows[1].revision == 2uL }
        assertSame(text, core.nav.value.text)
        assertEquals(SECRET, text.text)
        room("A").publish(timeline(message("m0", 1)))
        core.nav.await("closed with the message") { it.text == null }
        assertEquals("the room stays", Screen.Room(text.room.serverId, "A"), screen())
        assertFalse(logged.any { SECRET in it })
    }

    @Test
    fun itGoesWithAThreadsReply() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openThread(OpenRoom(id, "A"), "T")
        val s = core.threadSession.await("the thread") { it != null }!!
        s.phase.await("open") { it == RoomPhase.Open }
        room("A/T").publish(timeline(message("m1", 5, tmid = "T")))
        s.timeline.await("the reply") { it?.rows?.size == 1 }
        val key = OpenThread(id, "A", "T")
        core.openText(page(OpenRoom(id, "A"), key))
        assertTrue(screen() is Screen.SelectText)
        // The room's own rows say nothing about a reply.
        room("A").publish(timeline(message("m0", 1)))
        core.session.value!!.timeline.await("the room's rows") { it?.rows?.size == 1 }
        assertNotNull(core.nav.value.text)
        room("A/T").publish(timeline())
        core.nav.await("closed") { it.text == null }
        assertEquals(key, core.nav.value.thread)
    }

    @Test
    fun itGoesWithTheRoomAnotherScreenAndTheSignIn() = runBlocking<Unit> {
        val (text, _) = opened()
        val id = text.room.serverId
        core.openTarget(id, AppTarget.Room("B"), "B")
        core.nav.await("another room") { it.room == OpenRoom(id, "B") && it.text == null }
        val s = onScreen(id, "B")
        room("B").publish(timeline(message("m1", 5)))
        s.timeline.await("rows") { it?.rows?.size == 1 }
        core.openText(page(OpenRoom(id, "B")))
        assertTrue(screen() is Screen.SelectText)
        core.back(screen())
        assertEquals(Screen.Room(id, "B"), screen())
        core.openText(page(OpenRoom(id, "B")))
        assertNotNull(core.nav.value.text)
        core.logout(id)
        core.nav.await("closed with the sign-in") { it.text == null }
    }

    @Test
    fun nothingIsReportedWhileItIsOpen() = runBlocking<Unit> {
        val (_, s) = opened()
        // As the room's screen does when it leaves for the page.
        s.screen(true)
        waitUntil("on screen") { "visible:true" in room("A").calls }
        s.screen(false)
        waitUntil("off screen") { room("A").calls.last { it.startsWith("visible:") } == "visible:false" }
        val before = room("A").calls.filter { it.startsWith("shown:") || it.startsWith("visible:") }
        room("A").publish(timeline(message("m0", 1), message("m1", 5), message("m2", 9)))
        s.timeline.await("a new message") { it?.rows?.size == 3 }
        s.layout(listOf(), 1u, 1u)
        assertEquals(before, room("A").calls.filter { it.startsWith("shown:") || it.startsWith("visible:") })
        // The page takes the room's place, not a layer over it: the room's screen leaves, and with it its presence.
        assertTrue(ui("AppShell.kt").contains("is Screen.SelectText -> key(screen.text) { SelectTextScreen(screen.text, padding, core::post) }"))
        assertTrue(ui("RoomScreen.kt").contains("presence.gone()"))
    }

    private companion object {
        const val SECRET = "the-words-of-the-message"
    }
}
