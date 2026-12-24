package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of the credentials sheet over a real `Rustket` (the facade's calls answered
 * by fakes): the sheet opens only over its profile screen, goes with it (what was typed too)
 * while a change under way goes on and is said as a snackbar, and nothing of it reaches the saved
 * navigation state or a core made anew.
 */
class CredentialCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val sent = AtomicInteger()
    @Volatile private var current: OwnProfile = credProfile(CredentialFactor.PASSWORD)
    @Volatile private var gate: CompletableDeferred<Unit>? = null

    private val profileCalls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile = current

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, false)

        override suspend fun save(edits: ProfileEdits): OwnProfile = current

        override suspend fun setAvatar(file: FileToSend) = Unit

        override suspend fun resetAvatar() = Unit
    }

    private val credentialCalls = object : CredentialCalls {
        override suspend fun profile(): OwnProfile = current

        override suspend fun passwordPolicy() = PasswordPolicy(emptyList())

        override fun checkPassword(new: String, confirm: String) = PasswordCheck(true, emptyList(), new != confirm, new.isEmpty(), false)

        override suspend fun requestProfileCode() = Unit

        override suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile {
            sent.incrementAndGet()
            gate?.await()
            throw FfiException.Timeout()
        }

        override suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile {
            sent.incrementAndGet()
            return current
        }

        override suspend fun resetKeys(factor: CredentialFactor, proof: String?) {
            sent.incrementAndGet()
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
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    private fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        return AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            profileCalls = { _: Account -> profileCalls },
            credentialCalls = { _: Account -> credentialCalls },
            // The stub's account never signs in.
            connected = { true },
        )
    }

    /** A started core with one account and its account screen open. */
    private suspend fun started(core: AppCore = core()): Pair<AppCore, AccountEntry> {
        val s = RestStub().also { stubs += it }
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        core.openAccountScreen(entry.serverId)
        return core to entry
    }

    private suspend fun profileOpen(core: AppCore, entry: AccountEntry) {
        core.openProfile(entry.serverId)
        core.showProfile(entry.serverId)
        entry.profile.state.await("profile read") { it.open && it.profile != null }
    }

    @Test
    fun theSheetOpensOverItsProfileScreenAndGoesWithIt() = runBlocking<Unit> {
        val (core, entry) = started()
        // Not without its screen.
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        assertNull(entry.credentials.state.value.kind)
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind == CredentialKind.PASSWORD && it.profile != null && !it.policyReading }
        entry.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        entry.credentials.type(CredentialField.CONFIRM, "Secret-123")
        entry.credentials.type(CredentialField.PROOF, "Current-pw")
        val g = CompletableDeferred<Unit>().also { gate = it }
        entry.credentials.submit()
        waitUntil("sent") { sent.get() == 1 }
        // Leaving the profile screen closes the sheet and drops what was typed; the change goes on.
        core.back(Screen.Profile(entry.serverId))
        val closed = entry.credentials.state.await("closed") { it.kind == null }
        assertTrue("the form stayed", closed.form == CredentialForm())
        g.complete(Unit)
        val said = core.messages.await("said") { list -> list.any { it.text.key == "mobile.profile.password_maybe" } }
        assertEquals(1, said.count { it.text.key == "mobile.profile.password_maybe" })
        assertEquals(1, sent.get())
        // The sheet's own close.
        profileOpen(core, entry)
        entry.profile.state.await("slot free") { it.busy == null }
        core.openCredentials(entry.serverId, CredentialKind.EMAIL)
        entry.credentials.state.await("open") { it.kind == CredentialKind.EMAIL }
        core.closeCredentials(entry.serverId)
        entry.credentials.state.await("closed") { it.kind == null }
    }

    @Test
    fun nothingOfTheSheetIsSavedOrComesBackInANewCore() = runBlocking<Unit> {
        val (core, entry) = started()
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind != null && it.profile != null }
        val marks = listOf("NEWPW-MARK", "CONFIRM-MARK", "PROOF-MARK")
        entry.credentials.type(CredentialField.NEW_PASSWORD, marks[0])
        entry.credentials.type(CredentialField.CONFIRM, marks[1])
        entry.credentials.type(CredentialField.PROOF, marks[2])
        // What the activity writes into its saved state comes from here.
        val saved = core.savedNav()
        for (m in marks) assertFalse("a secret in the saved state", saved.toString().contains(m))
        assertEquals(entry.serverId, saved.profile)
        // After a process death: a new core, the navigation restored, the sheet closed and empty.
        val (again, restoredEntry) = started()
        again.restoreNav(saved)
        val s = restoredEntry.credentials.state.value
        assertNull(s.kind)
        assertTrue("the form came back", s.form == CredentialForm())
        for (l in logs) for (m in marks) assertFalse("a secret in a log line", l.contains(m))
    }

    @Test
    fun aLatePassOfTheNavigationDoesNotCloseWhatTheScreenOpenedSince() = runBlocking<Unit> {
        val (core, entry) = started()
        profileOpen(core, entry)
        // The collector's pass for a state without the profile screen is held before its first decision.
        val stall = Stall()
        entry.credentials.deciding = stall.hook
        try {
            core.back(Screen.Profile(entry.serverId))
            stall.reached()
            // Meanwhile the screen is back and drawn: its model is (still) open.
            core.openProfile(entry.serverId)
            core.showProfile(entry.serverId)
        } finally {
            stall.release()
        }
        holds("the model the screen opened was closed by a late pass") { entry.profile.state.value.open }
        entry.credentials.deciding = null
        core.openCredentials(entry.serverId, CredentialKind.EMAIL)
        entry.credentials.state.await("open") { it.kind == CredentialKind.EMAIL && it.profile != null }
    }

    @Test
    fun removingTheAccountClosesItsSheet() = runBlocking<Unit> {
        val (core, entry) = started()
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind != null && it.profile != null }
        entry.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        core.removeServer(entry.serverId)
        val s = entry.credentials.state.await("closed") { it.kind == null }
        assertTrue("the form stayed", s.form == CredentialForm())
    }

    @Test
    fun aLatePassOfTheNavigationDoesNotCloseTheSheetOpenedSince() = runBlocking<Unit> {
        val (core, entry) = started()
        profileOpen(core, entry)
        val stall = Stall()
        entry.credentials.deciding = stall.hook
        try {
            core.back(Screen.Profile(entry.serverId))
            stall.reached()
            // Meanwhile the screen is back, and the sheet is opened and typed into.
            core.openProfile(entry.serverId)
            core.showProfile(entry.serverId)
            core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
            assertTrue(entry.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123"))
        } finally {
            stall.release()
        }
        holds("the sheet opened since was closed by a late pass") { entry.credentials.state.value.kind == CredentialKind.PASSWORD }
        entry.credentials.deciding = null
        same("what was typed", "Secret-123", entry.credentials.state.value.form.newPassword)
    }

    @Test
    fun aNavigationChangeDuringThePassIsHandledAgain() = runBlocking<Unit> {
        val (core, first, second) = twoAccounts()
        profileOpen(core, first)
        core.openCredentials(first.serverId, CredentialKind.PASSWORD)
        first.credentials.state.await("open") { it.kind != null && it.profile != null }
        first.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        // Leave, return, leave, all within one pass: the pass is held at each account in turn.
        val one = Stall()
        val two = Stall()
        first.credentials.deciding = one.hook
        try {
            core.back(Screen.Profile(first.serverId))
            one.reached()
            // Not before: a pass for the profile's opening, late on a busy machine, would be held here.
            second.credentials.deciding = two.hook
            core.openProfile(first.serverId)
            one.release()
            two.reached()
            core.back(Screen.Profile(first.serverId))
        } finally {
            one.release()
            two.release()
        }
        val s = first.credentials.state.await("the sheet closed") { it.kind == null }
        assertTrue("the form stayed", s.form == CredentialForm())
        first.profile.state.await("the profile closed") { !it.open }
        first.credentials.deciding = null
        second.credentials.deciding = null
    }

    /** A screen opened and left before the collector ran again: the state it finds equals the last one it handled. */
    @Test
    fun aScreenLeftBeforeTheNavigationWasLookedAtClosesItsModel() = runBlocking<Unit> {
        val (core, entry) = started()
        core.openAccountScreen(entry.serverId)
        // The pass for the account's screen (on a slower machine the test only proves less).
        Thread.sleep(200)
        // Every thread of the app's dispatcher is busy.
        val busy = Runtime.getRuntime().availableProcessors().coerceAtLeast(2)
        val entered = java.util.concurrent.CountDownLatch(busy)
        val gate = java.util.concurrent.CountDownLatch(1)
        val blockers = CoroutineScope(Dispatchers.Default)
        try {
            repeat(busy) {
                blockers.launch {
                    entered.countDown()
                    gate.await(10, java.util.concurrent.TimeUnit.SECONDS)
                }
            }
            assertTrue(entered.await(10, java.util.concurrent.TimeUnit.SECONDS))
            core.openProfile(entry.serverId)
            core.showProfile(entry.serverId)
            assertTrue(entry.profile.state.value.open)
            core.back(Screen.Profile(entry.serverId))
        } finally {
            gate.countDown()
        }
        entry.profile.state.await("the profile closed") { !it.open }
    }

    @Test
    fun anAccountSwitchClosesTheSheetAndDropsWhatWasTyped() = runBlocking<Unit> {
        val (core, first, second) = twoAccounts()
        profileOpen(core, first)
        core.openCredentials(first.serverId, CredentialKind.PASSWORD)
        first.credentials.state.await("open") { it.kind != null && it.profile != null }
        first.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        core.openAccountScreen(second.serverId)
        val s = first.credentials.state.await("closed") { it.kind == null }
        assertTrue("the form stayed", s.form == CredentialForm())
    }

    @Test
    fun aSignOutClosesTheSheetAndDropsWhatWasTyped() = runBlocking<Unit> {
        val stub = RestStub().also { stubs += it }
        stub.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        stub.route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        val core = core()
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(stub.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        core.openAccountScreen(entry.serverId)
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind != null && it.profile != null }
        entry.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        core.logout(entry.serverId)
        val s = entry.credentials.state.await("closed") { it.kind == null }
        assertTrue("the form stayed", s.form == CredentialForm())
    }

    /** A started core with two accounts and the first one's account screen open. */
    private suspend fun twoAccounts(): Triple<AppCore, AccountEntry, AccountEntry> {
        val core = core()
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        repeat(2) {
            val s = RestStub().also { stubs += it }
            core.probe(s.url).use { core.addServer(it) }
        }
        val (first, second) = core.accounts.await("two accounts") { it.size == 2 }
        core.openAccountScreen(first.serverId)
        return Triple(core, first, second)
    }

    /** Holds the navigation collector's pass once at a model's seam, until released. */
    private class Stall {
        private val entered = CompletableDeferred<Unit>()
        private val gate = java.util.concurrent.CountDownLatch(1)
        private val once = java.util.concurrent.atomic.AtomicBoolean()
        val hook: () -> Unit = {
            if (once.compareAndSet(false, true)) {
                entered.complete(Unit)
                gate.await(10, java.util.concurrent.TimeUnit.SECONDS)
            }
        }

        suspend fun reached() = withTimeout(10_000) { entered.await() }

        fun release() = gate.countDown()
    }

    private fun same(what: String, expected: Any?, actual: Any?) = assertTrue("$what differs", expected == actual)

    /** [condition] holds for the whole of a short window (something must not happen). */
    private fun holds(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertTrue(what, condition())
            Thread.sleep(10)
        }
    }
}
