package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.KeptMessage
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** What was written in a thread that is gone comes in front of its room's field, over a real `Rustket` with rooms on fake handles. */
class ThreadGoneTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val logs = CopyOnWriteArrayList<String>()
    private var rustket: Rustket? = null
    private lateinit var core: AppCore
    private lateinit var entry: AccountEntry
    private lateinit var kept: Kept
    private lateinit var key: OpenRoom
    private lateinit var session: RoomSession

    private val room = FakeRoom().apply { roomId = "R" }
    private val thread = FakeRoom().apply { roomId = "R" }

    /** Why the thread does not open; null: it does. */
    @Volatile private var refusal: Refusal? = null

    private class Kept(private val account: Account) : KeptCalls {
        @Volatile var revision = 0uL
        @Volatile var list: List<KeptMessage> = emptyList()

        override suspend fun kept(): List<KeptMessage> = list

        override fun state(): AccountSnapshot = account.state().copy(keptRevision = revision)
    }

    private val calls = object : StartCalls by StartCalls.FFI {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle = room.also { it.observer = observer }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle {
            refusal?.let { throw FfiException.Refused(it) }
            return thread.also { it.observer = observer }
        }
    }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustket?.close()
        } finally {
            stubs.forEach { it.close() }
        }
    }

    /** Signed in, with room R open and its core's draft read. */
    private suspend fun inRoom() {
        val stub = RestStub().also { stubs += it }
        stub.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustket = it }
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
        core.probe(stub.url).use { core.addServer(it) }
        entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        waitUntil("whose drafts") { core.draftsOwner(entry.serverId) != null }
        key = OpenRoom(entry.serverId, "R")
        core.openTarget(entry.serverId, AppTarget.Room("R"), "R")
        session = core.session.await("the room") { it?.key == key }!!
        session.draftRead.await("the room's draft") { it }
    }

    private suspend fun inThread(): RoomSession {
        core.openThread(key, "t1")
        val s = core.threadSession.await("the thread") { it?.thread?.tmid == "t1" }!!
        s.draftRead.await("the thread's draft") { it }
        return s
    }

    private fun threadKey() = OpenThread(key.serverId, "R", "t1", "t1")

    private fun field() = session.composer.state.value

    private fun recovers() = room.calls.filter { it.startsWith("recover:") }

    private suspend fun closed() = core.nav.await("the thread left") { it.thread == null }

    /** The replies first, as the facade puts them, then the thread's field, then the room's; the thread keeps nothing. */
    @Test
    fun theTextOfAGoneThreadComesBeforeTheRoomsField() = runBlocking<Unit> {
        inRoom()
        room.recoverAnswer = { "not sent\n$it" }
        session.composer.type("of the room")
        val s = inThread()
        s.composer.type("half a reply")
        s.composer.addQuote(QuoteDraft("q", "bob", "quoted"))
        s.composer.beginEdit("m", "sent", "sent")
        thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        closed()
        waitUntil("recovered") { field().text == "not sent\nhalf a reply\nof the room" }
        assertEquals(listOf("recover:t1|half a reply"), recovers())
        waitUntil("the thread's field emptied") { core.threadDraft(threadKey()) == null }
        assertEquals(emptyList<QuoteDraft>(), core.threadQuotes(threadKey()))
        assertEquals(null, core.threadEdit(threadKey()))
        assertEquals(listOf(text("mobile.thread.closed_gone")), core.messages.value.map { it.text })
        // The core has the whole, and what is typed next is judged by it.
        waitUntil("told") { session.composer.isTold }
        assertEquals("not sent\nhalf a reply\nof the room", room.coreDraft)
        session.composer.type("of the room")
        waitUntil("the shorter text told") { room.coreDraft == "of the room" }
    }

    /** Typed while the call runs: the core hears the whole field, whichever came first there. */
    @Test
    fun aTextTypedMeanwhileStaysBehindTheRecoveredOne() = runBlocking<Unit> {
        inRoom()
        val gate = CompletableDeferred<Unit>()
        room.recoverGate = gate
        inThread().composer.type("from the thread")
        thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        // The page does not wait for the call.
        closed()
        waitUntil("asked") { room.coreDraft == "from the thread" }
        session.composer.type("typed since")
        waitUntil("the core told") { room.coreDraft == "typed since" }
        gate.complete(Unit)
        waitUntil("recovered") { field().text == "from the thread\ntyped since" }
        waitUntil("the core told of it") { room.coreDraft == "from the thread\ntyped since" }
    }

    /** Typed in the thread while the call runs: it follows what was taken; a text changed otherwise stays there. */
    @Test
    fun aTextTypedInTheThreadMeanwhileIsNotLost() = runBlocking<Unit> {
        inRoom()
        session.composer.type("of the room")
        for ((before, since, whole, left) in listOf(
            listOf("half a reply ", "half a reply and more", "half a reply and more\nof the room", null),
            listOf("", "typed late", "typed late\nof the room", null),
            listOf("half a reply", "half", "half a reply\nof the room", "half"),
        )) {
            session.composer.type("of the room")
            val gate = CompletableDeferred<Unit>()
            room.recoverGate = gate
            room.recoverAnswer = { it?.trim() }
            val asked = recovers().size
            thread.coreDraft = ""
            val field = inThread().composer
            field.type(before!!)
            thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
            waitUntil("asked") { recovers().size > asked }
            field.type(since!!)
            gate.complete(Unit)
            waitUntil("recovered: $whole") { field().text == whole }
            waitUntil("the core told") { room.coreDraft == whole }
            assertEquals(left, core.threadDraft(threadKey()))
            closed()
            field.clear()
        }
    }

    /**
     * A saved state's text whose thread does not open is handed over as such: the core decides what is newer. One that
     * was changed, or that the opened thread compared with the core's draft, is the field's own.
     */
    @Test
    fun aRestoredFieldOfAThreadThatDoesNotOpenSaysSo() = runBlocking<Unit> {
        inRoom()
        refusal = Refusal.MESSAGE_GONE
        room.recoverAnswer = { "half\nyes" }
        core.restoreThread(threadKey(), "half", emptyList(), null, told = true)
        core.openThread(key, "t1")
        waitUntil("recovered") { field().text == "half\nyes" }
        waitUntil("the thread's field emptied") { core.threadDraft(threadKey()) == null }
        // Moved before the process ended: the core has nothing to move.
        room.recoverAnswer = { null }
        closed()
        core.restoreThread(threadKey(), "half", emptyList(), null, told = true)
        core.openThread(key, "t1")
        waitUntil("the thread's field emptied again") { core.threadDraft(threadKey()) == null }
        assertEquals("half\nyes", field().text)
        closed()
        core.restoreThread(threadKey(), "half", emptyList(), null, told = true)
        core.threadComposer(threadKey()).type("half and more")
        core.openThread(key, "t1")
        waitUntil("asked a third time") { recovers().size == 3 }
        waitUntil("the thread's field emptied a third time") { core.threadDraft(threadKey()) == null }
        closed()
        refusal = null
        core.restoreThread(threadKey(), "half", emptyList(), null, told = true)
        inThread()
        thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        waitUntil("asked a fourth time") { recovers().size == 4 }
        assertEquals(listOf("recover:t1|half|restored", "recover:t1|half|restored", "recover:t1|half and more", "recover:t1|half"), recovers())
    }

    /** The core keeps a draft of the thread that no field here has seen; the room's edit is left alone. */
    @Test
    fun aRefusedOpeningGoesBeneathAnOpenEdit() = runBlocking<Unit> {
        inRoom()
        room.recoverAnswer = { "kept in the core" }
        session.composer.type("of the room")
        session.composer.beginEdit("m", "sent", "sent")
        session.composer.type("sent, corrected")
        refusal = Refusal.MESSAGE_GONE
        core.openThreadFromList(OpenThreadList(key.serverId, "R"), "t1")
        waitUntil("recovered") { field().draftText == "kept in the core\nof the room" }
        assertEquals("sent, corrected", field().text)
        assertEquals(listOf("recover:t1|null"), recovers())
        session.composer.cancelEdit()
        assertEquals("kept in the core\nof the room", field().text)
    }

    /** The room's send goes on; refused, its text comes back in front. */
    @Test
    fun aSendUnderWayInTheRoomIsNotDisturbed() = runBlocking<Unit> {
        inRoom()
        val gate = CountDownLatch(1)
        room.sendAnswer = {
            gate.await()
            throw FfiException.NotConnected()
        }
        try {
            session.composer.type("being sent")
            session.send(session.composer, SendAvailability.Allowed)
            waitUntil("under way") { room.calls.any { it.startsWith("send:") } }
            inThread().composer.type("from the thread")
            thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
            waitUntil("recovered") { field().text == "from the thread" }
            assertTrue(field().sending)
        } finally {
            gate.countDown()
        }
        waitUntil("refused") { field().text == "being sent\nfrom the thread" }
        waitUntil("told") { room.coreDraft == "being sent\nfrom the thread" }
    }

    /** Another refusal, and one of a reply by whose id the thread was opened, say nothing about the thread. */
    @Test
    fun anotherFailureOfTheOpeningMovesNothing() = runBlocking<Unit> {
        inRoom()
        for ((why, id) in listOf(Refusal.THREADS_OFF to "t1", Refusal.NOT_ALLOWED to "t1", Refusal.MESSAGE_GONE to "a reply")) {
            core.threadComposer(threadKey()).type("half a reply")
            refusal = why
            val said = core.messages.value.size
            core.openThread(key, id, tmid = "t1")
            waitUntil("refused") { core.messages.value.size > said }
            closed()
            delay(200)
            assertEquals(emptyList<String>(), recovers())
            assertEquals("half a reply", core.threadDraft(threadKey()))
            assertEquals("", field().text)
        }
    }

    @Test
    fun aFailedCallChangesNothing() = runBlocking<Unit> {
        inRoom()
        room.recoverAnswer = { throw FfiException.NotSignedIn() }
        session.composer.type("of the room")
        inThread().composer.type("half a reply")
        thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        waitUntil("logged") { "thread not recovered: NotSignedIn" in logs }
        assertEquals("of the room", field().text)
        assertEquals("half a reply", core.threadDraft(threadKey()))
        assertFalse(logs.any { "half a reply" in it })
    }

    /** A reply that was on its way when its thread went fails later; one of another thread stays where it is. */
    @Test
    fun aReplyThatFailsLaterFollows() = runBlocking<Unit> {
        inRoom()
        inThread().composer.type("half a reply")
        thread.observer!!.onClosed(RoomClosedReason.THREAD_GONE)
        waitUntil("recovered") { field().text == "half a reply" }
        waitUntil("the thread's field emptied") { core.threadDraft(threadKey()) == null }
        room.recoverAnswer = { "failed later" }
        fun failed(id: String, tmid: String) = KeptMessage("R", id, onDisk = true, tmid = tmid, failed = true)
        kept.list = listOf(failed("a", "t1"), failed("b", "t2"), failed("c", "t1").copy(failed = false))
        kept.revision++
        waitUntil("the count arrived") {
            val s = entry.flows.state.value
            if (s.keptRevision != kept.revision) entry.flows.onState(s.copy(keptRevision = kept.revision))
            field().text == "failed later\nhalf a reply"
        }
        assertEquals(listOf("recover:t1|half a reply", "recover:t1|null"), recovers())
    }
}
