package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountDeletion
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.DeletionOutcome
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of the own account's deletion over a real `Rustket` (the deletion answered by
 * a fake that signs the account out as the facade does): the sheet only over its profile screen
 * and where the server allows it, closed with the screen, by a sign-out and emptied in the
 * background; after a deletion the screens gone, the server kept, and the words said once, as
 * after an outcome that is not known, whichever of it and the server's sign-out comes first.
 */
class DeleteCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val sent = AtomicInteger()
    @Volatile private var current: OwnProfile = ownProfile()
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var signOutHere = true
    @Volatile private var failure: (() -> Throwable)? = null

    /** The stub cannot end a session: what the facade says of one that is signed out. */
    @Volatile private var reason: SignedOutReason? = null
    private val rooms = ConcurrentHashMap<String, FakeRoom>()

    private val startCalls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as AppTarget.Room).rid
            return rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }.also { it.observer = observer }
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
    }

    private val profileCalls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile = current

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, false)

        override suspend fun save(edits: ProfileEdits): OwnProfile = current

        override suspend fun setAvatar(file: FileToSend) = Unit

        override suspend fun resetAvatar() = Unit
    }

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

    private suspend fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = {},
            profileCalls = { _: Account -> profileCalls },
            deleteCalls = { account: Account ->
                DeleteCalls { _, _ ->
                    sent.incrementAndGet()
                    gate?.await()
                    failure?.let { throw it() }
                    if (signOutHere) {
                        try {
                            account.logout(false)
                        } catch (_: FfiException) {
                            // The account that never signed in.
                        }
                    }
                    DeletionOutcome.Deleted
                }
            },
            accountPhase = { a ->
                val phase = a.state().phase
                if (phase is AccountPhase.SignedOut) AccountPhase.SignedOut(reason) else phase
            },
            startCalls = startCalls,
            // The stub's account has no live session.
            connected = { true },
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    private suspend fun add(core: AppCore): AccountEntry {
        val stub = RestStub().also { stubs += it }
        stub.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        stub.route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        val before = core.accounts.value.size
        core.probe(stub.url).use { core.addServer(it) }
        return core.accounts.await("added") { it.size == before + 1 }.last()
    }

    private suspend fun signIn(core: AppCore, entry: AccountEntry) {
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        val before = entry.signIns
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        // Counted beside the state: a deletion sent before that is taken for one of an earlier session.
        waitUntil("the sign-in counted") { entry.signIns > before }
    }

    private suspend fun sheetOpen(core: AppCore, entry: AccountEntry) {
        core.openAccountScreen(entry.serverId)
        core.openProfile(entry.serverId)
        core.showProfile(entry.serverId)
        entry.profile.state.await("profile read") { it.open && it.profile != null && it.busy == null }
        core.openDeletion(entry.serverId)
        assertTrue(entry.deletion.state.value.open)
        assertTrue(entry.deletion.type("Secret-123"))
    }

    private fun said(core: AppCore) = core.messages.value.map { it.text }

    /** [text] as a notice about the account of [entry]. */
    private fun about(core: AppCore, entry: AccountEntry, text: LocalizedText): LocalizedText =
        text("mobile.delete.notice", "server" to core.label(entry), "text" to text).also(::assertResolvable)

    /** The login screen's line of [entry], as `LoginScreen` asks for it. */
    private fun line(entry: AccountEntry): String? =
        DeleteRules.signedOutLine(entry.deleted.value, entry.deletion.running.value, entry.deletionUnsure.value, reason, entry.keysReset.value)?.key

    private suspend fun roomOpen(core: AppCore, entry: AccountEntry, rid: String) {
        core.openTarget(entry.serverId, AppTarget.Room(rid), rid)
        core.nav.await("room $rid") { it.room == OpenRoom(entry.serverId, rid) && it.opening == null }
        core.session.await("its session") { it?.key == OpenRoom(entry.serverId, rid) }!!.phase.await("open") { it == RoomPhase.Open }
    }

    /** The server ends the session of [entry]: signed out here, with a reason. */
    private suspend fun endedByServer(core: AppCore, entry: AccountEntry) {
        reason = SignedOutReason.REJECTED
        entry.account.logout(false)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.nav.await("the account's screens closed") { it.accountScreen == null && it.room == null }
        entry.deletion.state.await("the sheet closed") { !it.open }
    }

    @Test
    fun theSheetOpensOverItsProfileScreenWhereAllowedAndGoesWithIt() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        core.openDeletion(entry.serverId)
        assertFalse(entry.deletion.state.value.open)
        sheetOpen(core, entry)
        core.appHidden()
        assertTrue(entry.deletion.state.value.open)
        assertTrue("the password stayed", entry.deletion.state.value.secret.isEmpty())
        // The field follows what the profile says confirms.
        current = ownProfile(deletion = AccountDeletion(true, DeletionConfirm.USERNAME))
        entry.profile.stateChanged()
        entry.deletion.state.await("the user name is asked for") { it.confirm == DeletionConfirm.USERNAME }
        current = ownProfile()
        core.closeDeletion(entry.serverId)
        assertFalse(entry.deletion.state.value.open)
        entry.profile.stateChanged()
        entry.profile.state.await("the password again") { it.profile?.deletion?.confirm == DeletionConfirm.PASSWORD }
        sheetOpen(core, entry)
        // Nothing of it in what the activity saves.
        assertFalse("a secret in the saved state", core.savedNav().toString().contains("Secret-123"))
        core.back(Screen.Profile(entry.serverId))
        val s = entry.deletion.state.await("closed") { !it.open }
        assertTrue("the password stayed", s.secret.isEmpty())
        // Not while the profile cannot send.
        entry.profile.state.await("the model closed") { !it.open }
        current = ownProfile(canSend = false)
        core.openProfile(entry.serverId)
        core.showProfile(entry.serverId)
        entry.profile.state.await("profile read") { it.open && it.profile?.canSend == false }
        core.openDeletion(entry.serverId)
        assertFalse(entry.deletion.state.value.open)
        core.back(Screen.Profile(entry.serverId))
        // Not where the server does not allow it.
        entry.profile.state.await("the model closed") { !it.open }
        current = ownProfile(deletion = AccountDeletion(false, DeletionConfirm.PASSWORD))
        core.openProfile(entry.serverId)
        core.showProfile(entry.serverId)
        entry.profile.state.await("profile read") { it.open && it.profile?.deletion?.allowed == false }
        core.openDeletion(entry.serverId)
        assertFalse(entry.deletion.state.value.open)
    }

    @Test
    fun aDeletionLeavesTheLoginScreenSayingItOnce() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        val room = OpenRoom(entry.serverId, "R1")
        roomOpen(core, entry, "R1")
        core.composer(room).type("a draft")
        assertEquals("a draft", core.draft(room))
        sheetOpen(core, entry)
        val g = CompletableDeferred<Unit>().also { gate = it }
        entry.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        // The server's end of the session closes the room before the answer: not said on its own.
        rooms.getValue("R1").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("the room left") { it.room == null }
        assertEquals("mobile.delete.running", line(entry))
        g.complete(Unit)
        entry.deleted.await("said") { it }
        entry.deletion.running.await("ended") { !it }
        assertEquals("legal.delete_done", line(entry))
        assertNull("a draft stayed", core.draft(room))
        assertEquals(1, sent.get())
        assertFalse(entry.deletion.state.value.open)
        // Its screens are gone, its server stays, and only the login screen says it.
        val nav = core.nav.await("the account's screens closed") { it.accountScreen == null }
        assertNull(nav.room)
        assertEquals(listOf(entry), core.accounts.value)
        assertTrue(entry.account.state().phase is AccountPhase.SignedOut)
        // Nor is a room whose closing comes after the answer.
        roomOpen(core, entry, "R2")
        rooms.getValue("R2").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("the room left") { it.room == null }
        assertEquals(emptyList<LocalizedText>(), said(core))
        // Until somebody signs in there.
        signIn(core, entry)
        entry.deleted.await("cleared") { !it }
    }

    @Test
    fun aDeletionBehindAnotherWorkspaceIsANotice() = runBlocking<Unit> {
        val core = core()
        val first = add(core)
        val second = add(core)
        signIn(core, first)
        sheetOpen(core, first)
        val g = CompletableDeferred<Unit>().also { gate = it }
        first.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        core.openAccountScreen(second.serverId)
        first.deletion.state.await("closed") { !it.open }
        g.complete(Unit)
        core.messages.await("said") { it.isNotEmpty() }
        first.deletion.running.await("ended") { !it }
        assertTrue(first.deleted.value)
        assertEquals(listOf(about(core, first, text("legal.delete_done"))), said(core))
    }

    @Test
    fun aFailureBehindAnotherWorkspaceNamesItsOwn() = runBlocking<Unit> {
        val core = core()
        val first = add(core)
        val second = add(core)
        signIn(core, first)
        sheetOpen(core, first)
        val g = CompletableDeferred<Unit>().also { gate = it }
        failure = { FfiException.TwoFactorInvalid() }
        first.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        core.openAccountScreen(second.serverId)
        first.deletion.state.await("closed") { !it.open }
        g.complete(Unit)
        first.deletion.running.await("ended") { !it }
        assertEquals(listOf(about(core, first, text("legal.delete_failed", "error" to text("legal.delete_wrong_password")))), said(core))
    }

    @Test
    fun theServersSignOutBeforeAnUnknownOutcomeIsOneMessage() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        roomOpen(core, entry, "R1")
        sheetOpen(core, entry)
        val g = CompletableDeferred<Unit>().also { gate = it }
        failure = { FfiException.Timeout() }
        entry.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        rooms.getValue("R1").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        endedByServer(core, entry)
        // The answer is awaited.
        assertEquals("mobile.delete.running", line(entry))
        g.complete(Unit)
        entry.deletion.running.await("ended") { !it }
        assertEquals("mobile.delete.signed_out", line(entry))
        assertEquals(emptyList<LocalizedText>(), said(core))
        // Until somebody signs in there.
        signIn(core, entry)
        entry.deletionUnsure.await("cleared") { !it }
    }

    @Test
    fun anUnknownOutcomeBeforeTheServersSignOutIsOneMessageAlsoAfterASuspension() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        roomOpen(core, entry, "R1")
        sheetOpen(core, entry)
        failure = { FfiException.Timeout() }
        entry.deletion.submit(relinquish = false)
        entry.deletion.running.await("ended") { !it }
        assertEquals("mobile.delete.unknown", entry.deletion.state.value.said?.key)
        assertTrue(entry.deletionUnsure.value)
        // A resume is not a sign-in: the session it starts is the one the server ends.
        core.toBackground()
        entry.timed.await("suspended") { it.snapshot.phase == AccountPhase.Suspended }
        core.toForeground()
        entry.timed.await("resumed") { it.snapshot.phase == AccountPhase.SignedIn }
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertTrue("a resume took the doubt away", entry.deletionUnsure.value)
            Thread.sleep(10)
        }
        rooms.getValue("R1").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("the room left") { it.room == null }
        endedByServer(core, entry)
        assertEquals("mobile.delete.signed_out", line(entry))
        assertEquals(emptyList<LocalizedText>(), said(core))
    }

    @Test
    fun aClearAnswerAfterAnUnknownOneDoesNotEndTheDoubt() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        sheetOpen(core, entry)
        failure = { FfiException.Timeout() }
        entry.deletion.submit(relinquish = false)
        entry.deletion.running.await("ended") { !it }
        assertTrue(entry.deletionUnsure.value)
        // The user is still there while the first deletion erases the rooms' files.
        failure = { FfiException.TwoFactorInvalid() }
        assertTrue(entry.deletion.type("Secret-123"))
        entry.deletion.submit(relinquish = false)
        entry.deletion.running.await("ended") { !it }
        assertEquals("legal.delete_wrong_password", entry.deletion.state.value.error?.key)
        endedByServer(core, entry)
        assertEquals("mobile.delete.signed_out", line(entry))
    }

    @Test
    fun anUnknownOutcomeAfterThePersonsOwnSignOutIsANotice() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        sheetOpen(core, entry)
        val g = CompletableDeferred<Unit>().also { gate = it }
        failure = { FfiException.Timeout() }
        entry.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        core.logout(entry.serverId)
        entry.deletion.state.await("closed by the sign-out") { !it.open }
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        g.complete(Unit)
        entry.deletion.running.await("ended") { !it }
        // Its login screen has no reason to say anything beside.
        assertNull(line(entry))
        assertEquals(listOf(about(core, entry, text("mobile.delete.unknown_signed_out"))), said(core))
    }

    /** The call of [entry] is under way behind the closed sheet, the server ended the session; [behind]: with that workspace on screen. */
    private suspend fun endedDuringTheCall(core: AppCore, entry: AccountEntry, behind: AccountEntry?, end: () -> Throwable) {
        signIn(core, entry)
        sheetOpen(core, entry)
        val g = CompletableDeferred<Unit>().also { gate = it }
        failure = end
        entry.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        endedByServer(core, entry)
        behind?.let { core.openAccountScreen(it.serverId) }
        g.complete(Unit)
        entry.deletion.running.await("ended") { !it }
    }

    @Test
    fun anUnknownOutcomeAfterTheServersSignOutBehindAnotherWorkspaceIsANotice() = runBlocking<Unit> {
        val core = core()
        val first = add(core)
        val second = add(core)
        endedDuringTheCall(core, first, second) { FfiException.Timeout() }
        // Signed out already: not "you will be signed out shortly".
        assertEquals(listOf(about(core, first, text("mobile.delete.unknown_signed_out"))), said(core))
        assertEquals("mobile.delete.signed_out", line(first))
    }

    @Test
    fun aClearFailureAfterTheServersSignOutIsANotice() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        endedDuringTheCall(core, entry, null) { FfiException.RateLimited(null) }
        // The login screen gives the server's reason and nothing of the deletion.
        assertEquals("mobile.login.rejected", line(entry))
        assertEquals(listOf(about(core, entry, text("legal.delete_failed", "error" to ErrorText.rateLimited(null)))), said(core))
    }

    @Test
    fun anUnknownOutcomeDoesNotStickToASessionBegunMeanwhile() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        sheetOpen(core, entry)
        val g = CompletableDeferred<Unit>().also { gate = it }
        failure = { FfiException.Timeout() }
        entry.deletion.submit(relinquish = false)
        waitUntil("sent") { sent.get() == 1 }
        core.logout(entry.serverId)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        entry.signingOut.await("logout answered") { !it }
        val before = entry.signIns
        signIn(core, entry)
        waitUntil("the sign-in seen") { entry.signIns == before + 1 }
        g.complete(Unit)
        entry.deletion.running.await("ended") { !it }
        assertFalse(entry.deletionUnsure.value)
        assertEquals(listOf(about(core, entry, text("mobile.delete.unknown"))), said(core))
        endedByServer(core, entry)
        assertEquals("mobile.login.rejected", line(entry))
        // The next deletion is this session's own.
        reason = null
        signIn(core, entry)
        waitUntil("the sign-in seen") { entry.signIns == before + 2 }
        sheetOpen(core, entry)
        entry.deletion.submit(relinquish = false)
        entry.deletion.running.await("ended") { !it }
        assertTrue(entry.deletionUnsure.value)
    }

    @Test
    fun aNewSessionSinceIsNotCalledDeleted() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        sheetOpen(core, entry)
        // The answer comes when the account is signed in (again): a notice, never its login screen's line.
        signOutHere = false
        entry.deletion.submit(relinquish = false)
        core.messages.await("said") { it.isNotEmpty() }
        entry.deletion.running.await("ended") { !it }
        assertFalse(entry.deleted.value)
        assertEquals(listOf(about(core, entry, text("legal.delete_done"))), said(core))
    }

    @Test
    fun aSignOutAndARemovalCloseTheSheet() = runBlocking<Unit> {
        val core = core()
        val entry = add(core)
        signIn(core, entry)
        sheetOpen(core, entry)
        core.logout(entry.serverId)
        val s = entry.deletion.state.await("closed by the sign-out") { !it.open }
        assertTrue("the password stayed", s.secret.isEmpty())
        core.nav.await("the account's screens closed") { it.accountScreen == null }
        sheetOpen(core, entry)
        core.removeServer(entry.serverId)
        entry.deletion.state.await("closed by the removal") { !it.open }
    }
}
