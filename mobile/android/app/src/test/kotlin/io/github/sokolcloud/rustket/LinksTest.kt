package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LinkOutcome
import io.github.sokolcloud.rustket.ffi.Rustket
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * handleUrl with the outcomes crates/rustket-ffi/tests/browser_login.rs expects: a room link
 * of a configured server, of an unknown server, a text that is no link, an auth link nobody
 * asked for. Failures must be FfiException, nothing else.
 */
class LinksTest {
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

    private suspend fun handle(url: String): LinkOutcome = try {
        w.rustket.handleUrl(url)
    } catch (e: FfiException) {
        throw AssertionError("handleUrl failed with $e", e)
    }

    @Test
    fun roomLinkOfAConfiguredServer() = runBlocking<Unit> {
        assertEquals(
            LinkOutcome.OpenRoom(w.account.serverId(), "R1", "channel/general"),
            handle("rocketchat://room?host=${w.stub.url}&rid=R1&path=channel/general"),
        )
    }

    @Test
    fun roomLinkOfAnUnknownServerOffersToAddIt() = runBlocking<Unit> {
        assertEquals(
            LinkOutcome.OfferAddServer("https://chat.example.com"),
            handle("rocketchat://room?host=https://chat.example.com&rid=R1&path=channel/general"),
        )
    }

    @Test
    fun textsThatAreNoLinkAreIgnored() = runBlocking<Unit> {
        for (text in listOf("not a link", "", "https://example.com/", "rocketchat://auth")) {
            assertEquals(text, LinkOutcome.Ignored, handle(text))
        }
    }

    @Test
    fun authLinkNobodyAskedForIsIgnored() = runBlocking<Unit> {
        val token = StubWorld.TOKEN
        assertEquals(
            LinkOutcome.Ignored,
            handle("rocketchat://auth?host=${w.stub.url}&userId=${StubWorld.UID}&token=$token"),
        )
        assertEquals(
            LinkOutcome.Ignored,
            handle("rocketchat://auth?host=${w.stub.url}&type=saml&credentialToken=T"),
        )
        // Nothing was asked of the server with the link's token.
        assertTrue(w.stub.paths().toString(), w.stub.requestsTo("GET", "/api/v1/me").isEmpty())
        assertTrue(w.stub.requestsTo("POST", "/api/v1/login").isEmpty())
    }

    @Test
    fun beforeStartIsNotInitialized() = runBlocking<Unit> {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            expectThrows<FfiException.NotInitialized>("handleUrl before start") {
                rustket.handleUrl("rocketchat://room?host=https://chat.example.com&rid=R1")
            }
        }
    }
}
