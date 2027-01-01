package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of the encryption screens over a real `Rustket` (the facade's encryption
 * calls answered by fakes): the removal asks first and warns while a passphrase waits (true, a
 * failed ask) or goes to its own confirmation (false); the app's moves reach the save screen; a
 * screen of an account that is no longer the one shown closes; nothing of a passphrase reaches
 * the saved navigation or a log line.
 */
class EncryptionCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val asks = AtomicInteger()
    private val reads = AtomicInteger()
    @Volatile private var pending: () -> Boolean = { false }

    private val calls = object : EncryptionCalls {
        override suspend fun unlock(passphrase: String) = Unit

        override suspend fun passphrase(): String {
            reads.incrementAndGet()
            return MARK
        }

        override suspend fun saved() = Unit

        override suspend fun retry() = Unit

        override suspend fun pending(): Boolean {
            asks.incrementAndGet()
            return pending.invoke()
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

    private suspend fun started(life: (LifeCalls) -> LifeCalls = { it }): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            encryptionCalls = { _: Account -> calls },
            lifeCalls = life(LifeCalls.of(r)),
        )
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    private suspend fun add(core: AppCore): AccountEntry {
        val s = RestStub().also { stubs += it }
        val before = core.accounts.value.map { it.serverId }.toSet()
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.await("added") { list -> list.any { it.serverId !in before } }.first { it.serverId !in before }
        // The state's collector has passed its first value (`Off`): what a test sets after it stays.
        waitUntil("the first state") { entry.encryption.statesSeen > 0 }
        return entry
    }

    @Test
    fun theRemovalAsksFirst() = runBlocking<Unit> {
        val core = started()
        val entry = add(core)
        // None waits: the removal's own confirmation, then the removal.
        core.askRemove(entry.serverId)
        core.leave.await("confirm") { it?.step == LeaveStep.CONFIRM }
        assertEquals(1, asks.get())
        core.cancelLeave()
        assertNull(core.leave.value)
        assertEquals(1, core.accounts.value.size)
        // One waits: the warning; "Remove anyway" then the confirmation.
        pending = { true }
        core.askRemove(entry.serverId)
        core.leave.await("warning") { it?.step == LeaveStep.WARNING && it.leave == Leave.REMOVE }
        core.leaveAnyway()
        core.leave.await("confirm") { it?.step == LeaveStep.CONFIRM }
        core.confirmRemove()
        core.accounts.await("removed") { it.isEmpty() }
        assertNull(core.leave.value)
    }

    @Test
    fun aFailedAskWarns() = runBlocking<Unit> {
        val core = started()
        val entry = add(core)
        pending = { throw FfiException.Internal("x") }
        core.askLogout(entry.serverId)
        core.leave.await("warning") { it?.step == LeaveStep.WARNING && it.leave == Leave.LOGOUT }
        // "Show password" closes the warning (the save screen opens only in its state).
        core.leaveToSave()
        assertNull(core.leave.value)
        assertFalse(entry.encryption.save.value.open)
    }

    @Test
    fun theAppsMovesReachTheSaveScreenAndNothingIsSaved() = runBlocking<Unit> {
        val core = started()
        val entry = add(core)
        entry.encryption.stateChanged(Encryption.PassphraseToSave)
        core.openEncryption(entry.serverId, EncryptionOpen.SAVE)
        entry.encryption.save.await("shown") { it.passphrase != null }
        core.appHidden()
        assertNull(entry.encryption.save.value.passphrase)
        core.appShown()
        entry.encryption.save.await("shown again") { it.passphrase != null }
        assertEquals(2, reads.get())
        assertFalse("a passphrase in the saved state", core.savedNav().toString().contains(MARK))
        // Another account on screen: this one's screen closes.
        val other = add(core)
        core.select(other.serverId)
        entry.encryption.save.await("closed") { !it.open }
        assertNull(entry.encryption.save.value.passphrase)
        for (l in logs) assertFalse("a passphrase in a log line", l.contains(MARK))
        assertTrue(core.accounts.value.size == 2)
    }

    /** The line over the generated password ([EncryptionRules.untilClosed]) goes by this. */
    @Test
    fun theSaveScreenKnowsWhereThePasswordIsKept() = runBlocking<Unit> {
        val asked = AtomicInteger()
        var usable = false
        val core = started { real ->
            object : LifeCalls by real {
                override suspend fun secretsStatus(): SecretsBackend {
                    asked.incrementAndGet()
                    return if (usable) SecretsBackend.PLATFORM else real.secretsStatus()
                }
            }
        }
        core.secrets.await("in memory") { it == SecretsBackend.MEMORY }
        val entry = add(core)
        entry.encryption.stateChanged(Encryption.PassphraseToSave)
        // The storage works by now: asked again when the screen opens, without a trip to the background.
        usable = true
        core.openEncryption(entry.serverId, EncryptionOpen.SAVE)
        core.secrets.await("in the secure storage") { it == SecretsBackend.PLATFORM }
        // Nothing more to ask once it is there.
        entry.encryption.closeSave()
        val before = asked.get()
        core.openEncryption(entry.serverId, EncryptionOpen.SAVE)
        entry.encryption.save.await("shown") { it.passphrase != null }
        assertEquals(before, asked.get())
    }

    /** "Show password" of the question before leaving opens the same screen. */
    @Test
    fun theSaveScreenOpenedBeforeLeavingAsksWhereThePasswordIsKeptToo() = runBlocking<Unit> {
        var usable = false
        val core = started { real ->
            object : LifeCalls by real {
                override suspend fun secretsStatus(): SecretsBackend =
                    if (usable) SecretsBackend.PLATFORM else real.secretsStatus()
            }
        }
        core.secrets.await("in memory") { it == SecretsBackend.MEMORY }
        val entry = add(core)
        entry.encryption.stateChanged(Encryption.PassphraseToSave)
        pending = { true }
        core.askLogout(entry.serverId)
        core.leave.await("warning") { it?.step == LeaveStep.WARNING }
        usable = true
        core.leaveToSave()
        entry.encryption.save.await("shown") { it.passphrase != null }
        core.secrets.await("in the secure storage") { it == SecretsBackend.PLATFORM }
    }

    @Test
    fun aLatePassOfTheNavigationDoesNotCloseWhatWasOpenedSince() = runBlocking<Unit> {
        val core = started()
        val entry = add(core)
        val other = add(core)
        core.select(entry.serverId)
        entry.encryption.stateChanged(Encryption.PassphraseToSave)
        core.openEncryption(entry.serverId, EncryptionOpen.SAVE)
        entry.encryption.save.await("shown") { it.passphrase != null }
        // The collector's pass for the other account on screen is held before its decision on this one.
        val entered = kotlinx.coroutines.CompletableDeferred<Unit>()
        val gate = java.util.concurrent.CountDownLatch(1)
        val once = java.util.concurrent.atomic.AtomicBoolean()
        entry.encryption.deciding = {
            if (once.compareAndSet(false, true)) {
                entered.complete(Unit)
                gate.await(10, java.util.concurrent.TimeUnit.SECONDS)
            }
        }
        val before = entry.encryption.decided
        try {
            core.select(other.serverId)
            kotlinx.coroutines.withTimeout(10_000) { entered.await() }
            // Meanwhile this account is back on screen, its screen still open.
            core.select(entry.serverId)
        } finally {
            gate.countDown()
        }
        waitUntil("the held decision taken") { entry.encryption.decided > before }
        assertTrue("a late pass closed the screen", entry.encryption.save.value.open)
        entry.encryption.deciding = null
    }

    private companion object {
        const val MARK = "GENERATED-PASSPHRASE-MARK"
    }
}
