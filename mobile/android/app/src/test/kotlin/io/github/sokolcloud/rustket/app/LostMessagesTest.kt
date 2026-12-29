package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.KeptMessage
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [LostMessages] in an [AppCore] over a real `Rustket` and the REST stub, with the rooms and
 * `kept_messages` answered by fakes: a message that went with its room is said once, one sentence
 * per room and one for the room on screen, nothing for a room the user ended here, nothing after a
 * sign-out, a removal or another user's sign-in, and no question without a rise of `kept_revision`.
 */
class LostMessagesTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val sheetRooms = ConcurrentHashMap<String, FakeRoom>()
    private lateinit var core: AppCore
    private lateinit var entry: AccountEntry
    private lateinit var kept: Kept

    /** The facade's list and count, beside the account's real state. */
    private class Kept(private val account: Account) : KeptCalls {
        @Volatile var revision = 0uL
        @Volatile var list: List<KeptMessage> = emptyList()
        @Volatile var answer: suspend (List<KeptMessage>) -> List<KeptMessage> = { it }
        @Volatile var user: String? = null

        /** The thread of each question. */
        val questions = CopyOnWriteArrayList<String>()

        override suspend fun kept(): List<KeptMessage> {
            questions += Thread.currentThread().name
            return answer(list)
        }

        private var last: AccountSnapshot? = null

        /** Of a closed account the last one, as if read just before it closed. */
        private fun real(): AccountSnapshot = try {
            account.state().also { last = it }
        } catch (e: IllegalStateException) {
            last ?: throw e
        }

        override fun state(): AccountSnapshot = real().let { s ->
            val me = user?.let { s.me?.copy(userId = it) } ?: s.me
            s.copy(keptRevision = revision, me = me)
        }
    }

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun openRoom(account: Account, rid: String, observer: RoomObserver): RoomHandle =
            sheetRooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }.also { it.observer = observer }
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
            log = { logs += it },
            startCalls = calls,
            keptCalls = { account -> Kept(account).also { kept = it } },
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        waitUntil("whose forms") { core.draftsOwner(entry.serverId) != null }
        return entry.serverId
    }

    private fun lost(id: String, rid: String, name: String? = rid) = KeptMessage(rid, id, onDisk = false, roomGone = true, roomName = name)

    /** The facade names [list] now; the app does not know it yet. */
    private fun names(vararg list: KeptMessage) {
        kept.list = list.toList()
        kept.revision++
    }

    /** The state with the facade's count reaches the app. */
    private fun state() {
        val flows = entry.flows
        // A real state may come in between: the count goes into the newest one.
        waitUntil("the count arrived") {
            val s = flows.state.value
            if (s.keptRevision != kept.revision) flows.onState(s.copy(keptRevision = kept.revision))
            entry.timed.value.snapshot.keptRevision == kept.revision
        }
    }

    /** [state], and the question it brings. */
    private fun asked(vararg list: KeptMessage) {
        val before = kept.questions.size
        names(*list)
        state()
        waitUntil("asked") { kept.questions.size > before }
    }

    private val gone = text("mobile.room.closed_gone")

    private fun left(name: String) = text("mobile.room.left_gone", "room" to name)

    private fun texts(): List<LocalizedText> = core.messages.value.map { it.text }

    private fun said(t: LocalizedText) = texts().count { it == t }

    /** A window in which something wrong would be said. */
    private suspend fun window() = delay(300)

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.openTarget(id, AppTarget.Room(rid), rid)
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private suspend fun details(key: OpenRoom): RoomDetailsModel {
        core.openDetails(key)
        val panel = PanelKey(key, PanelKind.DETAILS)
        val d = core.panels.await("the details") { it[panel] != null }[panel] as RoomDetailsModel
        d.state.await("read") { it.details != null }
        return d
    }

    private suspend fun sheet(id: String, rid: String): RoomDetailsModel {
        core.openRoomSheet(id, row(rid))
        val m = core.roomSheet.await("the sheet") { it?.key == OpenRoom(id, rid) }!!.model
        m.state.await("read") { it.details != null }
        return m
    }

    @Test
    fun aMessageThatWentWithItsRoomIsSaidOncePerRoom() = runBlocking<Unit> {
        signedIn()
        val waiting = KeptMessage("other", "w", onDisk = true)
        asked(lost("a1", "a"), waiting, lost("a2", "a"), lost("b1", "b"))
        waitUntil("both rooms") { texts().size >= 2 }
        assertEquals(setOf(left("a"), left("b")), texts().toSet())
        texts().forEach(::assertResolvable)
        // Named on: only what is new is said.
        asked(lost("a1", "a"), lost("a2", "a"), lost("b1", "b"), lost("c1", "c"))
        waitUntil("the third") { said(left("c")) == 1 }
        window()
        assertEquals(3, texts().size)
        // Back in the room, and out again with another message.
        asked(lost("a1", "a"), lost("a3", "a"))
        waitUntil("again") { said(left("a")) == 2 }
        // Never on the thread of the screens.
        assertTrue(kept.questions.toString(), kept.questions.all { it.startsWith("DefaultDispatcher") })
        assertFalse(logs.any { "a1" in it })
    }

    @Test
    fun nothingIsAskedOrSaidAgainWithoutARise() = runBlocking<Unit> {
        val id = signedIn()
        window()
        assertEquals("nothing was ever named", 0, kept.questions.size)
        asked(lost("a1", "a"))
        waitUntil("said") { said(left("a")) == 1 }
        core.consumeMessage(core.messages.value.single().id)
        // The activity goes and comes, with its saved state; states come and go.
        val nav = core.savedNav()
        core.toBackground()
        core.toForeground()
        core.restoreNav(nav)
        val s = entry.flows.state.value
        entry.flows.onState(s.copy(revision = s.revision + 1u, keptRevision = kept.revision))
        core.select(id)
        window()
        assertEquals(1, kept.questions.size)
        assertEquals(emptyList<LocalizedText>(), texts())
    }

    @Test
    fun aRoomWithoutANameHasTheGeneralSentence() = runBlocking<Unit> {
        val id = signedIn()
        asked(lost("a1", "a", null))
        waitUntil("said") { said(gone) == 1 }
        // On screen: the same one, once.
        onScreen(id, "b")
        names(lost("b1", "b", ""))
        room("b").observer!!.onClosed(RoomClosedReason.GONE)
        state()
        waitUntil("said") { said(gone) == 2 }
        window()
        assertEquals(2, texts().size)
    }

    /** The room on screen ends: the sentence about the message is the only one, whichever comes first. */
    @Test
    fun theRoomOnScreenSaysOneSentence() = runBlocking<Unit> {
        val id = signedIn()
        for ((rid, stateFirst) in listOf("a" to true, "b" to false)) {
            onScreen(id, rid)
            if (stateFirst) {
                asked(lost("m-$rid", rid))
                waitUntil("said") { said(left(rid)) == 1 }
            } else {
                names(lost("m-$rid", rid))
            }
            room(rid).observer!!.onClosed(RoomClosedReason.GONE)
            core.nav.await("closed") { it.room == null }
            waitUntil("said") { said(left(rid)) == 1 }
            state()
            window()
            assertEquals(listOf(left(rid)), texts())
            core.consumeMessage(core.messages.value.single().id)
            // Back in it, and out again without a message: that is said as ever.
            onScreen(id, rid)
            room(rid).observer!!.onClosed(RoomClosedReason.GONE)
            waitUntil("the end said") { said(gone) == 1 }
            core.nav.await("closed again") { it.room == null }
            assertEquals(1, texts().size)
            core.consumeMessage(core.messages.value.single().id)
        }
    }

    /** The room's screen goes at once; its sentence waits for a slow answer. */
    @Test
    fun aSlowAnswerStillGivesOneSentence() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "a")
        val gate = CompletableDeferred<Unit>()
        kept.answer = { list -> gate.await().let { list } }
        asked(lost("a1", "a"))
        room("a").observer!!.onClosed(RoomClosedReason.GONE)
        core.nav.await("closed") { it.room == null }
        window()
        assertEquals(emptyList<LocalizedText>(), texts())
        gate.complete(Unit)
        waitUntil("said") { said(left("a")) == 1 }
        window()
        assertEquals(1, texts().size)
    }

    @Test
    fun aRoomTheUserEndedSaysNothingOfItsMessages() = runBlocking<Unit> {
        val id = signedIn()
        // From the room's details: the state may bring the question before the act has its answer or after.
        for ((rid, before) in listOf("a" to true, "b" to false)) {
            onScreen(id, rid)
            val d = details(OpenRoom(id, rid))
            room(rid).actionAnswer = {
                if (before) asked(lost("m-$rid", rid)) else names(lost("m-$rid", rid))
                room(rid).observer!!.onClosed(RoomClosedReason.GONE)
                if (before) window()
            }
            d.run(RoomAction.LEAVE)
            waitUntil("left") { said(text("room_panel.left_ok")) == 1 }
            core.nav.await("closed") { it.room == null }
            state()
            window()
            assertEquals(listOf(text("room_panel.left_ok")), texts())
            core.consumeMessage(core.messages.value.single().id)
        }
        // From the room list's sheet, the room not open.
        for ((rid, action) in listOf("c" to RoomAction.LEAVE, "d" to RoomAction.DELETE)) {
            val s = sheet(id, rid)
            sheetRooms[rid]!!.actionAnswer = { asked(lost("m-$rid", rid)) }
            s.run(action)
            waitUntil("done") { said(DetailsRules.done(action)!!) == 1 }
            window()
            assertEquals(listOf(DetailsRules.done(action)!!), texts())
            core.consumeMessage(core.messages.value.single().id)
        }
        // By a command.
        val s = onScreen(id, "e")
        room("e").sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        room("e").commandAnswer = {
            asked(lost("m-e", "e"))
            room("e").observer!!.onClosed(RoomClosedReason.GONE)
        }
        s.composer.type("/leave")
        s.send(s.composer, SendAvailability.Allowed)
        core.nav.await("closed") { it.room == null }
        window()
        assertEquals(emptyList<LocalizedText>(), texts())
        // Later somebody else ends it, with another message in it.
        asked(lost("m-a", "a"), lost("m-a2", "a"))
        waitUntil("said") { said(left("a")) == 1 }
    }

    /** The act failed, so the room went by somebody else's: what waited for its answer is said. */
    @Test
    fun aFailedLeaveLetsTheMessageBeSaid() = runBlocking<Unit> {
        val id = signedIn()
        val s = sheet(id, "a")
        val seen = CompletableDeferred<Unit>()
        sheetRooms["a"]!!.actionAnswer = {
            asked(lost("a1", "a"))
            window()
            seen.complete(Unit)
            throw FfiException.Refused(Refusal.LAST_OWNER)
        }
        s.run(RoomAction.LEAVE)
        waitUntil("the leave refused") { seen.isCompleted }
        waitUntil("said") { said(left("a")) == 1 }
        window()
        assertEquals(1, said(left("a")))
    }

    /** A delete without a clear answer, from the room list: the room that goes a moment later went by it. */
    @Test
    fun aDeleteWithoutAnAnswerIsStillTheUsersOwn() = runBlocking<Unit> {
        val id = signedIn()
        val s = sheet(id, "a")
        sheetRooms["a"]!!.actionAnswer = { throw FfiException.Timeout() }
        s.run(RoomAction.DELETE)
        s.state.await("answered") { it.busy == null }
        asked(lost("a1", "a"))
        delay(RoomSession.COMMAND_END_MS + 300)
        assertEquals(0, said(left("a")))
        // Past that time it is somebody else's act.
        asked(lost("a1", "a"), lost("a2", "a"))
        waitUntil("said") { said(left("a")) == 1 }
    }

    /** Neither of the message nor of the room on screen, whose question outlives the account's own work. */
    @Test
    fun nothingIsSaidOnceTheAccountIsSignedOutOrRemoved() = runBlocking<Unit> {
        for (remove in listOf(false, true)) {
            val id = signedIn()
            val gate = CompletableDeferred<Unit>()
            val answered = CompletableDeferred<Unit>()
            kept.answer = { list -> gate.await().let { answered.complete(Unit) }.let { list } }
            onScreen(id, "a")
            names(lost("a1", "a"))
            room("a").observer!!.onClosed(RoomClosedReason.GONE)
            core.nav.await("closed") { it.room == null }
            waitUntil("asked") { kept.questions.size == 1 }
            if (remove) {
                core.removeServer(id)
                core.accounts.await("removed") { it.isEmpty() }
                waitUntil("its work ended") { entry.watcher.isCompleted }
            } else {
                core.logout(id)
                entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
                waitUntil("the sign-out is over") { !entry.signingOutFlow.value }
            }
            gate.complete(Unit)
            waitUntil("answered") { answered.isCompleted }
            window()
            assertEquals("remove=$remove", emptyList<LocalizedText>(), texts())
        }
    }

    @Test
    fun nothingIsSaidToAnotherUser() = runBlocking<Unit> {
        signedIn()
        kept.answer = { list -> list.also { kept.user = "someone-else" } }
        asked(lost("a1", "a"))
        window()
        assertEquals(emptyList<LocalizedText>(), texts())
        // Their own are said.
        kept.answer = { it }
        asked(lost("b1", "b"))
        waitUntil("said") { said(left("b")) == 1 }
        assertEquals(1, texts().size)
    }

    @Test
    fun aFailedQuestionWaitsForTheNextRise() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "a")
        kept.answer = { throw FfiException.Network("down") }
        asked(lost("a1", "a"))
        // The room's end is said all the same, without another question.
        room("a").observer!!.onClosed(RoomClosedReason.GONE)
        waitUntil("the end said") { said(gone) == 1 }
        window()
        assertEquals(1, kept.questions.size)
        kept.answer = { it }
        asked(lost("a1", "a"))
        waitUntil("said") { said(left("a")) == 1 }
        assertEquals(2, kept.questions.size)
    }

    /** One question at a time: an older answer never comes after a newer one. */
    @Test
    fun aRiseDuringAQuestionIsAskedAfterItsAnswer() = runBlocking<Unit> {
        signedIn()
        val gate = CompletableDeferred<Unit>()
        kept.answer = { list -> gate.await().let { list } }
        asked(lost("a1", "a"))
        names(lost("a1", "a"), lost("b1", "b"))
        state()
        window()
        assertEquals(1, kept.questions.size)
        gate.complete(Unit)
        waitUntil("the second") { said(left("b")) == 1 }
        window()
        assertEquals(2, kept.questions.size)
        assertEquals(1, said(left("a")))
        assertEquals(2, texts().size)
    }
}
