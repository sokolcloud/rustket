package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LoginServiceKind
import io.github.sokolcloud.rustket.ffi.Rustket
import java.net.InetAddress
import java.net.ServerSocket
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** probeServer, addServer, accounts and removeServer against a REST stub on 127.0.0.1. */
class ServersTest {
    private lateinit var stub: RestStub

    @Before
    fun startStub() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        stub = RestStub()
    }

    @After
    fun stopStub() {
        if (::stub.isInitialized) stub.close()
    }

    @Test
    fun probeReadsInfoAndLoginOptions() = runBlocking<Unit> {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            rustket.start()
            val info = rustket.probeServer("  ${stub.url}/?x=1 ").use { it.info() }
            assertEquals(stub.url, info.url)
            assertEquals("8.9", info.version)
            assertEquals(RestStub.SITE_NAME, info.siteName)
            assertTrue(info.login.form)
            assertFalse(info.login.ldap)
            assertNull(info.existingServerId)
            // settings_oauth.json: the services the server shows, in its order.
            assertEquals(
                listOf(
                    "cas" to LoginServiceKind.CAS,
                    "gitlab" to LoginServiceKind.O_AUTH,
                    "google" to LoginServiceKind.O_AUTH,
                    "github" to LoginServiceKind.O_AUTH,
                    "keycloak" to LoginServiceKind.O_AUTH,
                    "saml" to LoginServiceKind.SAML,
                ),
                info.login.services.map { it.name to it.kind },
            )
            assertEquals("Company SSO", info.login.services.last().label)
            assertEquals(1, stub.requestsTo("GET", "/api/info").size)
        }
    }

    @Test
    fun addListRefuseDuplicateAndRemove() = runBlocking<Unit> {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            assertEquals(emptyList<Any>(), rustket.start())
            val account = rustket.probeServer(stub.url).use { rustket.addServer(it) }
            val id = account.serverId()
            val listed = rustket.accounts()
            assertEquals(listOf(id), listed.map { it.serverId })
            assertEquals(stub.url, listed.single().url)
            assertEquals(RestStub.SITE_NAME, listed.single().name)
            assertFalse(listed.single().signedIn)
            assertEquals(id, rustket.account(id).serverId())

            rustket.probeServer(stub.url).use { again ->
                assertEquals(id, again.info().existingServerId)
                val e = expectThrows<FfiException.ServerExists>("second addServer") { rustket.addServer(again) }
                assertEquals(id, e.serverId)
            }

            rustket.removeServer(id)
            assertEquals(emptyList<Any>(), rustket.accounts())
            expectThrows<FfiException.UnknownServer>("account of a removed server") { rustket.account(id) }
            expectThrows<FfiException.UnknownServer>("second removeServer") { rustket.removeServer(id) }
            // A handle the host still holds only knows its id.
            assertEquals(id, account.info().serverId)
            assertEquals("", account.info().url)
            account.close()
        }
    }

    @Test
    fun addServerBeforeStartIsNotInitialized() = runBlocking<Unit> {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            rustket.probeServer(stub.url).use { candidate ->
                expectThrows<FfiException.NotInitialized>("addServer before start") { rustket.addServer(candidate) }
            }
        }
    }

    @Test
    fun webPageIsNotRocketChat() = runBlocking<Unit> {
        stub.answerEverything(RestStub.Reply.html("<html><body>Welcome</body></html>"))
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            rustket.start()
            expectThrows<FfiException.NotRocketChat>("probe of a web site") { rustket.probeServer(stub.url) }
            assertTrue(stub.requests.isNotEmpty())
        }
    }

    @Test
    fun closedPortIsNetwork() = runBlocking<Unit> {
        // A port that was free a moment ago: nothing listens there.
        val port = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { it.localPort }
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            rustket.start()
            expectThrows<FfiException.Network>("probe of a closed port") {
                rustket.probeServer("http://127.0.0.1:$port")
            }
        }
    }
}
