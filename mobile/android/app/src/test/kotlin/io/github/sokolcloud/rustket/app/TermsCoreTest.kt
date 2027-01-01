package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s gate of the terms over a real `Rustket`: pending is read from the facade before the
 * first resume, the core stays suspended until the acceptance, a link and a notification's tap
 * reach nothing while pending, a failed save says so, and a raised version asks again with a
 * signed-in account.
 */
class TermsCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()

    /** The facade's lifecycle calls, recorded, then made. */
    private class Life(private val rustket: Rustket) : LifeCalls {
        val calls = CopyOnWriteArrayList<String>()
        private val real = LifeCalls.of(rustket)

        override fun beginSuspended() {
            calls += "beginSuspended"
            real.beginSuspended()
        }

        override suspend fun start() {
            calls += "start"
            real.start()
        }

        override suspend fun suspend() {
            calls += "suspend"
            real.suspend()
        }

        override fun resume() {
            calls += "resume"
            real.resume()
        }

        override suspend fun secretsStatus(): SecretsBackend {
            calls += "secrets"
            return real.secretsStatus()
        }

        fun count(call: String) = calls.count { it == call }
    }

    private fun stub() = RestStub().apply {
        route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
    }.also { stubs += it }

    private fun core(r: Rustket, life: Life, terms: TermsCalls = TermsCalls.of(r)) =
        AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, lifeCalls = life, termsCalls = terms)

    /** Launched, an activity started, the core started. */
    private suspend fun launched(core: AppCore): AppCore {
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    /** The moves so far are handled: a stop's `suspend()` is recorded after them. */
    private fun settled(core: AppCore, life: Life) {
        val suspends = life.count("suspend")
        core.toBackground()
        waitUntil("the stop's suspend") { life.count("suspend") == suspends + 1 }
    }

    private fun screen(core: AppCore, phase: AccountPhase?): Screen =
        ScreenRules.decide(core.lifecycle.state.value, core.nav.value, core.accounts.value.map { it.serverId }, phase, false, core.terms.value.pending)

    private fun configText(dirs: HostDirs) = File(dirs.configDir, "config.toml").readText()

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

    @Test
    fun aFreshInstallShowsTheTermsAndResumesOnlyAfterTheAcceptance() = runBlocking<Unit> {
        val dirs = HostLibrary.tempDirs(acceptTerms = false)
        val r = Rustket.withMemorySecrets(dirs).also { rustkets += it }
        val life = Life(r)
        val core = launched(core(r, life))
        assertTrue(core.terms.value.pending)
        assertEquals(Screen.Terms, screen(core, null))
        settled(core, life)
        assertEquals(0, life.count("resume"))
        // Back in front: still held.
        core.toForeground()
        core.acceptTerms()
        core.terms.await("accepted") { !it.pending && !it.saving }
        waitUntil("resumed") { life.count("resume") == 1 }
        assertFalse(core.terms.value.failed)
        assertFalse(r.termsPending())
        assertTrue(configText(dirs), Regex("(?m)^accepted_terms = [1-9]").containsMatchIn(configText(dirs)))
        assertEquals(Screen.AddServer(ScreenRules.FIRST_SERVER, cancellable = false), screen(core, null))
        // A second "I agree" (a double tap) changes nothing.
        core.acceptTerms()
        settled(core, life)
        assertEquals(1, life.count("resume"))
    }

    @Test
    fun aLinkAndATapWhilePendingReachNothing() = runBlocking<Unit> {
        val s = stub()
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs(acceptTerms = false)).also { rustkets += it }
        val life = Life(r)
        val core = launched(core(r, life))
        // The facade adds a server whatever the terms (the screens offer none while pending).
        core.probe(s.url).use { core.addServer(it) }
        val id = core.accounts.value.single().serverId
        // A tap that went through would leave the account screen for the account's list.
        core.openAccountScreen(id)
        val nav = core.nav.await("the account screen") { it.accountScreen == id }
        // A login link carrying a token: dropped at once, never handed to the facade.
        core.handleLink("rocketchat://auth?host=${s.url}&userId=U1&token=a-token")
        assertEquals(0, core.linksTaken.get())
        assertEquals(1, core.outsideDropped.get())
        // A notification's tap: dropped likewise.
        core.openPush(PushTap.ACTION, id, "R1", null)
        assertEquals(2, core.outsideDropped.get())
        // Another app's VIEW of a room link.
        core.handleLink("rocketchat://room?host=chat.example.com&rid=R1")
        assertEquals(3, core.outsideDropped.get())
        assertEquals(0, core.linksTaken.get())
        settled(core, life)
        assertEquals(nav, core.nav.value)
        assertNull(core.roomRequest.value)
        assertNull(core.warning.value)
        assertTrue(s.paths().toString(), s.requestsTo("GET", "/api/v1/me").isEmpty())

        core.toForeground()
        core.acceptTerms()
        core.terms.await("accepted") { !it.pending }
        // Accepted: the same entries reach the app and the facade.
        core.openPush(PushTap.ACTION, id, null, null)
        core.nav.await("the tap's account list") { it.selected == id && it.accountScreen == null }
        core.handleLink("rocketchat://room?host=chat.example.com&rid=R1")
        assertEquals(1, core.linksTaken.get())
        core.nav.await("the link's server offered") { it.addServer?.fromLink == true }
        assertEquals(3, core.outsideDropped.get())
    }

    @Test
    fun aFailedSaveSaysSoAndTheTermsStay() = runBlocking<Unit> {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs(acceptTerms = false)).also { rustkets += it }
        val life = Life(r)
        var fail = true
        val terms = object : TermsCalls {
            override fun pending(): Boolean = r.termsPending()

            override suspend fun accept() {
                if (fail) throw FfiException.Storage(StorageFailure.OTHER)
                r.acceptTerms()
            }
        }
        val core = launched(core(r, life, terms))
        core.acceptTerms()
        val failed = core.terms.await("failed") { it.failed }
        assertEquals(TermsState(pending = true, saving = false, failed = true), failed)
        settled(core, life)
        assertEquals(0, life.count("resume"))
        // Try again: the line goes while it saves, and the core resumes.
        fail = false
        core.toForeground()
        core.acceptTerms()
        core.terms.await("accepted") { !it.pending && !it.failed && !it.saving }
        waitUntil("resumed") { life.count("resume") == 1 }
    }

    /**
     * A build that raises the terms' version: a person signed in under the old terms sees them
     * again, and the account neither connects nor resumes until they agree.
     */
    @Test
    fun aRaisedVersionAsksAgainWithASignedInAccount() = runBlocking<Unit> {
        val s = stub()
        val dirs = HostLibrary.tempDirs(acceptTerms = false)
        val store = MapStore()
        val first = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val firstLife = Life(first)
        val core = launched(core(first, firstLife))
        core.acceptTerms()
        core.terms.await("accepted") { !it.pending }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.inFlight.await("idle") { it == 0 }
        store.awaitToken()
        first.suspend()
        first.close()
        rustkets -= first

        // The stored acceptance is now older than the build's version.
        val text = configText(dirs)
        assertTrue(text, Regex("""(?m)^accepted_terms = \d+$""").containsMatchIn(text))
        File(dirs.configDir, "config.toml").writeText(text.replace(Regex("""(?m)^accepted_terms = \d+$"""), "accepted_terms = 0"))
        val mes = s.requestsTo("GET", "/api/v1/me").size
        val requests = s.paths().size

        val second = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val life = Life(second)
        val again = launched(core(second, life))
        assertTrue(again.terms.value.pending)
        val restored = again.accounts.value.single()
        val held = restored.timed.await("restored, suspended") { it.snapshot.phase == AccountPhase.Suspended }
        assertEquals(Screen.Terms, screen(again, held.snapshot.phase))
        settled(again, life)
        assertEquals(0, life.count("resume"))
        assertEquals(AccountPhase.Suspended, restored.timed.value.snapshot.phase)
        assertEquals(s.paths().toString(), mes, s.requestsTo("GET", "/api/v1/me").size)

        again.toForeground()
        // A window in the foreground in which nothing may happen (a resumed session would reach
        // the stub well within it).
        Thread.sleep(500)
        settled(again, life)
        // Nothing at all reached the server before "I agree", a return to the foreground included.
        assertEquals(s.paths().toString(), requests, s.paths().size)
        again.toForeground()
        again.acceptTerms()
        again.terms.await("accepted") { !it.pending }
        waitUntil("resumed") { life.count("resume") == 1 }
        restored.timed.await("signed in again") { it.snapshot.phase == AccountPhase.SignedIn }
        assertEquals(Screen.Home(restored.serverId), screen(again, AccountPhase.SignedIn))
    }
}
