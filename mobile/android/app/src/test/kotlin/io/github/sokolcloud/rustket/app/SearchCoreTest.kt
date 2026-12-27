package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s search of a room's messages over a real `Rustket` and the REST stub, with the room
 * opened through `open_target` on a fake handle: the search asks the room's handle, a hit of the
 * room is revealed there with its time (no `locate`), Back returns to the same search as it was,
 * closing it ends it, the saved state holds its text and no hit.
 */
class SearchCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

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
            log = {},
            searchPauseMs = 20,
            messageSearchPauseMs = 20,
            startCalls = calls,
        )
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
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

    @Test
    fun theViewerGoesAlongTheRoomsPictures() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fun row(name: String, ts: Long) = message(name, ts, attachments = listOf(AttachmentFixtures.image(name = "secret $name")))
        fake.publish(timeline(row("m2", 2), row("m3", 3), more = true))
        a.view.await("view") { it.messages == 2 }
        val last = PictureRows.of(a.view.value, key, null, emptySet())!!.pictures[1].media
        core.openMedia(last)
        val turner = core.pictures.await("its way") { it != null }!!
        turner.state.await("its row") { it.canOlder }
        turner.turn(Turn.OLDER)
        assertEquals("m2", core.nav.value.media?.card)
        waitUntil("the older page asked for") { fake.calls.count { it == "older" } == 1 }

        // Which one of which message: no address and no name.
        val saved = core.savedNav()
        assertEquals(SavedPicture("m2", 0, PictureFrom.MESSAGES, 2), saved.picture)
        assertFalse(saved.picture.toString().contains("secret"))

        // A step waits for that page; saving the shown picture forgets it.
        fake.publish(timeline(row("m2", 2), row("m3", 3), more = true).copy(loadingBefore = true))
        turner.state.await("on its way") { it.older == OlderPictures.LOADING }
        turner.turn(Turn.OLDER)
        core.viewerFile.ask()

        // The page is there: the same way goes on.
        fake.publish(timeline(row("m1", 1), row("m2", 2), row("m3", 3)))
        turner.state.await("the whole number") { it.place == 2 to 3 }
        assertSame(turner, core.pictures.value)
        assertEquals("m2", core.nav.value.media?.card)
        turner.turn(Turn.OLDER)
        assertEquals("m1", core.nav.value.media?.card)
        assertEquals(1, fake.calls.count { it == "older" })

        core.back(screen())
        assertEquals(Screen.Room(id, "A"), screen())
        core.pictures.await("the way ended") { it == null }
        assertNull(core.savedNav().picture)
    }

    @Test
    fun aHitOfTheRoomIsRevealedThereAndBackReturnsToTheSameSearch() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5), message("n", 6)))
        a.view.await("view") { it.messages == 2 }
        val gate = CompletableDeferred<Unit>()
        fake.searchAnswer = { t, o ->
            gate.await()
            SearchPage(listOf(hit("m", text = "secret body of $t")), null.takeIf { o > 0u })
        }
        core.openMessageSearch(key)
        val m = core.messageSearch.await("the search") { it?.key == key }!!
        assertEquals(Screen.Search(id, "A"), screen())
        m.type("hello")
        waitUntil("asked the room's handle") { "search:hello|0" in fake.calls }
        gate.complete(Unit)
        m.state.await("hits") { it.loaded && it.hits.size == 1 }
        m.position = 0 to 7

        // A hit of the room: the room shows, its message is revealed at the hit's time.
        fake.revealAnswer = { _, _ -> Reveal.SHOWN }
        core.openSearchHit(key, m.state.value.hits.single()).join()
        assertEquals(Screen.Room(id, "A"), screen())
        assertEquals(OpenSearch(id, "A", front = false), core.nav.value.search)
        val request = a.scroll.await("scrolled to") { it != null }!!
        assertEquals(ScrollTarget.Row("m", newViewing = true), request.target)
        assertEquals(listOf("reveal:m|1000"), fake.calls.filter { it.startsWith("reveal:") || it.startsWith("locate:") })

        // The saved state: the text, never a hit.
        val saved = core.savedNav()
        assertEquals("hello", saved.searchText)
        assertFalse(saved.toString().contains("secret"))

        // Back: the same search, its text, hits and place as they were, nothing asked again.
        core.back(Screen.Room(id, "A"))
        assertEquals(Screen.Search(id, "A"), screen())
        assertSame(m, core.messageSearch.value)
        assertEquals("hello", m.state.value.text)
        assertEquals(listOf("m"), m.state.value.hits.map { it.messageId })
        assertEquals(0 to 7, m.position)
        assertEquals(1, fake.calls.count { it.startsWith("search:") })

        // Back closes it: the search ends, the room shows.
        core.back(Screen.Search(id, "A"))
        core.messageSearch.await("ended") { it == null }
        assertEquals(Screen.Room(id, "A"), screen())
        assertNull(core.nav.value.search)
        // Opened again: a new, empty search.
        core.openMessageSearch(key)
        val again = core.messageSearch.await("a new search") { it?.key == key }!!
        assertTrue(again !== m)
        assertEquals("", again.state.value.text)
    }

    @Test
    fun theSearchOfEveryRoomOpensWithTheTextAndAnotherWorkspaceEndsIt() = runBlocking<Unit> {
        val id = signedIn()
        // The room list's "Search messages": the screen with the text in its field (the handle opens
        // only when the screen is shown, so nothing is asked here).
        core.openSearchAll(id, "needle")
        val m = core.searchAll.await("the search") { it?.serverId == id }!!
        assertEquals(Screen.SearchAll(id), screen())
        assertEquals("needle", m.state.value.text)
        assertFalse(m.takeFocus())
        // Another workspace: the search ends.
        core.select("another")
        core.searchAll.await("ended") { it == null }
        assertNull(core.nav.value.searchAll)
        m.type("more")
        assertEquals("needle", m.state.value.text)
    }

    @Test
    fun theRoomTappedInTheListClosesItsSearch() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openMessageSearch(key)
        core.messageSearch.await("the search") { it?.key == key }
        assertEquals(Screen.Search(id, "A"), screen())
        core.openRoom(id, row("A"))
        core.messageSearch.await("ended") { it == null }
        assertNull(core.nav.value.search)
        assertEquals(Screen.Room(id, "A"), screen())
    }

    @Test
    fun closingTheSearchCancelsItsRunningCall() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openMessageSearch(key)
        val m = core.messageSearch.await("the search") { it?.key == key }!!
        val gate = CompletableDeferred<SearchPage>()
        val cancelled = CompletableDeferred<Unit>()
        room("A").searchAnswer = { _, _ ->
            try {
                gate.await()
            } catch (e: kotlinx.coroutines.CancellationException) {
                cancelled.complete(Unit)
                throw e
            }
        }
        m.type("x")
        waitUntil("asked") { "search:x|0" in room("A").calls }
        // Back from the search: it ends, and its running call with it.
        core.back(Screen.Search(id, "A"))
        core.messageSearch.await("ended") { it == null }
        kotlinx.coroutines.withTimeout(10_000) { cancelled.await() }
        gate.complete(SearchPage(listOf(hit("late")), null))
        assertFalse(m.state.value.loaded)
    }

    /** The header's reason reaches the search, the files and the thread list on screen, and its end too. */
    @Test
    fun theRoomsWordOnSearchingReachesItsScreens() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val plain = timeline(message("m", 5))
        fun says(why: SearchBlock?, version: ULong) = room("A").publish(
            plain.copy(version = version, header = plain.header.copy(encryption = plain.header.encryption.copy(search = why))),
        )
        says(null, 1uL)
        core.openMessageSearch(key)
        val m = core.messageSearch.await("the search") { it?.key == key }!!
        m.type("hello")
        assertEquals("hello", core.savedNav().searchText)
        says(SearchBlock.UNKNOWN, 2uL)
        m.state.await("said") { it.block == SearchBlock.UNKNOWN }
        // Words that wait are not written out.
        assertEquals("", core.savedNav().searchText)
        says(SearchBlock.ENCRYPTED, 3uL)
        m.state.await("said") { it.block == SearchBlock.ENCRYPTED && it.text.isEmpty() }
        says(null, 4uL)
        m.state.await("the field again") { it.block == null }
        core.back(Screen.Search(id, "A"))

        // A room that answers none ends its screen.
        room("A").threadListAnswer = { filter, text, observer -> FakeList(filter, text, observer) }
        core.openThreadList(key, ThreadQuery())
        val list = core.threadListSession.await("the thread list") { it != null }!!
        says(SearchBlock.ASKS, 5uL)
        list.state.await("said") { it.block == SearchBlock.ASKS }
        says(null, 6uL)
        list.state.await("the field again") { it.block == null }
        core.back(Screen.ThreadList(id, "A"))

        core.openDetails(key)
        core.openPanel(key, PanelKind.FILES)
        val panel = PanelKey(key, PanelKind.FILES)
        val files = core.panels.await("the files") { panel in it }[panel] as Pager<*>
        says(SearchBlock.ENCRYPTED, 7uL)
        files.state.await("said") { it.block == SearchBlock.ENCRYPTED }
        says(null, 8uL)
        files.state.await("the field again") { it.block == null }
    }

    /** The yes given on the search page goes to the room's handle once, and the header's word brings the field back. */
    @Test
    fun theYesOnTheSearchPageBringsTheFieldBack() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val plain = timeline(message("m", 5))
        fun says(why: SearchBlock?, version: ULong) = room("A").publish(
            plain.copy(version = version, header = plain.header.copy(encryption = plain.header.encryption.copy(search = why))),
        )
        says(null, 1uL)
        core.openMessageSearch(key)
        val m = core.messageSearch.await("the search") { it?.key == key }!!
        m.type("hello")
        says(SearchBlock.ASKS_HERE, 2uL)
        m.state.await("said") { it.block == SearchBlock.ASKS_HERE && it.text.isEmpty() }
        val gate = CompletableDeferred<Unit>()
        room("A").agreeAnswer = {
            gate.await()
            says(null, 3uL)
        }
        val session = core.session.value!!
        assertEquals(key, session.key)
        session.writeUnencrypted(UnencryptedReason.ROOM_OFF)
        session.writeUnencrypted(UnencryptedReason.ROOM_OFF)
        gate.complete(Unit)
        m.state.await("the field again") { it.block == null }
        session.agreeing.await("answered") { !it }
        assertEquals(1, room("A").calls.count { it == "agree:ROOM_OFF" })
        m.type("again")
        waitUntil("asked") { "search:again|0" in room("A").calls }
    }
}
