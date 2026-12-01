package io.github.sokolcloud.rustket

import com.sun.net.httpserver.HttpServer
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Rustket
import java.net.InetAddress
import java.net.InetSocketAddress
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test

/** server_info against an HTTP server on 127.0.0.1 that the test runs itself. */
class ServerInfoTest {
    private lateinit var server: HttpServer

    @Before
    fun startServer() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        server = HttpServer.create(InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0)
        server.createContext("/api/info") { exchange ->
            val body = """{"version":"8.9.1","success":true}""".toByteArray()
            exchange.responseHeaders.add("Content-Type", "application/json")
            exchange.sendResponseHeaders(200, body.size.toLong())
            exchange.responseBody.use { it.write(body) }
        }
        server.createContext("/") { exchange ->
            exchange.sendResponseHeaders(404, -1)
            exchange.close()
        }
        server.start()
    }

    @After
    fun stopServer() {
        if (::server.isInitialized) server.stop(0)
    }

    private val base get() = "http://127.0.0.1:${server.address.port}"

    @Test
    fun returnsVersionAndNormalisedUrl() = runBlocking {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            val info = rustket.serverInfo("  $base/ ")
            assertEquals("8.9.1", info.version)
            assertEquals(base, info.url)
        }
    }

    @Test
    fun notFoundIsNotRocketChat() = runBlocking {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            try {
                rustket.serverInfo("$base/elsewhere")
                fail("a server without /api/info was accepted")
            } catch (e: FfiException.NotRocketChat) {
                // expected
            }
        }
    }
}
