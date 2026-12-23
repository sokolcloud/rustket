package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * Push and the terms: no Firebase call (a token, a delete) and no notification-permission ask
 * before the acceptance; afterwards, and for a person who accepted before, as always.
 */
class TermsPushTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val logs = CopyOnWriteArrayList<String>()

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            scope.cancel()
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    private fun core(r: Rustket, platform: FakePush, calls: FakePushCalls) =
        AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it }, push = platform, pushCalls = calls)

    private suspend fun launched(core: AppCore): AppCore {
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    /** Every call the token flow made at Firebase and at the facade. */
    private fun tokenCalls(platform: FakePush, calls: FakePushCalls) =
        listOf(platform.fakeMessaging.tokens.get(), platform.fakeMessaging.deleteTries.get(), calls.given.size, calls.clears.get())

    /** A person signed in by an earlier process: the account comes back suspended, then resumed. */
    private suspend fun signedInBefore(dirs: HostDirs, store: MapStore) =
        savedSignIn(signInStub().also { stubs += it }, dirs, store)

    /** The stored acceptance is made older than the build's terms. */
    private fun ageAcceptance(dirs: HostDirs) {
        val config = File(dirs.configDir, "config.toml")
        val text = config.readText()
        assertTrue(text, Regex("""(?m)^accepted_terms = \d+$""").containsMatchIn(text))
        config.writeText(text.replace(Regex("""(?m)^accepted_terms = \d+$"""), "accepted_terms = 0"))
    }

    @Test
    fun noFirebaseCallBeforeTheAcceptanceThenOne() = runBlocking<Unit> {
        val platform = FakePush()
        val calls = FakePushCalls()
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        signedInBefore(dirs, store)
        ageAcceptance(dirs)
        val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = launched(core(r, platform, calls))
        assertTrue(core.terms.value.pending)
        core.accounts.value.single().timed.await("restored") { it.snapshot.phase == AccountPhase.Suspended }
        // A return to the foreground checks the token again.
        core.toBackground()
        core.toForeground()
        // A window in which nothing may happen (the token flow answers well within it).
        Thread.sleep(500)
        assertEquals(listOf(0, 0, 0, 0), tokenCalls(platform, calls))

        core.acceptTerms()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, platform.fakeMessaging.tokens.get())
        assertEquals(MARKER_TOKEN, calls.given.single())
    }

    @Test
    fun acceptedBeforeTheTokenIsAskedForAsAlways() = runBlocking<Unit> {
        val platform = FakePush()
        val calls = FakePushCalls()
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        signedInBefore(dirs, store)
        val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = launched(core(r, platform, calls))
        assertFalse(core.terms.value.pending)
        try {
            waitUntil("the token given at the start") { calls.given.isNotEmpty() }
        } catch (e: AssertionError) {
            // It ran out twice on a loaded machine and never when repeated: what the app did meanwhile.
            val phases = core.accounts.value.map { it.timed.value.snapshot.phase.javaClass.simpleName }
            throw AssertionError("${e.message}; accounts $phases, calls ${tokenCalls(platform, calls)}, log $logs", e)
        }
        assertEquals(0, platform.fakeMessaging.deleteTries.get())
    }

    /**
     * A person signed in under earlier terms: the account comes back suspended (it counts as
     * signed in, which asks for the permission), but the ask waits for "I agree".
     */
    @Test
    fun theAskAfterASignInWaitsForTheAcceptance() = runBlocking<Unit> {
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        // An earlier platform may not ask: its sign-in spends nothing.
        signedInBefore(dirs, store)
        ageAcceptance(dirs)

        val platform = FakePush().apply { mayAskNow = true }
        val second = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = core(second, platform, FakePushCalls())
        val asks = AtomicInteger()
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        launched(core)
        assertTrue(core.terms.value.pending)
        core.accounts.value.single().timed.await("restored, suspended") { it.snapshot.phase == AccountPhase.Suspended }
        // A window in which nothing may happen.
        Thread.sleep(500)
        assertEquals(0, asks.get())

        core.acceptTerms()
        waitUntil("asked after the acceptance") { asks.get() == 1 }
        Thread.sleep(300)
        assertEquals(1, asks.get())
    }
}
