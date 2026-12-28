package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Asset
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.SyncStatus
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * A password login against the REST stub. The stub speaks only HTTP: its WebSocket endpoint
 * answers 404, which the session runner treats as a transient failure
 * (rustket-core `session/runner.rs`, `is_retryable`), so the account is `SignedIn` while its
 * connection goes Connecting → Reconnecting (attempt n, retry in 2^n s, the 404 as its reason)
 * and no sync starts
 * (sync needs the session). The REST calls that use the account's own client work.
 */
class SignedInTest {
    private var world: StubWorld? = null
    private val w get() = checkNotNull(world)
    private val clientGone = CountDownLatch(1)
    private val png = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 1, 2, 3)

    @Before
    fun start() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        world = StubWorld()
        w.stub.route("GET", "/avatar/alice", RestStub.Reply(200, "image/png", png))
        w.stub.route("GET", "/avatar/endless", RestStub.Reply.trickle("image/png") { clientGone.countDown() })
    }

    @After
    fun stop() {
        world?.close()
    }

    @Test
    fun signedInWithoutASessionShowsTheRetries() = runBlocking<Unit> {
        AccountFlows(w.account).use { flows ->
            w.signIn()
            val state = flows.state.await("the first retry of the session start") {
                it.connection is Connection.Reconnecting
            }
            assertEquals(AccountPhase.SignedIn, state.phase)
            // The reason says the WebSocket was refused with the stub's 404.
            val refused = ErrorInfo(ErrorKind.Server, "WebSocket handshake answered with HTTP 404")
            val retry = state.connection as Connection.Reconnecting
            assertEquals(1u, retry.attempt)
            assertEquals(refused, retry.reason)
            // Two seconds and up to half as much more: clients refused together do not come back together.
            assertTrue("${retry.retryInMs}", checkNotNull(retry.retryInMs) in 2_000uL..3_000uL)
            assertEquals(SyncStatus.Idle, state.sync)
            assertNull(state.login)
            val me = checkNotNull(state.me)
            assertEquals(StubWorld.UID, me.userId)
            assertEquals("alice", me.username)
            assertTrue(w.account.info().signedIn)
            // The session asked for the WebSocket and got the 404.
            w.stub.awaitRequest("GET", "/websocket")
        }
    }

    @Test
    fun fetchAssetReturnsBytesAndSendsTheCredentials() = runBlocking<Unit> {
        w.signIn()
        val asset = w.account.fetchAsset("${w.stub.url}/avatar/alice?rc_uid=x&rc_token=y")
        assertArrayEquals(png, asset.bytes)
        assertEquals("image/png", asset.contentType)
        val request = w.stub.requestsTo("GET", "/avatar/alice").single()
        assertEquals(StubWorld.UID, request.header("x-user-id"))
        // Compared without a message, so a mismatch prints no token.
        assertTrue(request.header("x-auth-token") == StubWorld.TOKEN)
        assertTrue("the host's rc_token is dropped", request.query == null || !request.query.contains("rc_token"))
        expectThrows<FfiException.InvalidArgument>("an address of another origin") {
            w.account.fetchAsset("https://example.com/avatar/alice")
        }
    }

    @Test
    fun cancelledFetchAssetDropsTheDownloadAndTheAccountStaysUsable() = runBlocking<Unit> {
        w.signIn()
        val call = async(Dispatchers.Default, start = CoroutineStart.UNDISPATCHED) {
            w.account.fetchAsset("${w.stub.url}/avatar/endless")
        }
        w.stub.awaitRequest("GET", "/avatar/endless")
        // The download is running: the client keeps reading.
        assertFalse("the client left before the cancel", clientGone.await(300, TimeUnit.MILLISECONDS))
        val started = System.nanoTime()
        call.cancel()
        val outcome: Result<Asset> = withTimeout(2_000) { runCatching { call.await() } }
        val elapsedMs = (System.nanoTime() - started) / 1_000_000
        assertTrue("ended with ${outcome.exceptionOrNull()}", outcome.exceptionOrNull() is CancellationException)
        assertTrue("took $elapsedMs ms", elapsedMs < 2_000)
        // The facade dropped the connection: the stub's next write failed.
        assertTrue("the download went on after the cancel", clientGone.await(2, TimeUnit.SECONDS))
        // The next download works.
        assertArrayEquals(png, w.account.fetchAsset("${w.stub.url}/avatar/alice").bytes)
    }

    @Test
    fun logoutSignsOutAndRevokes() = runBlocking<Unit> {
        w.signIn()
        w.account.logout(false)
        val state = w.account.state()
        assertEquals(AccountPhase.SignedOut(null), state.phase)
        assertNull(state.me)
        val logout = w.stub.awaitRequest("POST", "/api/v1/logout")
        assertEquals(StubWorld.UID, logout.header("x-user-id"))
        expectThrows<FfiException.NotSignedIn>("logout when signed out") { w.account.logout(false) }
        expectThrows<FfiException.NotSignedIn>("fetchAsset when signed out") {
            w.account.fetchAsset("${w.stub.url}/avatar/alice")
        }
    }
}
