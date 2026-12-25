package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountNotice
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UploadsSummary
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** [AppCore]'s wiring of the [UploadKeeper] over a real `Rustket`, with a hold that writes down what it is told. */
class UploadCoreTest {
    private val stub by lazy { RestStub() }
    private val hold = FakeHold()
    private val logs = CopyOnWriteArrayList<String>()
    private var rustket: Rustket? = null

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
            stub.close()
            outgoing.deleteRecursively()
        }
    }

    private val room = FakeRoom()
    private val outgoing = java.nio.file.Files.createTempDirectory("rustket-uploads").toFile()

    /** Every room and thread opens as [room]. */
    private val calls = object : StartCalls by StartCalls.FFI {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle = room.also { it.observer = observer }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            room.also { it.observer = observer }

        override suspend fun takeCutUploads(account: Account): List<CutUpload> = synchronized(cut) { cut.toList().also { cut.clear() } }.also { taken.incrementAndGet() }
    }

    /** What the facade kept of the uploads an earlier process was at, and how often it was asked. */
    private val cut = ArrayList<CutUpload>()
    private val taken = java.util.concurrent.atomic.AtomicInteger()

    private suspend fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustket = it }
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            startCalls = calls,
            outgoingDir = outgoing,
            uploadHold = hold,
        )
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(stub.url).use { core.addServer(it) }
        return core
    }

    /** The facade's state with [active] unfinished uploads. */
    private fun AccountEntry.uploads(active: Int) {
        val state = flows.state.value
        flows.onState(state.copy(revision = state.revision + 1000u, uploadsActive = active.toUInt()))
    }

    @Test
    fun theStateBeginsTheHoldAndEndsIt() = runBlocking<Unit> {
        val core = core()
        val entry = core.accounts.value.single()
        assertEquals(emptyList<String>(), hold.said.filter { it != "clear" })
        entry.uploads(1)
        waitUntil("held") { "begin" in hold.said }
        assertTrue(core.uploads.held)
        entry.uploads(0)
        waitUntil("ended") { "end" in hold.said }
    }

    @Test
    fun leavingTheAppAsksAgainAndTheReturnClears() = runBlocking<Unit> {
        val core = core()
        core.toForeground()
        waitUntil("cleared") { "clear" in hold.said }
        hold.refuse = true
        core.accounts.value.single().uploads(1)
        waitUntil("refused") { "refused" in hold.said }
        hold.refuse = false
        core.toBackground()
        assertTrue("begin" in hold.said)
        core.toForeground()
        assertEquals(2, hold.count("clear"))
    }

    @Test
    fun aRemovedAccountEndsItsHold() = runBlocking<Unit> {
        val core = core()
        val entry = core.accounts.value.single()
        entry.uploads(2)
        waitUntil("held") { "begin" in hold.said }
        core.removeServer(entry.serverId)
        waitUntil("ended") { "end" in hold.said }
        assertFalse(logs.any { "uploads summary" in it })
    }

    private class Item(val name: String) : PickedItem {
        override fun describe() = PickedMeta(name, "application/pdf", 3)

        override fun open() = ByteArray(3).inputStream()
    }

    /** The account's uploads beside the real ones. */
    private class Beside(override val serverId: String) : UploadSource {
        val cancels = java.util.concurrent.atomic.AtomicInteger()

        override fun summary() = UploadsSummary(0u, 0u, 0u, 0u, null)

        override suspend fun cancel() {
            cancels.incrementAndGet()
        }
    }

    /**
     * Cancel while [session]'s sheet hands over the first of two files and [leave] closes its
     * screen: the second is not handed over, the first is cancelled with its account's.
     */
    private suspend fun cancelReachesTheSheet(core: AppCore, serverId: String, session: RoomSession, leave: () -> Unit) {
        session.phase.await("open") { it == RoomPhase.Open }
        session.sheet.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        session.sheet.state.await("staged") { s -> s.items.size == 2 && s.items.all { it.copy != null } }
        val beside = Beside(serverId).also(core.uploads::accountOpened)
        val checked = CompletableDeferred<Unit>()
        room.calls.clear()
        room.fileAnswer = { name, _ ->
            checked.await()
            "up-$name"
        }
        session.sheet.send()
        waitUntil("being checked") { "file:a.pdf|null" in room.calls }
        core.uploads.cancelAll()
        waitUntil("cancelled") { beside.cancels.get() == 1 }
        leave()
        waitUntil("left") { "detach" in room.calls }
        checked.complete(Unit)
        waitUntil("cancelled once more") { beside.cancels.get() == 2 }
        session.sheet.state.await("ended") { !it.sending }
        assertFalse("file:b.pdf|null" in room.calls)
        core.uploads.accountGone(beside)
    }

    /**
     * The age check closes the app while [session]'s sheet hands over the first of two files: that
     * one is sent, not withdrawn, and the second stays in the sheet until the app is open.
     */
    private suspend fun closingStopsTheSheet(core: AppCore, session: RoomSession) {
        session.phase.await("open") { it == RoomPhase.Open }
        session.sheet.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        session.sheet.state.await("staged") { s -> s.items.size == 2 && s.items.all { it.copy != null } }
        val checked = CompletableDeferred<Unit>()
        room.calls.clear()
        room.fileAnswer = { name, _ ->
            checked.await()
            "up-$name"
        }
        session.sheet.send()
        waitUntil("being checked") { "file:a.pdf|null" in room.calls }
        core.uploads.close()
        checked.complete(Unit)
        val left = session.sheet.state.await("ended") { !it.sending }
        assertEquals(1, left.items.size)
        assertFalse(room.calls.any { it == "file:b.pdf|null" || it.startsWith("cancel upload") })
        core.uploads.open()
        session.sheet.send()
        waitUntil("the second") { "file:b.pdf|null" in room.calls }
        session.sheet.state.await("all went") { !it.open }
    }

    @Test
    fun aCancelReachesTheSheetsOfARoomAndAThread() = runBlocking<Unit> {
        stub.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        val core = core()
        core.toForeground()
        val entry = core.accounts.value.single()
        val id = entry.serverId
        entry.timed.await("options") { it.snapshot.login?.options != null }
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        core.openTarget(id, AppTarget.Room("R"), "R")
        val session = core.session.await("the room") { it?.key == OpenRoom(id, "R") }!!
        closingStopsTheSheet(core, session)
        core.openThread(OpenRoom(id, "R"), "t1")
        val thread = core.threadSession.await("the thread") { it?.thread?.id == "t1" }!!
        closingStopsTheSheet(core, thread)
        cancelReachesTheSheet(core, id, thread) { core.back(Screen.Thread(id, "R", "t1")) }
        cancelReachesTheSheet(core, id, session) { core.back(Screen.Room(id, "R")) }
    }

    /** Asked for by itself (the notice may have come before the observer) and at the notice, once told, never behind the user's back. */
    @Test
    fun filesCutOffAreToldOnceWhenTheAppIsInFront() = runBlocking<Unit> {
        synchronized(cut) { cut += CutUpload("r1", null, "general", "plan.pdf") }
        val core = core()
        val entry = core.accounts.value.single()
        entry.flows.onNotice(AccountNotice.UploadsCut)
        Thread.sleep(200)
        assertEquals("taken in the background", 0, taken.get())
        core.toForeground()
        waitUntil("both asked") { taken.get() == 2 }
        val told = core.messages.await("told") { it.isNotEmpty() }
        assertEquals(listOf(text("mobile.uploads.cut_file", "file" to "plan.pdf", "room" to "general")), told.map { it.text })
        // A later notice.
        synchronized(cut) { repeat(2) { cut += CutUpload("r1", null, "general", null) } }
        entry.flows.onNotice(AccountNotice.UploadsCut)
        core.messages.await("told again") { it.size == 2 }
        waitUntil("asked once more") { taken.get() == 3 }
    }

    /** The room that a tap opens shows the failed file: the notice that offers to open it goes, another room's stays. */
    @Test
    fun aTappedFailureIsNotToldTwice() = runBlocking<Unit> {
        val core = core()
        val entry = core.accounts.value.single()
        entry.flows.onNotice(AccountNotice.UploadFailed("r1", null))
        entry.flows.onNotice(AccountNotice.UploadFailed("r2", null))
        entry.flows.onNotice(AccountNotice.UploadFailed("r1", "t1"))
        core.messages.await("three notices") { it.size == 3 }
        core.openPush(PushTap.ACTION, entry.serverId, "r1", null)
        val left = core.messages.await("one gone") { it.size == 2 }
        assertEquals(
            listOf(UserAction.OpenRoom(entry.serverId, "r2", null), UserAction.OpenRoom(entry.serverId, "r1", "t1")),
            left.map { it.action },
        )
    }
}
