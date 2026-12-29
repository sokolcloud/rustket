package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.ArchiveAction
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s administration of a room's settings over a real `Rustket` and the REST stub, with
 * the rooms on fake handles: the settings form over the details (read and saved on the room's
 * handle, closed after `Ok`, Back with unsaved edits asking first, its edits in the saved state
 * and back after a process death with nothing sent), archive on the room's handle, and a delete
 * that closes the room's screens quietly: after `Ok`, and after an outcome not known when the
 * room ends a moment later; when it does not end, a later end is said as ever.
 */
class SettingsCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun userCard(account: Account, who: UserRef, rid: String?): UserCard = throw AssertionError("no card")
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        scope.cancel()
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

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    private fun said(t: LocalizedText) = core.messages.value.count { it.text == t }

    /** Room [rid] on screen with its details (administration offered as [actions] says). */
    private suspend fun detailsOf(id: String, rid: String, actions: io.github.sokolcloud.rustket.ffi.RoomActions): RoomDetailsModel {
        val key = OpenRoom(id, rid)
        room(rid).detailsAnswer = { roomDetails(name = "room-$rid", actions = actions) }
        core.openTarget(id, AppTarget.Room(rid), rid)
        core.nav.await("room") { it.room == key && it.opening == null }
        core.session.await("its session") { it?.key == key }!!.phase.await("open") { it == RoomPhase.Open }
        core.openDetails(key)
        val d = core.panels.await("the details") { it[PanelKey(key, PanelKind.DETAILS)] != null }[PanelKey(key, PanelKind.DETAILS)] as RoomDetailsModel
        d.state.await("read") { it.details != null }
        return d
    }

    private suspend fun formOf(key: OpenRoom): RoomSettingsForm {
        core.openPanel(key, PanelKind.EDIT)
        val f = core.panels.await("the form") { it[PanelKey(key, PanelKind.EDIT)] != null }[PanelKey(key, PanelKind.EDIT)] as RoomSettingsForm
        f.state.await("read") { it.values != null }
        return f
    }

    @Test
    fun theFormSavesOnTheRoomsHandleAndClosesAfterOk() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        detailsOf(id, "A", roomActions(edit = true))
        // The room has a name: the sentence on its own screen is proven to carry no prefix.
        room("A").publish(timeline())
        room("A").settingsAnswer = { roomSettings(name = "a", topic = "t") }
        val f = formOf(key)
        assertEquals(Screen.Panel(id, "A", PanelKind.EDIT), screen())
        assertTrue("settings" in room("A").calls)
        f.topic("new topic")
        val gate = CompletableDeferred<Unit>()
        room("A").saveAnswer = {
            gate.await()
            room("A").settingsAnswer = { roomSettings(name = "a", topic = "new topic") }
        }
        f.save()
        waitUntil("sent on the room's handle") { "save settings" in room("A").calls }
        // While it saves, Back keeps the form (its edits are not lost).
        core.backFrom(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.EDIT), screen())
        gate.complete(Unit)
        core.nav.await("closed") { it.panels?.top == PanelKind.DETAILS }
        waitUntil("said") { said(text("room_panel.room_saved")) == 1 }
        assertEquals(listOf(RoomSettingsChanges(topic = "new topic")), room("A").saved.toList())
    }

    @Test
    fun anOkSaveOfAFormUnderAnotherRoomRemovesItAndTheNoticeNamesTheRoom() = runBlocking<Unit> {
        val id = signedIn()
        val a = OpenRoom(id, "A")
        detailsOf(id, "A", roomActions(edit = true))
        // The room's name as the app shows it: its session's header ("room").
        room("A").publish(timeline())
        room("A").settingsAnswer = { roomSettings(name = "a", topic = "t") }
        val f = formOf(a)
        f.topic("new topic")
        val gate = CompletableDeferred<Unit>()
        room("A").saveAnswer = { gate.await() }
        f.save()
        waitUntil("sent") { "save settings" in room("A").calls }
        // Another room opened over the form (a link, a mention): the form is under it.
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        core.nav.await("B on top") { it.room == OpenRoom(id, "B") && it.opening == null }
        assertTrue(core.nav.value.below.any { it.room == a && it.panels?.kinds?.contains(PanelKind.EDIT) == true })
        gate.complete(Unit)
        // Saved: the form leaves the stack where it is; Back to A shows its details.
        core.nav.await("the form gone") { n -> n.below.none { it.panels?.kinds?.contains(PanelKind.EDIT) == true } }
        assertEquals(listOf(PanelKind.DETAILS), core.nav.value.below.single { it.room == a }.panels?.kinds)
        // Said over B: named.
        waitUntil("said") { said(text("mobile.notice.in_room", "room" to "room", "text" to text("room_panel.room_saved"))) == 1 }
        assertEquals(0, said(text("room_panel.room_saved")))
        assertEquals(1, room("A").saved.size)
        // Not elsewhere (pure): only an `EDIT` of that room goes; nothing else changes.
        val other = OpenRoom(id, "C")
        val nav = NavState(room = other, panels = OpenPanels(id, "C", listOf(PanelKind.DETAILS, PanelKind.EDIT)))
        assertEquals(nav, ScreenRules.closePanel(nav, a, PanelKind.EDIT))
        assertEquals(listOf(PanelKind.DETAILS), ScreenRules.closePanel(nav, other, PanelKind.EDIT).panels?.kinds)
    }

    @Test
    fun backWithUnsavedEditsAsksAndDiscardCloses() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        detailsOf(id, "A", roomActions(edit = true))
        val f = formOf(key)
        // Nothing changed: Back closes at once.
        core.backFrom(screen())
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        // Its model ends once it left the navigation.
        core.panels.await("the form ended") { PanelKey(key, PanelKind.EDIT) !in it }
        val g = formOf(key)
        assertTrue(f !== g)
        g.description("  mine\n")
        val edit = Screen.Panel(id, "A", PanelKind.EDIT)
        core.backFrom(edit)
        assertEquals(edit, screen())
        assertEquals(SettingsAsk.DISCARD, g.state.value.asking)
        core.answerDiscard(edit, false)
        assertEquals(edit, screen())
        assertEquals("  mine\n", g.state.value.values!!.description)
        core.backFrom(edit)
        core.answerDiscard(edit, true)
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
        assertTrue(room("A").saved.isEmpty())
    }

    @Test
    fun theEditsAreInTheSavedStateAndComeBackWithNothingSent() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        detailsOf(id, "A", roomActions(edit = true))
        val f = formOf(key)
        f.topic("typed\n\tby the user")
        f.private(true)
        val saved = core.savedNav()
        assertEquals(SettingsEdits(topic = "typed\n\tby the user", private = true), saved.settings)
        // Without the form on top: none.
        core.backFrom(screen())
        core.answerDiscard(Screen.Panel(id, "A", PanelKind.EDIT), true)
        assertNull(core.savedNav().settings)
        // A new process: the form comes back idle with the edits; nothing is sent.
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val fresh = AppCore(r, debug = false, clock = { 0L }, log = {}, startCalls = calls)
        fresh.restoreNav(saved)
        fresh.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        fresh.toForeground()
        val restored = fresh.panels.await("the form made") { it[PanelKey(key, PanelKind.EDIT)] != null }[PanelKey(key, PanelKind.EDIT)] as RoomSettingsForm
        assertEquals(saved.settings, restored.edits())
        assertFalse(restored.state.value.busy)
        // A window in which a send would show.
        delay(200)
        assertTrue(room("A").saved.isEmpty())
    }

    @Test
    fun archiveRunsOnTheRoomsHandleAndTheDetailsAreReadAgain() = runBlocking<Unit> {
        val id = signedIn()
        val d = detailsOf(id, "A", roomActions(archive = ArchiveAction.ARCHIVE))
        assertTrue(RoomAction.ARCHIVE in DetailsRules.actions(d.state.value.details!!, admin = true))
        val reads = room("A").calls.count { it == "details" }
        room("A").detailsAnswer = { roomDetails(name = "room-A", archived = true, actions = roomActions(archive = ArchiveAction.UNARCHIVE)) }
        d.run(RoomAction.ARCHIVE)
        waitUntil("said") { said(text("preview.system.room-archived")) == 1 }
        d.state.await("read again") { it.details?.archived == true }
        assertTrue(room("A").calls.count { it == "details" } > reads)
        assertEquals(1, room("A").calls.count { it == "archived:true" })
        // The room stays open (its handle goes on).
        assertEquals(Screen.Panel(id, "A", PanelKind.DETAILS), screen())
    }

    @Test
    fun aDeleteThatAnsweredOkClosesTheRoomQuietly() = runBlocking<Unit> {
        val id = signedIn()
        val d = detailsOf(id, "A", roomActions(delete = true))
        // The facade ends the room's handles before it answers; here the end is handled (the
        // room's screens closed) before the answer comes.
        room("A").actionAnswer = {
            if (it == "delete room") {
                room("A").observer!!.onClosed(RoomClosedReason.GONE)
                core.nav.first { n -> n.room == null }
            }
        }
        d.run(RoomAction.DELETE)
        core.nav.await("closed") { it.room == null }
        waitUntil("said") { said(text("room_panel.deleted_ok")) == 1 }
        // A window in which the end would be said.
        delay(300)
        assertEquals(0, said(text("mobile.room.closed_gone")))
        assertEquals(1, room("A").calls.count { it == "delete room" })
    }

    @Test
    fun aDeleteNotKnownToHaveHappenedClosesQuietlyWhenTheRoomEndsAMomentLater() = runBlocking<Unit> {
        val id = signedIn()
        val d = detailsOf(id, "A", roomActions(delete = true))
        room("A").actionAnswer = {
            // The answer was lost; the room's end comes a moment after it.
            scope.launch {
                delay(200)
                room("A").observer!!.onClosed(RoomClosedReason.GONE)
            }
            throw FfiException.Network("lost")
        }
        d.run(RoomAction.DELETE)
        core.nav.await("closed") { it.room == null }
        waitUntil("said") { said(text("mobile.details.unknown_outcome")) == 1 }
        delay(300)
        assertEquals(0, said(text("mobile.room.closed_gone")))
        assertEquals(1, room("A").calls.count { it == "delete room" })
    }

    @Test
    fun aDeleteNotKnownToHaveHappenedLetsALaterEndBeSaid() = runBlocking<Unit> {
        val id = signedIn()
        val d = detailsOf(id, "A", roomActions(delete = true))
        room("A").actionAnswer = { throw FfiException.Timeout() }
        d.run(RoomAction.DELETE)
        waitUntil("said") { said(text("mobile.details.unknown_outcome")) == 1 }
        d.state.await("idle") { it.busy == null }
        // The room did not end: it stays, and an end from elsewhere later is said as ever.
        assertEquals(OpenRoom(id, "A"), core.nav.value.room)
        room("A").observer!!.onClosed(RoomClosedReason.GONE)
        waitUntil("said gone") { said(text("mobile.room.closed_gone")) == 1 }
        assertEquals(1, room("A").calls.count { it == "delete room" })
    }

    /** The form of A with a description, its save under way until the gate opens. */
    private suspend fun saving(id: String, gate: CompletableDeferred<Unit>, answer: () -> Unit = {}): RoomSettingsForm {
        detailsOf(id, "A", roomActions(edit = true))
        val f = formOf(OpenRoom(id, "A"))
        f.description("a long text")
        room("A").saveAnswer = {
            gate.await()
            answer()
        }
        f.save()
        waitUntil("sent") { "save settings" in room("A").calls }
        return f
    }

    private suspend fun linkedAway(id: String) {
        core.openLinkTarget(id, AppTarget.Room("B"), null)
        core.nav.await("B") { it.room == OpenRoom(id, "B") && it.opening == null }
        core.panels.await("the form ended") { it.isEmpty() }
    }

    @Test
    fun theEditsOfAFormLeftDuringASaveThatFailedAreKept() = runBlocking<Unit> {
        val id = signedIn()
        val gate = CompletableDeferred<Unit>()
        saving(id, gate) { throw FfiException.Network("lost") }
        linkedAway(id)
        gate.complete(Unit)
        core.messages.await("said") { it.isNotEmpty() }
        detailsOf(id, "A", roomActions(edit = true))
        assertEquals("a long text", formOf(OpenRoom(id, "A")).state.value.values?.description)
    }

    @Test
    fun theEditsOfAFormLeftDuringASaveThatWentThroughAreForgotten() = runBlocking<Unit> {
        val id = signedIn()
        val gate = CompletableDeferred<Unit>()
        saving(id, gate)
        linkedAway(id)
        gate.complete(Unit)
        core.messages.await("said") { it.isNotEmpty() }
        detailsOf(id, "A", roomActions(edit = true))
        // The test's server still gives the old record.
        assertEquals("", formOf(OpenRoom(id, "A")).state.value.values?.description.orEmpty())
    }

    @Test
    fun aFailedSaveOfAFormBehindItsRoomIsSaid() = runBlocking<Unit> {
        val id = signedIn()
        val gate = CompletableDeferred<Unit>()
        val f = saving(id, gate) { throw FfiException.Network("lost") }
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        core.nav.await("B") { it.room == OpenRoom(id, "B") && it.opening == null }
        core.openTarget(id, AppTarget.Room("A"), "A", over = true)
        core.nav.await("A, its form behind") { it.room == OpenRoom(id, "A") && it.panels?.front == false }
        gate.complete(Unit)
        f.state.await("failed") { !it.busy }
        core.messages.await("said") { it.isNotEmpty() }
        assertEquals("a long text", f.state.value.values?.description)
    }
}
