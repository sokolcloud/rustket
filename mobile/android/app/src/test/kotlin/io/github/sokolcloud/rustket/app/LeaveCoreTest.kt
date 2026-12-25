package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.ffi.Unsent
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** What goes with an account that is left, over a real `Rustket`: what was typed is asked about first, and the copies an earlier process made go. */
class LeaveCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val logs = CopyOnWriteArrayList<String>()
    private var rustket: Rustket? = null
    private val outgoing = java.nio.file.Files.createTempDirectory("rustket-leave").toFile()

    private val room = FakeRoom()
    private val thread = FakeRoom()

    /** The drafts of the room and the thread as they were when the facade was asked. */
    private val atTheAsk = CopyOnWriteArrayList<Pair<String, String>>()
    @Volatile private var answer: suspend (Account) -> Unsent = { StartCalls.FFI.unsent(it) }

    private val calls = object : StartCalls by StartCalls.FFI {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle = room.also { it.observer = observer }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            thread.also { it.observer = observer }

        override suspend fun unsent(account: Account): Unsent {
            atTheAsk += room.coreDraft to thread.coreDraft
            return answer(account)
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
            outgoing.deleteRecursively()
        }
    }

    private suspend fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustket = it }
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            startCalls = calls,
            outgoingDir = outgoing,
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    private suspend fun add(core: AppCore, signIn: Boolean): AccountEntry {
        val stub = RestStub().also { stubs += it }
        val before = core.accounts.value.map { it.serverId }.toSet()
        core.probe(stub.url).use { core.addServer(it) }
        val entry = core.accounts.value.first { it.serverId !in before }
        if (signIn) {
            stub.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            entry.timed.await("options") { it.snapshot.login?.options != null }
            core.loginPassword(entry.serverId, "alice", "alicepass")
            entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        }
        return entry
    }

    @Test
    fun nothingTypedAsksNothing() = runBlocking<Unit> {
        val core = core()
        val entry = add(core, signIn = true)
        core.askLogout(entry.serverId)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        assertNull(core.leave.value)
        assertEquals(1, atTheAsk.size)
    }

    /** The room and the thread beside it, both typed in a moment ago. */
    @Test
    fun whatIsBeingTypedIsToldBeforeTheQuestion() = runBlocking<Unit> {
        answer = { Unsent(0u, if (room.coreDraft.isEmpty()) 0u else 1u, 0u) }
        val core = core()
        val entry = add(core, signIn = true)
        val id = entry.serverId
        core.openTarget(id, AppTarget.Room("R"), "R")
        val session = core.session.await("the room") { it?.key == OpenRoom(id, "R") }!!
        session.phase.await("open") { it == RoomPhase.Open }
        core.openThread(OpenRoom(id, "R"), "t1")
        val beside = core.threadSession.await("the thread") { it?.thread?.id == "t1" }!!
        beside.phase.await("open") { it == RoomPhase.Open }
        session.composer.type("half a thought")
        beside.composer.type("half a reply")
        core.askLogout(id)
        core.leave.await("the question") { it?.step == LeaveStep.UNSENT }
        assertEquals(listOf("half a thought" to "half a reply"), atTheAsk.toList())
        assertEquals(AccountPhase.SignedIn, entry.timed.value.snapshot.phase)
        core.leaveAnyway()
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
    }

    /** Each of the facade's numbers alone is something to lose. */
    @Test
    fun aMessageADraftOrAFileAloneAsks() = runBlocking<Unit> {
        val core = core()
        val entry = add(core, signIn = true)
        for (one in listOf(Unsent(1u, 0u, 0u), Unsent(0u, 1u, 0u), Unsent(0u, 0u, 1u))) {
            answer = { one }
            core.askLogout(entry.serverId)
            waitUntil("asked about $one") { core.leave.value?.step == LeaveStep.UNSENT }
            // And that kind alone is named.
            assertEquals(UnsentKinds(drafts = one.drafts > 0u, messages = one.messages > 0u, files = one.files > 0u), core.leave.value?.unsent)
            core.cancelLeave()
            core.leave.await("closed") { it == null }
        }
        assertEquals(AccountPhase.SignedIn, entry.timed.value.snapshot.phase)
    }

    /** A changed edit of a sent message is known only here: it waits in its room or thread after they were left. */
    @Test
    fun aChangedEditOfASentMessageAsks() = runBlocking<Unit> {
        answer = { Unsent(0u, 0u, 0u) }
        val core = core()
        val entry = add(core, signIn = true)
        val id = entry.serverId
        for (composer in listOf(core.composer(OpenRoom(id, "R")), core.threadComposer(OpenThread(id, "R", "t1", "t1")))) {
            composer.beginEdit("m", "sent", "sent")
            composer.type("sent, and corrected")
            core.askLogout(id)
            waitUntil("asked") { core.leave.value?.step == LeaveStep.UNSENT }
            core.cancelLeave()
            core.leave.await("closed") { it == null }
            composer.cancelEdit()
        }
        // One that changed nothing is no loss.
        core.composer(OpenRoom(id, "R")).beginEdit("m", "sent", "sent")
        core.askLogout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        assertNull(core.leave.value)
    }

    /** The server ended the session: the drafts wait here for the same user, and go with the removal. */
    @Test
    fun aRemovalSaysThatKeptDraftsGo() = runBlocking<Unit> {
        val core = core()
        val entry = add(core, signIn = false)
        core.composer(OpenRoom(entry.serverId, "R")).type("kept here")
        core.askRemove(entry.serverId)
        val ask = core.leave.await("the confirmation") { it?.step == LeaveStep.CONFIRM }!!
        assertTrue(ask.saysUnsent)
        assertEquals(UnsentKinds(drafts = true, messages = false, files = false), ask.unsent)
    }

    private fun copy(name: String, at: Long) = File(outgoing, name).also { d ->
        d.mkdirs()
        File(d, "f.jpg").apply { writeText("x") }.setLastModified(at)
        d.setLastModified(at)
    }

    /**
     * [leave] ends the first account: the copies an earlier process made go (the start left them),
     * also one made while the clock ran ahead; one of this process, made after the clock was set
     * back, and one that another account's upload lists stay.
     */
    private suspend fun sweeps(signIn: Boolean, leave: (AppCore, AccountEntry) -> Unit) {
        val past = System.currentTimeMillis() - 60_000
        val earlier = copy("earlier", past)
        val ahead = copy("ahead", past + 7_200_000)
        val listed = copy("listed", past)
        val core = core()
        val entry = add(core, signIn)
        val other = add(core, signIn = false)
        other.staged.sent("up", UploadPlace("r1", null), listed)
        val mine = copy("mine", past - 3_600_000)
        assertTrue("left by the start", earlier.exists() && ahead.exists())
        leave(core, entry)
        waitUntil("swept") { !earlier.exists() && !ahead.exists() }
        waitUntil("told") { logs.any { it.startsWith("outgoing: ") } }
        assertTrue(listed.exists())
        assertTrue(mine.exists())
    }

    @Test
    fun aSignOutSweeps() = runBlocking<Unit> { sweeps(signIn = true) { core, entry -> core.logout(entry.serverId) } }

    /** As one that waits for its secrets. */
    @Test
    fun aSignOutOfAnAccountWithoutASessionSweeps() = runBlocking<Unit> { sweeps(signIn = false) { core, entry -> core.logout(entry.serverId) } }

    @Test
    fun theServersSignOutSweeps() = runBlocking<Unit> {
        sweeps(signIn = true) { _, entry ->
            val state = entry.flows.state.value
            entry.flows.onState(state.copy(revision = state.revision + 1000u, phase = AccountPhase.SignedOut(SignedOutReason.FORCE_LOGOUT)))
        }
    }

    @Test
    fun aRemovalSweeps() = runBlocking<Unit> { sweeps(signIn = false) { core, entry -> core.removeServer(entry.serverId) } }
}
