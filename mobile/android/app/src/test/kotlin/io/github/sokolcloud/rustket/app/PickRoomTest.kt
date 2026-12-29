package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.ForwardedMessage
import io.github.sokolcloud.rustket.ffi.FoundPerson
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TargetRooms
import io.github.sokolcloud.rustket.ffi.UserRow
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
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
 * Forwarding a message (the page that picks a room, the way there and back, the composer that
 * takes the message, nothing of it saved or logged) and leaving a room marked unread, over
 * [AppCore] with a real `Rustket`, the REST stub and fake room handles.
 */
class PickRoomTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val logged = CopyOnWriteArrayList<String>()

    /** What the facade was asked: "find <rooms>:<text>", "open:<rid>", "open for <rooms>:<rid>". */
    private val asked = CopyOnWriteArrayList<String>()

    @Volatile
    private var found: (String) -> FindResults = { results() }

    @Volatile
    private var refusing = false
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle = open("open", target, observer)

        override suspend fun openTargetFor(account: Account, target: AppTarget, rooms: TargetRooms, observer: RoomObserver): RoomHandle {
            if (refusing) throw FfiException.Refused(Refusal.FORWARD_REFUSED)
            return open("open for $rooms", target, observer)
        }

        private fun open(how: String, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = when (target) {
                is AppTarget.Room -> target.rid
                is AppTarget.User -> "D-${target.username}"
                else -> throw FfiException.UnknownRoom()
            }
            asked += "$how:$rid"
            return room(rid).also { it.observer = observer }
        }

        override suspend fun forwardTargets(account: Account, text: String, rooms: TargetRooms): FindResults {
            asked += "find $rooms:$text"
            return found(text)
        }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            room("$rid/$tmid").also { it.observer = observer }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

    private fun results(rooms: List<FoundRoom> = listOf(channel("B")), people: List<FoundPerson> = emptyList(), complete: Boolean = true) =
        FindResults(rooms, people, complete, null)

    private fun channel(rid: String) =
        FoundRoom(rid, RoomKind.Channel, "room $rid", rid, "https://chat.example.com/avatar/room/$rid", true, false, false)

    private fun person(username: String, directRid: String? = null) =
        FoundPerson(UserRow("id-$username", username, username, "https://chat.example.com/avatar/$username", PresenceStatus.ONLINE), directRid)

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

    /** Room A on screen with message "m1", and the page that picks where it goes. */
    private suspend fun picking(): Pair<OpenPick, RoomPicker> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val s = onScreen(id, "A")
        room("A").publish(timeline(message("m1", 5)))
        s.timeline.await("rows") { it?.rows?.size == 1 }
        val pick = OpenPick.forward(OpenRoom(id, "A"), null, DRAFT)
        core.openPick(pick)
        assertEquals(Screen.Pick(pick), screen())
        val m = core.picker.await("its search") { it != null }!!
        m.search.state.await("answered") { !it.asking }
        return pick to m
    }

    private fun lines(m: RoomPicker): List<SearchItem> = PickRules.lines(m.search.state.value, "alice")

    private fun line(m: RoomPicker): FoundLine = lines(m).filterIsInstance<SearchItem.Found>().first().line

    // What the page lists

    @Test
    fun theRoomsComeFirstInTheFacadesOrderThenThePeople() {
        fun lines(results: FindResults?, asking: Boolean = false, partial: Boolean = false) =
            PickRules.lines(FindState("x", results, asking, partial, canRetry = true), "alice")
        val all = lines(results(listOf(channel("Z"), channel("B")), listOf(person("alice"), person("bob"), person("carol", "B"))))
        assertEquals(listOf("room Z", "room B", "title", "bob"), all.map { if (it is SearchItem.Found) it.line.title else if (it is SearchItem.Title) "title" else "$it" })
        assertEquals(text("room_composer.ac.people"), (all[2] as SearchItem.Title).text)
        assertEquals("the keys are apart", all.size, all.map { it.key }.toSet().size)
        assertEquals(listOf(SearchItem.Nothing), lines(results(emptyList(), listOf(person("alice")))))
        assertEquals(text("quick_switcher.no_results"), PickRules.outcome(listOf(SearchItem.Nothing)))
        // Not known yet is not nothing; without the server the own rooms stay, and the page says so.
        assertEquals(listOf(SearchItem.Asking), lines(null, asking = true))
        assertNull(PickRules.outcome(lines(null, asking = true)))
        assertEquals(listOf("Found", "Partial"), lines(results(), partial = true).map { it.javaClass.simpleName })
        assertNull(PickRules.outcome(lines(results(), partial = true)))
        assertResolvable(PickRules.title())
        assertResolvable(PickRules.NOTHING)
    }

    @Test
    fun theOwnRoomsAreListedBeforeAnythingIsTyped() = runBlocking<Unit> {
        val (_, m) = picking()
        assertEquals("find FORWARD:", asked.last())
        assertEquals("room B", line(m).title)
        found = { results(emptyList(), listOf(person("bob"))) }
        m.type(" bo ")
        m.search.state.await("the answer") { it.text == "bo" && !it.asking }
        assertEquals("find FORWARD:bo", asked.last())
        assertEquals("bob", line(m).title)
        found = { results(emptyList()) }
        m.type("nobody")
        m.search.state.await("the answer") { it.text == "nobody" && !it.asking }
        assertEquals(listOf(SearchItem.Nothing), lines(m))
        // The field emptied: the own rooms again.
        found = { results() }
        m.type("")
        m.search.state.await("the answer") { it.text == "" && !it.asking }
        assertEquals("room B", line(m).title)
        assertTrue("the field takes the focus once", m.takeFocus())
        assertFalse(m.takeFocus())
    }

    // Where it stands

    @Test
    fun itStandsOverTheRoomOrThreadOfItsMessageOnly() {
        val room = OpenRoom("S", "A")
        val thread = OpenThread("S", "A", "T")
        val inRoom = NavState(selected = "S", room = room)
        val over = ScreenRules.openPick(inRoom, OpenPick.forward(room, null, DRAFT))
        assertEquals(Screen.Pick(over.pick!!), decide(over))
        assertEquals(inRoom, ScreenRules.back(over, decide(over)))
        val inThread = NavState(selected = "S", room = room, thread = thread)
        val overThread = ScreenRules.openPick(inThread, OpenPick.forward(room, thread, DRAFT))
        assertEquals(Screen.Pick(overThread.pick!!), decide(overThread))
        assertEquals(inThread, ScreenRules.back(overThread, decide(overThread)))
        // The answer came late, over another screen: nothing.
        for (nav in listOf(
            NavState(selected = "S"),
            NavState(selected = "S", room = OpenRoom("S", "B")),
            inThread,
            inRoom.copy(accountScreen = "S"),
            ScreenRules.openDetails(inRoom, room),
        )) assertNull("$nav", ScreenRules.openPick(nav, OpenPick.forward(room, null, DRAFT)).pick)
        // The page open stays the one shown; its room or thread leaves, and so does it.
        assertSame(over, ScreenRules.openPick(over, OpenPick.forward(room, null, DRAFT)))
        assertNull(ScreenRules.normal(over.copy(room = null)).pick)
        assertNull(ScreenRules.normal(overThread.copy(thread = null)).pick)
        assertFalse(LayoutRules.besideList(decide(over)))
    }

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)

    // The way there and back

    @Test
    fun theRoomPickedHoldsTheMessageAndSendsItAlone() = runBlocking<Unit> {
        val (pick, m) = picking()
        val chosen = line(m)
        core.pickRoom(pick, chosen)
        // A second tap finds the page gone.
        core.pickRoom(pick, chosen)
        val id = pick.serverId
        val s = onScreen(id, "B")
        assertEquals(listOf("open for FORWARD:B"), asked.filter { it.startsWith("open for") })
        core.picker.await("the search ended") { it == null }
        val composer = core.composer(OpenRoom(id, "B"))
        assertEquals(listOf(DRAFT.copy(rid = "A")), composer.state.value.quotes)
        room("B").publish(timeline())
        s.timeline.await("the timeline") { it != null }
        assertTrue("no words are needed", composer.state.value.canSend)
        s.send(composer, SendAvailability.Allowed)
        waitUntil("sent") { "send:|forwarding:A/m1" in room("B").calls }
        composer.state.await("empty") { it.quotes.isEmpty() && !it.sending }
        // Back returns to the message's room, not to the page.
        core.back(screen())
        onScreen(id, "A")
        assertNull(core.nav.value.pick)
        assertTrue(core.composer(OpenRoom(id, "A")).state.value.quotes.isEmpty())
    }

    @Test
    fun aRoomThatTakesNothingAnyMoreSaysSoAndKeepsNoMessage() = runBlocking<Unit> {
        val (pick, m) = picking()
        refusing = true
        core.pickRoom(pick, line(m))
        val target = core.targetSession.await("the open") { it != null }!!
        val failed = target.state.await("refused") { it is TargetState.Failed } as TargetState.Failed
        assertEquals(text("quick_switcher.forward_refused"), failed.why)
        assertTrue(core.composer(OpenRoom(pick.serverId, "B")).state.value.quotes.isEmpty())
        // Retry asks for the same.
        refusing = false
        core.retryOpening(target.opening)
        onScreen(pick.serverId, "B")
        assertEquals("open for FORWARD:B", asked.last())
        assertEquals(listOf("m1"), core.composer(OpenRoom(pick.serverId, "B")).state.value.quotes.map { it.id })
    }

    @Test
    fun backFromThePageForwardsNothing() = runBlocking<Unit> {
        val (pick, m) = picking()
        val chosen = line(m)
        core.back(screen())
        assertEquals(Screen.Room(pick.serverId, "A"), screen())
        core.pickRoom(pick, chosen)
        assertEquals(Screen.Room(pick.serverId, "A"), screen())
        assertTrue(asked.none { it.startsWith("open for") })
    }

    /** The session ended and the same user signed in again: the core knows no chosen message, so none waits in a composer. */
    @Test
    fun aSessionsEndTakesTheMessageFromTheComposerAndLeavesTheWords() = runBlocking<Unit> {
        val (pick, m) = picking()
        val id = pick.serverId
        core.pickRoom(pick, line(m))
        onScreen(id, "B")
        val composer = core.composer(OpenRoom(id, "B"))
        composer.type("look")
        composer.addQuote(DRAFT.copy(id = "own"))
        assertEquals(listOf("m1", "own"), composer.state.value.quotes.map { it.id })
        val entry = core.accounts.value.single()
        entry.account.logout(false)
        composer.state.await("the room's own quote alone") { s -> s.quotes.map { it.id } == listOf("own") }
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in again") { it.snapshot.phase == AccountPhase.SignedIn }
        core.openTarget(id, AppTarget.Room("B"), "B")
        val s = onScreen(id, "B")
        assertSame(composer, core.composer(OpenRoom(id, "B")))
        assertEquals("look", composer.state.value.text)
        composer.removeQuote("own")
        s.send(composer, SendAvailability.Allowed)
        waitUntil("sent, nothing forwarded") { room("B").calls.any { it.startsWith("send:look") } }
        assertTrue(room("B").calls.none { "forwarding" in it })
    }

    @Test
    fun theForwardedMessagesAlsoGoFromWhatWaitsAsideAndFromASendUnderWay() {
        val aside = Composer()
        aside.type("draft")
        aside.addQuote(DRAFT.copy(rid = "A"))
        assertTrue(aside.beginEdit("e", "source", "source"))
        aside.dropForwarded()
        aside.cancelEdit()
        assertEquals("draft" to emptyList<QuoteDraft>(), aside.state.value.text to aside.state.value.quotes)
        val sending = Composer()
        sending.type("words")
        sending.addQuote(DRAFT.copy(rid = "A"))
        sending.addQuote(DRAFT.copy(id = "own"))
        sending.begin(SendAvailability.Allowed)!!
        sending.dropForwarded()
        sending.refused(text("app.error"))
        assertEquals("words" to listOf("own"), sending.state.value.text to sending.state.value.quotes.map { it.id })
    }

    // What is quoted, and what is kept

    @Test
    fun aForwardedMessageIsNoQuoteOfTheRoom() {
        val c = Composer()
        assertTrue(c.addQuote(DRAFT.copy(id = "own")))
        assertFalse("a quote alone sends nothing", c.state.value.canSend)
        assertTrue(c.addQuote(DRAFT.copy(rid = "A")))
        assertTrue(c.state.value.canSend)
        val out = c.begin(SendAvailability.Allowed)!!
        assertEquals(listOf("own"), out.quoting)
        assertEquals(listOf(ForwardedMessage("A", "m1")), out.forwarding)
        // A refused send gives them back, the room of each with them.
        c.refused(text("app.error"))
        assertEquals(listOf(null, "A"), c.state.value.quotes.map { it.rid })
        // No page of this room brings another room's message: nothing is loaded for it.
        val more = timeline(message("z", 9), more = true, from = 9)
        assertFalse(QuoteRules.needsOlder(more, listOf(DRAFT.copy(rid = "A"))))
        assertTrue(QuoteRules.needsOlder(more, listOf(DRAFT)))
    }

    @Test
    fun nothingOfItIsSavedPrintedOrLogged() = runBlocking<Unit> {
        val (pick, m) = picking()
        val nav = core.nav.value
        assertEquals(Screen.Room("${pick.serverId}", "A"), ScreenRules.decide(StartState.Started, SavedNav.of(nav).applyTo(NavState()), listOf(pick.serverId), AccountPhase.SignedIn, false))
        val opening = OpenTarget(pick.serverId, AppTarget.Room("B"), "B", 1, pick = pick)
        for (shown in listOf("$pick", "$nav", "${screen()}", "${SavedNav.of(nav)}", "$opening")) {
            assertFalse(SECRET in shown)
            assertFalse("Bob" in shown)
        }
        assertEquals(listOf("own"), DraftRules.quotesForSavedState(listOf(DRAFT.copy(rid = "A"), DRAFT.copy(id = "own"))).map { it.id })
        m.type("typed-words")
        m.search.state.await("the answer") { it.text == "typed-words" && !it.asking }
        core.pickRoom(pick, line(m))
        onScreen(pick.serverId, "B")
        assertTrue(logged.none { SECRET in it || "typed-words" in it })
        assertFalse(ui("PickRoom.kt").contains("rememberSaveable"))
    }

    /** The page takes the room's place, its field and rows as the app's other searches have them. */
    @Test
    fun thePageNamesItsFieldAndItsTitle() {
        val code = ui("PickRoom.kt")
        assertTrue(code.contains(".fieldHint(value.text, hint)"))
        assertTrue(code.contains("contentDescription = str(R.string.search_clear)"))
        assertTrue(code.contains("semantics { heading() }"))
        assertTrue(code.contains("if (m != null && state != null) OutcomeSayBy(m.outcome, state.first.text, null, PickRules.outcome(lines))"))
        assertTrue(ui("AppShell.kt").contains("is Screen.Pick -> key(PickRules.page(screen.pick)) { PickScreen(core, screen, padding) }"))
        assertTrue(ui("MessageActions.kt").contains("if (actions.chooseForward(open.id)) core.openPick("))
    }

    private fun ui(name: String): String = SourceGuard.stripComments(
        listOf("src/main", "app/src/main").map { java.io.File("$it/kotlin/io/github/sokolcloud/rustket/ui/$name") }.first { it.exists() }.readText(),
    )

    // Marked unread

    @Test
    fun aRoomMarkedUnreadIsLeftForTheListAfterTheCallWentOut() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val s = onScreen(id, "A")
        val row = message("m1", 5)
        room("A").publish(timeline(row))
        s.timeline.await("rows") { it?.rows?.size == 1 }
        room("A").actionsAnswer = { listOf(MessageAction.MARK_UNREAD) }
        s.actions.openMenu(row, MessageModels.of(row, null), hasText = false)
        s.actions.menu.await("filled") { (it as? MenuState.Open)?.entries != null }
        waitUntil("taken") { s.actions.choose(MenuItem.MARK_UNREAD) != null }
        assertEquals(Screen.Home(id), screen())
        core.session.await("the room closed") { it == null }
        waitUntil("its handle ended") { "detach" in room("A").calls }
        val calls = room("A").calls
        assertTrue("$calls", calls.indexOf("unread:m1") in 0 until calls.indexOf("detach"))
        assertTrue("never marked read on the way", calls.none { it.startsWith("read:") })
    }

    /** The answer is lost after the room was left: the sentence names the action and, on the room list, the room. */
    @Test
    fun aFailureAfterTheRoomWasLeftNamesTheRoom() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val s = onScreen(id, "A")
        // The row the list shows it with.
        core.accounts.value.single().openRowFlow.value = row("A", name = "general")
        val row = message("m1", 5)
        val fake = room("A")
        fake.publish(timeline(row))
        s.timeline.await("rows") { it?.rows?.size == 1 }
        fake.actionsAnswer = { listOf(MessageAction.MARK_UNREAD) }
        val answer = CompletableDeferred<Unit>()
        fake.markAnswer = { answer.await(); throw FfiException.Network("cut") }
        s.actions.openMenu(row, MessageModels.of(row, null), hasText = false)
        s.actions.menu.await("filled") { (it as? MenuState.Open)?.entries != null }
        waitUntil("taken") { s.actions.choose(MenuItem.MARK_UNREAD) != null }
        assertEquals(Screen.Home(id), screen())
        core.session.await("the room closed") { it == null }
        answer.complete(Unit)
        val said = core.messages.await("said") { it.isNotEmpty() }.single().text
        assertEquals(text("mobile.notice.in_room", "room" to "general", "text" to text("mobile.action.maybe_unread")), said)
    }

    @Test
    fun onlyTheRoomMarkedIsLeft() {
        val room = OpenRoom("S", "A")
        val nav = NavState(selected = "S", room = room, thread = OpenThread("S", "A", "T"))
        val left = ScreenRules.markedUnread(nav, room)
        assertNull(left.room)
        assertNull(left.thread)
        assertNotNull(ScreenRules.markedUnread(nav, OpenRoom("S", "B")).room)
    }

    private companion object {
        const val SECRET = "the-words-of-the-message"
        val DRAFT = QuoteDraft("m1", "Bob", SECRET, 5)
    }
}
