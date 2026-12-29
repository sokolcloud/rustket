package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.WAIT_MS
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.StartedDiscussion
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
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
 * [AppCore]'s room details over a real `Rustket` and the REST stub, with the rooms on fake
 * handles: the details read on the room's handle and again for a new digest, hide and leave
 * closing the room's screens (no "no longer available" after one's own leave, "You left the
 * room" in either order of the room's end and the answer, a later removal said), an action that
 * outlives its screen, a list's message shown in the room and Back to the same list, a list's
 * call ended with its screen, a list restored behind its room asking only in front, a search and
 * a list under another room coming back as they were, the room list's sheet on a handle of its
 * own (opened again by Retry, a failure said in it), the details' place kept, the saved state.
 */
class DetailsCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val sheetRooms = ConcurrentHashMap<String, FakeRoom>()
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun openRoom(account: Account, rid: String, observer: RoomObserver): RoomHandle {
            sheetOpens.incrementAndGet()
            if (sheetFails.getAndUpdate { if (it > 0) it - 1 else 0 } > 0) throw FfiException.Network("down")
            return sheetRooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }.also { it.observer = observer }
        }
    }

    /** The sheet's opens asked, and how many of the next ones fail. */
    private val sheetOpens = AtomicInteger()
    private val sheetFails = AtomicInteger()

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
        // What the core does with a sign-in comes after its state: only then a saved form is this user's.
        waitUntil("whose forms") { core.draftsOwner(entry.serverId) != null }
        return entry.serverId
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    private suspend fun details(key: OpenRoom): RoomDetailsModel =
        core.panels.await("the details") { it[PanelKey(key, PanelKind.DETAILS)] != null }[PanelKey(key, PanelKind.DETAILS)] as RoomDetailsModel

    @Test
    fun theDetailsAreReadOnTheRoomsHandleAndAgainForANewDigest() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5)))
        a.view.await("view") { it.messages == 1 }
        fake.detailsAnswer = { roomDetails(topic = "first") }
        core.openDetails(key)
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        val d = details(key)
        d.state.await("read") { it.details?.topic == "first" }
        // Another digest: read again; the same one: not.
        fake.detailsAnswer = { roomDetails(topic = "second") }
        val t = timeline(message("m", 5))
        fake.publish(t.copy(version = 2u, header = t.header.copy(detailsDigest = 42u)))
        d.state.await("read again") { it.details?.topic == "second" }
        val reads = fake.calls.count { it == "details" }
        fake.publish(t.copy(version = 3u, header = t.header.copy(detailsDigest = 42u)))
        // A timeline with nothing new for the details: no read (a fixed wait bounds the window).
        Thread.sleep(200)
        assertEquals(reads, fake.calls.count { it == "details" })
        // Back: the room; the model ends.
        core.back(screen())
        core.panels.await("ended") { it.isEmpty() }
        assertEquals(Screen.Room(id, "A"), screen())
    }

    @Test
    fun hidingClosesTheRoomsScreensAndLeavingSaysItLeft() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        val gate = CompletableDeferred<Unit>()
        room("A").actionAnswer = { gate.await() }
        d.run(RoomAction.HIDE)
        waitUntil("hide asked") { "hide" in room("A").calls }
        // Not closed before the facade answers.
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        gate.complete(Unit)
        core.nav.await("the room closed") { it.room == null }
        assertEquals(Screen.Home(id), screen())
        waitUntil("detached") { "detach" in room("A").calls }
        assertTrue(core.messages.value.any { it.text == text("room_panel.hidden_ok") })

        // Leave: the facade ends the room's handles before it answers.
        core.openTarget(id, AppTarget.Room("B"), "B")
        onScreen(id, "B")
        val keyB = OpenRoom(id, "B")
        core.openDetails(keyB)
        val db = details(keyB)
        db.state.await("read") { it.details != null }
        room("B").actionAnswer = { room("B").observer!!.onClosed(RoomClosedReason.GONE) }
        db.run(RoomAction.LEAVE)
        core.nav.await("B closed") { it.room == null }
        waitUntil("said") { core.messages.value.any { it.text == text("room_panel.left_ok") } }
        assertFalse(core.messages.value.any { it.text == text("mobile.room.closed_gone") })
    }

    private fun said(t: io.github.sokolcloud.rustket.ffi.LocalizedText) = core.messages.value.count { it.text == t }

    @Test
    fun aLeaveAnsweredBeforeTheRoomsEndLetsALaterRemovalBeSaid() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        details(key).state.await("read") { it.details != null }
        // The answer comes and the room's screens close before its end is handled.
        room("A").actionAnswer = {}
        details(key).run(RoomAction.LEAVE)
        core.nav.await("closed") { it.room == null }
        waitUntil("left said") { said(text("room_panel.left_ok")) == 1 }
        // Later the user is in the room again and someone removes them: that is said.
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        room("A").observer!!.onClosed(RoomClosedReason.GONE)
        core.nav.await("closed again") { it.room == null }
        waitUntil("the removal said") { said(text("mobile.room.closed_gone")) == 1 }
    }

    /** Once a left room's screens are closed its next end is said, also while the rest of the leave still runs. */
    @Test
    fun aRemovalIsSaidWhileTheLeaveBeforeItStillClosesTheSheet() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        details(key).state.await("read") { it.details != null }
        core.openRoomSheet(id, row("A"))
        core.roomSheet.await("the sheet") { it != null }!!.model.state.await("read") { it.details != null }
        // The leave's own thread stops where it closes the room list's sheet of the room.
        val closing = CountDownLatch(1)
        val go = CountDownLatch(1)
        sheetRooms["A"]!!.detachAnswer = {
            closing.countDown()
            go.await(WAIT_MS, TimeUnit.MILLISECONDS)
        }
        try {
            details(key).run(RoomAction.LEAVE)
            core.nav.await("closed") { it.room == null }
            assertTrue(closing.await(WAIT_MS, TimeUnit.MILLISECONDS))
            core.openTarget(id, AppTarget.Room("A"), "A")
            onScreen(id, "A")
            room("A").observer!!.onClosed(RoomClosedReason.GONE)
            waitUntil("the removal said") { said(text("mobile.room.closed_gone")) == 1 }
        } finally {
            go.countDown()
        }
    }

    @Test
    fun aLeaveIsSaidAlsoWhenTheRoomsEndClosedItsScreenFirst() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "B")
        core.openTarget(id, AppTarget.Room("B"), "B")
        onScreen(id, "B")
        core.openDetails(key)
        details(key).state.await("read") { it.details != null }
        // The room's end is handled (its screens and the details' model closed) before the answer.
        room("B").actionAnswer = {
            room("B").observer!!.onClosed(RoomClosedReason.GONE)
            core.panels.first { PanelKey(key, PanelKind.DETAILS) !in it }
            // Its model is closed just after it leaves the map: give that time (the answer may come later at any speed).
            delay(200)
        }
        details(key).run(RoomAction.LEAVE)
        waitUntil("left said") { said(text("room_panel.left_ok")) == 1 }
        assertNull(core.nav.value.room)
        assertEquals(0, said(text("mobile.room.closed_gone")))
    }

    /** The room list beside an open room: its sheet leaves or deletes that room as the room's own details do. */
    @Test
    fun aRoomEndedFromTheListsSheetIsNotSaidAsGoneButALaterRemovalIs() = runBlocking<Unit> {
        val id = signedIn()
        for ((n, action) in listOf(RoomAction.LEAVE, RoomAction.DELETE).withIndex()) {
            val rid = "S$n"
            core.openTarget(id, AppTarget.Room(rid), rid)
            onScreen(id, rid)
            core.openRoomSheet(id, row(rid))
            val sheet = core.roomSheet.await("the sheet") { it != null }!!
            sheet.model.state.await("read") { it.details != null }
            // The room's end is handled before the answer.
            sheetRooms[rid]!!.actionAnswer = {
                room(rid).observer!!.onClosed(RoomClosedReason.GONE)
                core.nav.await("closed") { it.room == null }
            }
            sheet.model.run(action)
            waitUntil("$action said") { said(DetailsRules.done(action)!!) == 1 }
            core.roomSheet.await("the sheet closed") { it == null }
            assertEquals("$action", n, said(text("mobile.room.closed_gone")))
            // The user is in the room again and someone removes them.
            core.openTarget(id, AppTarget.Room(rid), rid)
            onScreen(id, rid)
            room(rid).observer!!.onClosed(RoomClosedReason.GONE)
            waitUntil("the removal said") { said(text("mobile.room.closed_gone")) == n + 1 }
            core.nav.await("closed again") { it.room == null }
        }
    }

    @Test
    fun aHideGoesOnWhenTheDetailsAreLeftAndClosesTheRoom() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        val gate = CompletableDeferred<Unit>()
        room("A").actionAnswer = { gate.await() }
        d.run(RoomAction.HIDE)
        waitUntil("hide asked") { "hide" in room("A").calls }
        // Back while it runs: the details close; the hide does not.
        core.back(screen())
        core.panels.await("the details closed") { it.isEmpty() }
        assertEquals(Screen.Room(id, "A"), screen())
        gate.complete(Unit)
        core.nav.await("the room closed") { it.room == null }
        waitUntil("said") { said(text("room_panel.hidden_ok")) == 1 }
        assertEquals(1, room("A").calls.count { it == "hide" })
    }

    @Test
    fun aRefusedLeaveKeepsTheRoomWithItsSentence() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        room("A").actionAnswer = { throw FfiException.Refused(Refusal.LAST_OWNER) }
        d.run(RoomAction.LEAVE)
        waitUntil("said") { core.messages.value.any { it.text == text("mobile.refusal.last_owner") } }
        d.state.await("idle") { it.busy == null }
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        // The room is still the user's: a later end from elsewhere is said as ever.
        room("A").observer!!.onClosed(RoomClosedReason.GONE)
        waitUntil("said gone") { core.messages.value.any { it.text == text("mobile.room.closed_gone") } }
    }

    /** Sends `/leave` from [s]'s composer; the facade says it is a command, [answer] is its run. */
    private fun command(s: RoomSession, fake: FakeRoom, answer: suspend (String) -> Unit) {
        fake.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        fake.commandAnswer = answer
        s.composer.type("/leave")
        s.send(s.composer, SendAvailability.Allowed)
    }

    @Test
    fun aRoomEndedByItsOwnCommandSaysNothingInEitherOrder() = runBlocking<Unit> {
        val id = signedIn()
        for ((rid, before) in listOf("A" to true, "B" to false)) {
            core.openTarget(id, AppTarget.Room(rid), rid)
            val s = onScreen(id, rid)
            val fake = room(rid)
            // `/leave`: the facade ends the room's handles before or just after the command's `Ok`.
            command(s, fake) { if (before) fake.observer!!.onClosed(RoomClosedReason.GONE) }
            waitUntil("ran") { "command answered:/leave" in fake.calls }
            if (!before) fake.observer!!.onClosed(RoomClosedReason.GONE)
            core.nav.await("$rid closed") { it.room == null }
            // A window in which the end would be said.
            delay(300)
            assertEquals(0, said(text("mobile.room.closed_gone")))
        }
    }

    @Test
    fun aFailedCommandLetsALaterEndBeSaid() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val s = onScreen(id, "A")
        val fake = room("A")
        command(s, fake) { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        s.composer.state.await("refused") { !it.sending && it.error != null }
        // Someone else removes the user: said as ever.
        fake.observer!!.onClosed(RoomClosedReason.GONE)
        waitUntil("said gone") { said(text("mobile.room.closed_gone")) == 1 }
    }

    @Test
    fun aListsMessageIsShownInTheRoomAndBackReturnsToTheSameList() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5)))
        a.view.await("view") { it.messages == 1 }
        fake.listAnswer = { kind, _ -> if (kind == MessageListKind.PINNED) SearchPage(listOf(hit("m")), null) else SearchPage(emptyList(), null) }
        core.openDetails(key)
        details(key)
        core.openPanel(key, PanelKind.PINNED)
        assertEquals(Screen.Panel(id, "A", PanelKind.PINNED), screen())
        val list = core.panels.await("the list") { it[PanelKey(key, PanelKind.PINNED)] != null }[PanelKey(key, PanelKind.PINNED)] as MessageSearch
        list.state.await("hits") { it.loaded && it.hits.size == 1 }
        assertEquals(listOf("list:PINNED|0"), fake.calls.filter { it.startsWith("list:") })
        list.position = 0 to 3
        fake.revealAnswer = { _, _ -> Reveal.SHOWN }
        core.openListHit(key, list.state.value.hits.single()).join()
        assertEquals(Screen.Room(id, "A"), screen())
        a.scroll.await("scrolled to") { it != null }
        waitUntil("revealed") { "reveal:m|1000" in fake.calls }
        assertEquals(listOf("reveal:m|1000"), fake.calls.filter { it.startsWith("reveal:") || it.startsWith("locate:") })
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.PINNED), screen())
        assertSame(list, core.panels.value[PanelKey(key, PanelKind.PINNED)])
        assertEquals(0 to 3, list.position)
        assertEquals(1, fake.calls.count { it.startsWith("list:") })
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        core.panels.await("the list ended") { PanelKey(key, PanelKind.PINNED) !in it }
    }

    @Test
    fun aListsCallEndsWhenItsScreenIsLeft() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val cancelled = AtomicBoolean(false)
        val never = CompletableDeferred<Unit>()
        room("A").listAnswer = { _, _ ->
            try {
                never.await()
            } catch (e: CancellationException) {
                cancelled.set(true)
                throw e
            }
            SearchPage(emptyList(), null)
        }
        core.openDetails(key)
        details(key)
        core.openPanel(key, PanelKind.PINNED)
        waitUntil("asked") { "list:PINNED|0" in room("A").calls }
        // Back: the list's model ends and its call with it.
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        waitUntil("the call cancelled") { cancelled.get() }
    }

    @Test
    fun aListRestoredBehindItsRoomAsksOnlyInFront() = runBlocking<Unit> {
        for (kind in listOf(PanelKind.PINNED, PanelKind.FILES)) {
            val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
            val fresh = AppCore(r, debug = false, clock = { 0L }, log = {})
            val room = OpenRoom("x", "A")
            // A process death while a message of the list was shown in the room.
            fresh.restoreNav(SavedNav("x", room, null, panels = OpenPanels("x", "A", listOf(PanelKind.DETAILS, kind), front = false)))
            fresh.launch()
            // As an activity's start: the core starts suspended (a process may be started for a push).
            fresh.toForeground()
            @Suppress("UNCHECKED_CAST")
            val list = fresh.panels.await("$kind made") { it[PanelKey(room, kind)] != null }[PanelKey(room, kind)] as Pager<Any>
            // Behind the room: nothing asked (a fixed wait bounds the window).
            Thread.sleep(200)
            assertFalse("$kind asked behind", list.state.value.loading)
            // In front: asked (the room has no session here, so the page stays asked).
            fresh.back(Screen.Room("x", "A"))
            list.state.await("$kind asked in front") { it.loading }
        }
    }

    @Test
    fun theDetailsKeepTheirPlaceUnderAnEntry() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        // The screen keeps where its list was; Files over it, then Back.
        d.position = 7 to 12
        core.openPanel(key, PanelKind.FILES)
        core.panels.await("the files") { PanelKey(key, PanelKind.FILES) in it }
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        assertSame(d, core.panels.value[PanelKey(key, PanelKind.DETAILS)])
        assertEquals(7 to 12, d.position)
    }

    @Test
    fun aSearchUnderAnotherRoomComesBackAsItWas() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5)))
        a.view.await("view") { it.messages == 1 }
        fake.searchAnswer = { _, _ -> SearchPage(listOf(hit("m")), null) }
        core.openMessageSearch(key)
        val m = core.messageSearch.await("the search") { it?.key == key }!!
        m.type("hello")
        m.state.await("hits") { it.loaded && it.hits.size == 1 }
        core.openSearchHit(key, m.state.value.hits.single()).join()
        // A link in the shown message opens B over A.
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        onScreen(id, "B")
        core.messageSearch.await("not B's") { it == null }
        assertEquals("hello", core.savedNav().layers.single().searchText)
        // Back: A as it was, then its search, the same model.
        core.back(Screen.Room(id, "B"))
        onScreen(id, "A")
        core.back(Screen.Room(id, "A"))
        assertEquals(Screen.Search(id, "A"), screen())
        assertSame(m, core.messageSearch.await("back") { it != null })
        assertEquals(1, fake.calls.count { it.startsWith("search:") })
    }

    @Test
    fun theRoomListsSheetUsesAHandleOfItsOwn() = runBlocking<Unit> {
        val id = signedIn()
        core.openRoomSheet(id, row("S"))
        val sheet = core.roomSheet.await("the sheet") { it != null }!!
        sheet.model.state.await("read") { it.details != null }
        val fake = sheetRooms["S"]!!
        assertEquals(listOf("details"), fake.calls.filter { it == "details" })
        // Hidden: the sheet closes, its handle is detached.
        sheet.model.run(RoomAction.HIDE)
        core.roomSheet.await("closed") { it == null }
        waitUntil("detached") { "detach" in fake.calls }
        assertEquals(1, fake.calls.count { it == "hide" })
        // Closed by the user: detached once.
        core.openRoomSheet(id, row("T"))
        core.roomSheet.await("the sheet") { it?.key == OpenRoom(id, "T") }!!.model.state.await("read") { it.details != null }
        core.closeRoomSheet()
        waitUntil("T detached") { sheetRooms["T"]!!.calls.contains("detach") }
        assertEquals(1, sheetRooms["T"]!!.calls.count { it == "detach" })
    }

    /**
     * "Mute" in the room list's sheet: shown at once, sent on a handle of its own, so that a change
     * waiting behind another goes out also when the sheet was closed meanwhile; a refusal is taken
     * back and said, in the sheet while it is open, else as a notice.
     */
    @Test
    fun muteFromTheSheetOutlivesIt() = runBlocking<Unit> {
        val id = signedIn()
        val fake = FakeRoom().apply { roomId = "S" }
        sheetRooms["S"] = fake
        var held = roomNotifications()
        fake.detailsAnswer = { roomDetails(notifications = held) }
        val sent = CopyOnWriteArrayList<RoomNotificationsChanges>()
        val gate = CompletableDeferred<Unit>()
        fake.notifyAnswer = { c ->
            sent += c
            if (sent.size == 1) gate.await()
            held = NotifyRules.over(held, c)
        }
        core.openRoomSheet(id, row("S"))
        val sheet = core.roomSheet.await("the sheet") { it != null }!!
        val m = sheet.model
        val shown = m.state.await("read") { it.details != null }.notifications!!
        assertEquals(text("mobile.room_notify.mute"), NotifyRules.menuLabel(shown))
        m.notify(NotifyRules.menuChange(shown))
        assertFalse(m.state.value.notifications!!.on)
        assertEquals(text("mobile.room_notify.unmute"), NotifyRules.menuLabel(m.state.value.notifications!!))
        waitUntil("asked") { sent.size == 1 }
        m.notify(RoomNotificationsChanges(phones = PhoneAlert.MENTIONS))
        core.closeRoomSheet()
        gate.complete(Unit)
        waitUntil("both sent") { sent.size == 2 }
        assertEquals(listOf(RoomNotificationsChanges(on = false), RoomNotificationsChanges(phones = PhoneAlert.MENTIONS)), sent.toList())
        // Each handle opened is detached: the sheet's and one for each change.
        waitUntil("detached") { fake.calls.count { it == "detach" } == 3 }
        assertEquals(3, sheetOpens.get())

        fake.notifyAnswer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        core.openRoomSheet(id, row("S"))
        val next = core.roomSheet.await("the next sheet") { it != null }!!
        next.model.state.await("read") { it.notifications?.on == false }
        next.model.notify(RoomNotificationsChanges(on = true))
        next.model.state.await("said") { it.failure == text("admin.not_allowed") && it.notifications?.on == false }
        assertEquals(0, said(text("admin.not_allowed")))
    }

    /** The page is part of the details (their model): Back returns to them; restored, it is there again. */
    @Test
    fun theNotificationsOpenOverTheDetails() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        room("A").detailsAnswer = { roomDetails(notifications = roomNotifications()) }
        core.openDetails(key)
        details(key).state.await("read") { it.notifications != null }
        core.openPanel(key, DetailsRules.panel(DetailsEntry.NOTIFICATIONS)!!)
        assertEquals(Screen.Panel(id, "A", PanelKind.NOTIFICATIONS), screen())
        assertEquals(setOf(PanelKey(key, PanelKind.DETAILS)), core.panels.value.keys)
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
    }

    @Test
    fun theSheetsRetryOpensItsHandleAgain() = runBlocking<Unit> {
        val id = signedIn()
        sheetFails.set(1)
        core.openRoomSheet(id, row("S"))
        val sheet = core.roomSheet.await("the sheet") { it != null }!!
        sheet.model.state.await("failed") { it.error != null }
        assertEquals(1, sheetOpens.get())
        sheet.retry()
        sheet.model.state.await("read") { it.details != null && it.error == null }
        assertEquals(2, sheetOpens.get())
        assertEquals(1, sheetRooms["S"]!!.calls.count { it == "details" })
    }

    @Test
    fun aFailureFromTheSheetIsSaidInTheSheet() = runBlocking<Unit> {
        val id = signedIn()
        core.openRoomSheet(id, row("S"))
        val sheet = core.roomSheet.await("the sheet") { it != null }!!
        sheet.model.state.await("read") { it.details != null }
        sheetRooms["S"]!!.actionAnswer = { throw FfiException.Refused(Refusal.LAST_OWNER) }
        sheet.model.run(RoomAction.LEAVE)
        // Its line in the sheet, which stays open with its actions usable; no notice under it.
        sheet.model.state.await("said") { it.failure == text("mobile.refusal.last_owner") && it.busy == null }
        assertSame(sheet, core.roomSheet.value)
        assertEquals(0, said(text("mobile.refusal.last_owner")))
        // Closed by the user: the next sheet starts without it.
        core.closeRoomSheet()
        core.openRoomSheet(id, row("S"))
        val next = core.roomSheet.await("the next sheet") { it != null }!!
        assertNull(next.model.state.await("read") { it.details != null }.failure)
    }

    @Test
    fun aHideAnsweredInTheBackgroundStillClosesTheRoomAndSaysIt() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        val held = CompletableDeferred<Unit>()
        room("A").actionAnswer = { held.await() }
        d.run(RoomAction.HIDE)
        waitUntil("hide asked") { "hide" in room("A").calls }
        // Home while the request runs: its answer finds the account suspended.
        core.lifecycle.background()
        core.accounts.value.single().timed.await("suspended") { it.snapshot.phase == AccountPhase.Suspended }
        held.complete(Unit)
        core.nav.await("the hidden room's screens closed") { it.room == null }
        waitUntil("said") { said(text("room_panel.hidden_ok")) == 1 }
    }

    @Test
    fun anUnexpectedExceptionLeavesTheRoomsActionsUsable() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.openDetails(key)
        val d = details(key)
        d.state.await("read") { it.details != null }
        // Not the facade's exception: a panic in the core surfaces as one.
        val held = CompletableDeferred<Unit>()
        room("A").actionAnswer = {
            held.await()
            throw IllegalStateException("not the facade's")
        }
        d.run(RoomAction.FAVORITE)
        d.state.await("busy") { it.busy == RoomAction.FAVORITE }
        held.complete(Unit)
        d.state.await("the room's actions usable again") { it.busy == null }
        room("A").actionAnswer = {}
        d.run(RoomAction.HIDE)
        waitUntil("the next action runs") { "hide" in room("A").calls }
    }

    @Test
    fun theSavedStateKeepsThePanelsByKind() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        room("A").detailsAnswer = { roomDetails(name = "secret name", topic = "secret topic") }
        core.openDetails(key)
        details(key).state.await("read") { it.details != null }
        core.openPanel(key, PanelKind.FILES)
        val saved = core.savedNav()
        assertEquals(OpenPanels(id, "A", listOf(PanelKind.DETAILS, PanelKind.FILES)), saved.panels)
        assertFalse(saved.toString().contains("secret"))
    }

    private suspend fun form(key: PanelKey): DiscussionForm =
        (core.panels.await("the form") { it[key] != null }[key] as DiscussionForm).also { f -> f.state.await("its draft") { it.draft != null } }

    @Test
    fun aDiscussionStartedFromTheListOpensOverItAndBackReturnsToTheListReadAgain() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val fake = room("A")
        fake.detailsAnswer = { roomDetails(discussions = true, startDiscussion = true) }
        core.openDetails(key)
        core.openPanel(key, PanelKind.DISCUSSIONS)
        waitUntil("the list") { "discussions:0" in fake.calls }
        core.openPanel(key, PanelKind.START_DISCUSSION)
        val f = form(PanelKey(key, PanelKind.START_DISCUSSION))
        assertTrue("draft:null" in fake.calls)
        f.name("plan")
        fake.discussionsAnswer = { io.github.sokolcloud.rustket.ffi.DiscussionsPage(listOf(discussionRow("D")), 1u, null) }
        f.create()
        onScreen(id, "D")
        assertEquals(1, fake.calls.count { it == "start" })
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DISCUSSIONS), screen())
        @Suppress("UNCHECKED_CAST")
        val list = core.panels.value[PanelKey(key, PanelKind.DISCUSSIONS)] as DiscussionsModel
        list.state.await("the new one in it") { s -> s.hits.map { it.rid } == listOf("D") }
        // The details name the room a discussion belongs to: it opens over it, or comes to the front when it is under it.
        core.openFrom(OpenRoom(id, "A"), "P", "Parent")
        onScreen(id, "P")
        core.back(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DISCUSSIONS), screen())
    }

    @Test
    fun aDiscussionStartedFromAMessageOpensOverTheRoomAndALeftFormOpensNothing() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val fake = room("A")
        fake.draftAnswer = { discussionDraft("words of $it") }
        core.startDiscussion(key, "m1")
        assertEquals(Screen.Panel(id, "A", PanelKind.START_DISCUSSION, "m1"), screen())
        val left = form(PanelKey(key, PanelKind.START_DISCUSSION, "m1"))
        assertEquals("words of m1", left.state.value.name)
        // Its fields are what the saved state keeps.
        assertEquals("words of m1", core.savedNav().discussion?.name)
        val gate = CompletableDeferred<Unit>()
        fake.startAnswer = { gate.await(); StartedDiscussion("D", null, emptyList()) }
        left.create()
        waitUntil("asked") { "start" in fake.calls }
        core.back(screen())
        assertEquals(Screen.Room(id, "A"), screen())
        gate.complete(Unit)
        // A window in which it would open.
        delay(300)
        assertEquals(Screen.Room(id, "A"), screen())
        fake.startAnswer = { StartedDiscussion("E", null, emptyList()) }
        core.startDiscussion(key, "m2")
        val f = form(PanelKey(key, PanelKind.START_DISCUSSION, "m2"))
        assertEquals("words of m2", f.state.value.name)
        f.create()
        onScreen(id, "E")
        core.back(screen())
        assertEquals(Screen.Room(id, "A"), screen())
    }

    @Test
    fun wordsTheDiscussionDoesNotHaveComeIntoItsComposer() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        // Something is typed there already.
        core.composer(OpenRoom(id, "D")).type("before")
        for ((rid, words) in listOf("D" to "before\nhello", "E" to "hello")) {
            room("A").startAnswer = { StartedDiscussion(rid, it.firstMessage, emptyList()) }
            core.startDiscussion(key, "m-$rid")
            val f = form(PanelKey(key, PanelKind.START_DISCUSSION, "m-$rid"))
            f.name("plan")
            f.first("hello")
            f.create()
            val session = onScreen(id, rid)
            assertEquals(words, session.composer.state.value.text)
            core.back(screen())
        }
    }

    @Test
    fun wordsOfAFormThatWasLeftAreTheDiscussionsDraftAtOnce() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val there = sheetRooms.getOrPut("D") { FakeRoom().apply { roomId = "D" } }
        there.coreDraft = "before"
        val gate = CompletableDeferred<Unit>()
        room("A").startAnswer = { gate.await(); StartedDiscussion("D", it.firstMessage, emptyList()) }
        core.startDiscussion(key, "m")
        val f = form(PanelKey(key, PanelKind.START_DISCUSSION, "m"))
        f.name("plan")
        f.first("hello")
        f.create()
        waitUntil("asked") { "start" in room("A").calls }
        core.back(screen())
        gate.complete(Unit)
        waitUntil("the core has them") { there.drafts.toList() == listOf("before\nhello") }
        waitUntil("its handle is gone") { "detach" in there.calls }
        assertEquals("before\nhello", core.draft(OpenRoom(id, "D")))
        assertTrue(core.draftTold(OpenRoom(id, "D")))
        assertEquals(Screen.Room(id, "A"), screen())
    }

    @Test
    fun aFormOpenBeforeItsAccountIsLoadedIsFilledInOnceItIs() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val fake = room("A")
        fake.draftAnswer = { throw FfiException.NotConnected() }
        // The list of the test's own from here on.
        val entry = core.accounts.value.single()
        entry.watcher.cancel()
        val list = entry.view.value
        entry.viewFlow.value = list.copy(loaded = false)
        core.startDiscussion(key, "m")
        waitUntil("asked") { "draft:m" in fake.calls }
        val at = PanelKey(key, PanelKind.START_DISCUSSION, "m")
        val f = core.panels.await("the form") { it[at] != null }[at] as DiscussionForm
        // A window in which it would give up or ask again without a reason.
        delay(600)
        assertNull(f.state.value.draftError)
        assertEquals(1, fake.calls.count { it == "draft:m" })
        fake.draftAnswer = { discussionDraft("words of $it") }
        entry.viewFlow.value = list.copy(loaded = true)
        assertEquals("words of m", f.state.await("its draft") { it.draft != null }.name)
    }

    @Test
    fun aRestoredFormHasThePersonsWords() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val fresh = AppCore(r, debug = false, clock = { 0L }, log = {}, startCalls = calls)
        fresh.restoreNav(
            SavedNav(
                id, key, null,
                panels = OpenPanels(id, "A", listOf(PanelKind.START_DISCUSSION), about = "m"),
                discussion = DiscussionFields("mine", listOf(Chosen("bob", "Bob")), "hello"),
                user = "u",
            ),
        )
        fresh.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        fresh.toForeground()
        val at = PanelKey(key, PanelKind.START_DISCUSSION, "m")
        val f = fresh.panels.await("the form") { it[at] != null }[at] as DiscussionForm
        assertEquals(DiscussionFields("mine", listOf(Chosen("bob", "Bob")), "hello"), f.fields())
        // And stay in what is saved next.
        assertEquals(f.fields(), fresh.savedNav().discussion)
        assertEquals("m", fresh.savedNav().panels?.about)
    }

    /** The account's list with the rooms A and [rid] in it, newer than what the facade publishes of its own. */
    private fun listed(rid: String) {
        val rooms = setOf("A", rid).map { row(it) }.toTypedArray()
        core.accounts.value.single().flows.onRoomList(snapshot(listRevision++, "", section("s", *rooms)))
    }

    private var listRevision = 1_000uL

    private suspend fun written(id: String): DiscussionForm {
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.startDiscussion(key, "m")
        val f = form(PanelKey(key, PanelKind.START_DISCUSSION, "m"))
        f.first("the words")
        assertEquals(Screen.Panel(id, "A", PanelKind.START_DISCUSSION, "m"), screen())
        return f
    }

    /** What the form of the same message holds, when the way back or another start leads to it. */
    private suspend fun again(id: String): String {
        val key = OpenRoom(id, "A")
        if (screen() !is Screen.Panel) core.back(screen())
        if (screen() !is Screen.Panel) {
            core.openTarget(id, AppTarget.Room("A"), "A")
            onScreen(id, "A")
            core.startDiscussion(key, "m")
        }
        return form(PanelKey(key, PanelKind.START_DISCUSSION, "m")).state.value.first
    }

    @Test
    fun aNotificationsTapKeepsTheWordsOfANewDiscussion() = runBlocking<Unit> {
        val id = signedIn()
        written(id)
        core.openPush(PushTap.ACTION, id, "A", null)
        core.roomRequest.await("asked") { it != null }
        listed("A")
        core.nav.await("the room") { it.room == OpenRoom(id, "A") && it.panels?.front != true }
        assertEquals("the words", again(id))
    }

    @Test
    fun backFromANewDiscussionWithWordsAsks() = runBlocking<Unit> {
        val id = signedIn()
        written(id)
        val on = screen()
        assertTrue("a row of the list beside it asks too", core.holdsLeave(on))
        core.backFrom(on)
        assertEquals(on, screen())
        core.answerDiscard(on as Screen.Panel, false)
        assertEquals(on, screen())
        assertFalse(core.panels.value.values.filterIsInstance<DiscussionForm>().single().state.value.asking)
        // Thrown away knowingly: gone, also for the next form.
        core.backFrom(on)
        core.answerDiscard(on, true)
        assertEquals(Screen.Room(id, "A"), screen())
        core.panels.await("the form ended") { it.isEmpty() }
        assertEquals("", again(id))
    }

    /** A link to room [rid], which replaces what is on screen without a question. */
    private suspend fun linked(id: String, rid: String) {
        core.openLinkTarget(id, AppTarget.Room(rid), null)
        onScreen(id, rid)
    }

    @Test
    fun aLinkToAnotherRoomKeepsTheWordsForTheNextForm() = runBlocking<Unit> {
        val id = signedIn()
        written(id)
        linked(id, "B")
        core.panels.await("the form ended") { it.isEmpty() }
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        // Another message's form is another form.
        core.startDiscussion(key, "n")
        assertEquals("", form(PanelKey(key, PanelKind.START_DISCUSSION, "n")).state.value.first)
        core.back(screen())
        core.startDiscussion(key, "m")
        val f = form(PanelKey(key, PanelKind.START_DISCUSSION, "m"))
        assertEquals("the words", f.state.value.first)
        // Once the discussion is there, nothing of them comes back.
        room("A").startAnswer = { StartedDiscussion("D", null, emptyList()) }
        f.name("plan")
        f.state.await("its draft") { it.draft != null }
        f.create()
        core.nav.await("the discussion") { it.room == OpenRoom(id, "D") }
        assertEquals("", again(id))
    }

    /** The person leaves while the call runs: the words stay until it is known that the discussion is there. */
    @Test
    fun aFormLeftDuringItsCallKeepsItsWordsUntilTheDiscussionIsThere() = runBlocking<Unit> {
        val id = signedIn()
        val f = written(id)
        val gate = CompletableDeferred<Unit>()
        room("A").startAnswer = {
            gate.await()
            StartedDiscussion("D", null, emptyList())
        }
        f.name("plan")
        f.state.await("its draft") { it.draft != null }
        f.create()
        linked(id, "B")
        core.panels.await("the form ended") { it.isEmpty() }
        gate.complete(Unit)
        f.state.await("made") { it.created != null }
        assertEquals("", again(id))
    }

    @Test
    fun aSignOutTakesTheWordsOfAForm() = runBlocking<Unit> {
        val id = signedIn()
        val f = written(id)
        linked(id, "B")
        core.panels.await("the form ended") { it.isEmpty() }
        assertEquals("the words", f.unsaved()?.first)
        val g = run {
            core.openTarget(id, AppTarget.Room("A"), "A")
            onScreen(id, "A")
            core.startDiscussion(OpenRoom(id, "A"), "m")
            form(PanelKey(OpenRoom(id, "A"), PanelKind.START_DISCUSSION, "m"))
        }
        assertEquals("the words", g.state.value.first)
        core.logout(id)
        // Nothing for whoever signs in next.
        waitUntil("the words are gone") { g.unsaved() == null }
    }

    @Test
    fun aFormUnderAnotherRoomIsInTheSavedState() = runBlocking<Unit> {
        val id = signedIn()
        val f = written(id)
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        onScreen(id, "B")
        val saved = core.savedNav()
        assertEquals(listOf<FormWords?>(f.fields()), saved.layers.map { it.words })
        // On the way to another room, or over a preview, the room under it is the one that comes back.
        val under = SavedNav.of(core.nav.value, preview = true, layerWords = mapOf(OpenRoom(id, "A") to f.fields()!!))
        assertEquals(f.fields(), under.discussion)
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val fresh = AppCore(r, debug = false, clock = { 0L }, log = {}, startCalls = calls)
        fresh.restoreNav(saved)
        fresh.launch()
        fresh.toForeground()
        val at = PanelKey(OpenRoom(id, "A"), PanelKind.START_DISCUSSION, "m")
        val restored = fresh.panels.await("the form") { it[at] != null }[at] as DiscussionForm
        assertEquals("the words", restored.state.value.first)
    }

    @Test
    fun aNoticesShowGoesOverAPicture() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        room("A").publish(timeline(message("m", 1)))
        core.openMedia(OpenMedia(key, null, MediaKind.PICTURE, "https://chat.example.com/file-upload/x", null))
        assertTrue(screen() is Screen.Viewer)
        core.act(UserAction.Show(key, null, "m", 1))
        core.nav.await("the room") { it.media == null }
        assertEquals(Screen.Room(id, "A"), screen())
    }

    /**
     * The app was killed under the viewer; the notification of its room is tapped: the room shows, not the old picture.
     * [onPage]: the picture is on the room's first page.
     */
    private fun aTapAfterADeath(onPage: Boolean) = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.restoreNav(SavedNav(id, key, null, picture = SavedPicture("old", 0, PictureFrom.MESSAGES, 1)))
        core.openPush(PushTap.ACTION, id, "A", null)
        core.roomRequest.await("asked") { it != null }
        listed("A")
        core.roomRequest.await("taken") { it == null }
        delay(200)
        assertEquals(Screen.Room(id, "A"), screen())
        val old = message("old", 1, attachments = listOf(AttachmentFixtures.image(name = "old picture")))
        val new = message("new", 9)
        room("A").publish(if (onPage) timeline(old, new) else timeline(new, more = true))
        // A window in which it would come.
        delay(1_000)
        assertEquals(Screen.Room(id, "A"), screen())
        assertEquals(emptyList<String>(), room("A").calls.filter { it.startsWith("reveal") })
    }

    @Test
    fun aTapAfterADeathIsNotCoveredByTheOldPicture() = aTapAfterADeath(true)

    @Test
    fun aTapAfterADeathDoesNotGoToTheOldPicture() = aTapAfterADeath(false)

    /** The user of `login_success.json`. */
    private val signedInUser = "Er3h8XYKahaopbSA7"

    /**
     * A new process without a session, restored with forms over two rooms and one of a new room, and a sign-in, of
     * [another] person than theirs: what the forms then say.
     */
    private fun formsAfterASignIn(another: Boolean) = runBlocking<List<String>> {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        }.also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        r.start()
        val id = r.probeServer(s.url).use { c -> r.addServer(c).serverId() }
        core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, startCalls = calls)
        val top = OpenRoom(id, "B")
        val under = OpenRoom(id, "A")
        fun panels(rid: String) = OpenPanels(id, rid, listOf(PanelKind.START_DISCUSSION), about = "m")
        fun words(rid: String) = DiscussionFields("a name", listOf(Chosen("bob", "Bob")), "words over $rid")
        val user = if (another) "someone-else" else signedInUser
        core.restoreNav(
            SavedNav(
                id, top, null,
                create = OpenNew(id, NewKind.CHANNEL),
                form = FormFields(name = "a new room"),
                below = listOf(under),
                panels = panels("B"),
                discussion = words("B"),
                layers = listOf(SavedLayer(under, panels("A"), words = words("A"))),
                user = user,
                formUser = user,
            ),
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        val entry = core.accounts.await("the account") { it.isNotEmpty() }.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        val keys = listOf(top, under).map { PanelKey(it, PanelKind.START_DISCUSSION, "m") }
        core.panels.await("the forms") { p -> keys.all { it in p } }
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        waitUntil("whose drafts") { core.draftsOwner(id) == signedInUser }
        if (another) core.panels.await("the forms went") { it.isEmpty() }
        // The forms of the same messages, opened again where they went.
        val texts = keys.map { key ->
            if (key !in core.panels.value) {
                core.openTarget(id, AppTarget.Room(key.room.rid), key.room.rid)
                onScreen(id, key.room.rid)
                core.startDiscussion(key.room, "m")
            }
            (core.panels.await("the form") { it[key] != null }[key] as DiscussionForm).state.value.first
        }
        texts + (core.nav.value.create?.let { "a new room's form" } ?: "")
    }

    @Test
    fun theFormsOfASavedStateGoWhenAnotherPersonSignsIn() = assertEquals(listOf("", "", ""), formsAfterASignIn(another = true))

    @Test
    fun theFormsOfASavedStateStayForTheirOwnPerson() =
        assertEquals(listOf("words over B", "words over A", "a new room's form"), formsAfterASignIn(another = false))

    /** The form of a new room of one workspace lay over a room of another, whose person the saved state names too. */
    @Test
    fun aNewRoomsFormIsOfThePersonOfItsOwnWorkspace() = runBlocking<Unit> {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        }.also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        r.start()
        val id = r.probeServer(s.url).use { c -> r.addServer(c).serverId() }
        core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, startCalls = calls)
        val new = OpenNew(id, NewKind.CHANNEL)
        core.restoreNav(
            SavedNav(id, OpenRoom("another-workspace", "A"), null, create = new, form = FormFields(name = "a plan"), user = signedInUser, formUser = "someone-else"),
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        val entry = core.accounts.await("the account") { it.isNotEmpty() }.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        assertEquals("a plan", (core.newScreen.await("the form") { it != null } as NewScreen.Room).form.state.value.name)
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        core.newScreen.await("the form went") { it == null }
        core.openNew(id, NewKind.CHANNEL)
        assertEquals("", (core.newScreen.await("a new form") { it != null } as NewScreen.Room).form.state.value.name)
        assertEquals(signedInUser, core.savedNav().formUser)
    }

    @Test
    fun wordsOfASavedStateThatDoesNotSayWhoseTheyAreDoNotComeBack() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val fresh = AppCore(r, debug = false, clock = { 0L }, log = {}, startCalls = calls)
        val panels = OpenPanels(id, "A", listOf(PanelKind.START_DISCUSSION), about = "m")
        fresh.restoreNav(SavedNav(id, key, null, panels = panels, discussion = DiscussionFields("mine", first = "hello")))
        fresh.launch()
        fresh.toForeground()
        val at = PanelKey(key, PanelKind.START_DISCUSSION, "m")
        assertEquals("", (fresh.panels.await("the form") { it[at] != null }[at] as DiscussionForm).state.value.first)
    }

    @Test
    fun aNoticesOpenAfterADeathIsNotCoveredByTheOldPicture() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.restoreNav(SavedNav(id, OpenRoom(id, "A"), null, picture = SavedPicture("old", 0, PictureFrom.MESSAGES, 1)))
        core.act(UserAction.OpenRoom(id, "A", null))
        core.roomRequest.await("asked") { it != null }
        listed("A")
        core.roomRequest.await("taken") { it == null }
        room("A").publish(timeline(message("old", 1, attachments = listOf(AttachmentFixtures.image(name = "old picture"))), message("new", 9)))
        // A window in which it would come.
        delay(1_000)
        assertEquals(Screen.Room(id, "A"), screen())
    }

    /** "Create" runs, and the tapped notification of the room puts the form behind it: [answer] comes then. */
    private suspend fun createdBehind(id: String, answer: () -> StartedDiscussion): DiscussionForm {
        val f = written(id)
        f.name("plan")
        f.state.await("its draft") { it.draft != null }
        val gate = CompletableDeferred<Unit>()
        room("A").startAnswer = {
            gate.await()
            answer()
        }
        f.create()
        waitUntil("asked") { "start" in room("A").calls }
        tapped(id)
        assertEquals("the form is behind its room", false, core.nav.value.panels?.front)
        gate.complete(Unit)
        return f
    }

    private suspend fun tapped(id: String) {
        core.openPush(PushTap.ACTION, id, "A", null)
        core.roomRequest.await("asked") { it != null }
        listed("A")
        core.nav.await("the room") { it.room == OpenRoom(id, "A") && it.panels?.front != true }
    }

    @Test
    fun aFailureOfAFormBehindItsRoomIsSaidAndTheWordsStay() = runBlocking<Unit> {
        val id = signedIn()
        createdBehind(id) { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        core.messages.await("said") { m -> m.any { it.text == text("create_room.parent_not_allowed") } }
        assertEquals("the words", again(id))
    }

    @Test
    fun anUnsentFirstMessageOfAFormBehindItsRoomIsSaid() = runBlocking<Unit> {
        val id = signedIn()
        createdBehind(id) { StartedDiscussion("D", "the words", emptyList()) }
        core.messages.await("said") { m -> m.any { it.text == text("mobile.discussion.first_unsent") } }
        core.panels.await("the form ended") { it.isEmpty() }
        assertEquals("the words", core.draft(OpenRoom(id, "D")))
        assertEquals(Screen.Room(id, "A"), screen())
    }

    @Test
    fun aRestoredFormWithNothingOfThePersonsDoesNotAsk() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        room("A").draftAnswer = { discussionDraft("words of the message") }
        core.startDiscussion(key, "m")
        val at = PanelKey(key, PanelKind.START_DISCUSSION, "m")
        form(at).state.await("its draft") { it.name == "words of the message" }
        val saved = core.savedNav()
        // A new process in which the draft cannot be read yet.
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val fresh = AppCore(r, debug = false, clock = { 0L }, log = {}, startCalls = calls)
        fresh.restoreNav(saved)
        fresh.launch()
        fresh.toForeground()
        val f = fresh.panels.await("the form") { it[at] != null }[at] as DiscussionForm
        assertEquals("words of the message", f.state.value.name)
        assertFalse(fresh.holdsLeave(Screen.Panel(id, "A", PanelKind.START_DISCUSSION, "m")))
        // What is typed now is the person's.
        f.first("hello")
        assertEquals("hello", f.fields()?.first)
        assertTrue(fresh.holdsLeave(Screen.Panel(id, "A", PanelKind.START_DISCUSSION, "m")))
    }

    /** Back from the tapped room leads to a form only when something was written there. */
    @Test
    fun aFormWithoutWordsDoesNotGoBehindItsRoom() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        core.startDiscussion(key, "m")
        form(PanelKey(key, PanelKind.START_DISCUSSION, "m"))
        tapped(id)
        core.backFrom(screen())
        assertEquals(Screen.Home(id), screen())
    }
}
