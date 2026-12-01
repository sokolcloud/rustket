package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SyncStatus
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * suspend, resume and networkChanged through the bindings. Only a signed-in account shows
 * `Suspended` (signed-out ones keep their phase), so the account signs in against the stub
 * first; its session cannot connect there (see SignedInTest).
 */
class LifecycleTest {
    private var world: StubWorld? = null
    private val w get() = checkNotNull(world)

    @Before
    fun start() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        world = StubWorld()
    }

    @After
    fun stop() {
        world?.close()
    }

    @Test
    fun suspendAndResumeASignedInAccount() = runBlocking<Unit> {
        AccountFlows(w.account).use { flows ->
            w.signIn()
            w.rustket.suspend()
            val suspended = w.account.state()
            assertEquals(AccountPhase.Suspended, suspended.phase)
            assertEquals(Connection.Offline, suspended.connection)
            assertEquals(SyncStatus.Idle, suspended.sync)
            flows.state.await("Suspended in the flow") { it.phase == AccountPhase.Suspended }
            // Again while suspended: nothing changes.
            w.rustket.suspend()
            assertEquals(AccountPhase.Suspended, w.account.state().phase)

            w.rustket.resume()
            val resumed = flows.state.await("signed in and connecting again") {
                it.phase == AccountPhase.SignedIn && it.connection != Connection.Offline
            }
            assertTrue(resumed.connection.toString(), resumed.connection is Connection.Connecting || resumed.connection is Connection.Reconnecting)
            assertEquals(StubWorld.UID, resumed.me?.userId)
        }
    }

    @Test
    fun signedOutAccountKeepsItsPhase() = runBlocking<Unit> {
        val before = w.account.state().phase
        assertTrue(before.toString(), before is AccountPhase.SignedOut)
        w.rustket.suspend()
        assertEquals(before, w.account.state().phase)
        w.rustket.resume()
        assertEquals(before, w.account.state().phase)
    }

    @Test
    fun networkChangesDoNotThrow() = runBlocking<Unit> {
        w.signIn()
        w.rustket.networkChanged(false)
        w.rustket.networkChanged(true)
        w.rustket.networkChanged(true)
        assertEquals(AccountPhase.SignedIn, w.account.state().phase)
    }

    @Test
    fun lifecycleCallsWithoutAccountsOrBeforeStart() = runBlocking<Unit> {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            // Before start: resume and networkChanged do nothing.
            rustket.resume()
            rustket.networkChanged(true)
            rustket.start()
            rustket.suspend()
            rustket.resume()
            rustket.networkChanged(false)
            rustket.networkChanged(true)
            assertEquals(emptyList<Any>(), rustket.accounts())
        }
    }
}
