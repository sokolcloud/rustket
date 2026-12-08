package io.github.sokolcloud.rustket

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.ffi.FfiException
import java.io.IOException
import java.net.InetAddress
import java.security.KeyStore
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Many TLS handshakes, sequential and from several threads at once, each rejected by the
 * platform verifier, in the app's process with the app's log sink (debug level in a debug
 * build). rustls-platform-verifier attaches the Rust worker to the JVM for each check and the
 * `jni` crate logs inside that attachment; a log sink called on that worker (a JNA callback)
 * could detach it there, and the process aborted ("JNI calls without being attached"). Every
 * worker of the runtime ends up verifying more than once here.
 */
@RunWith(AndroidJUnit4::class)
class TlsHandshakeLoopTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext
        .applicationContext as RustketApp

    @Test
    fun repeatedHandshakesAreRejectedWithoutAnAbort() = runBlocking {
        withServer { url, handshakes ->
            repeat(SEQUENTIAL) { i ->
                Log.i(TAG, "sequential handshake $i")
                expectRejected(url)
            }
            assertTrue("${handshakes.get()} handshakes", handshakes.get() >= SEQUENTIAL)
        }
    }

    @Test
    fun concurrentHandshakesAreRejectedWithoutAnAbort() = runBlocking {
        withServer { url, handshakes ->
            (0 until THREADS).map { t ->
                async(Dispatchers.Default) {
                    repeat(PER_THREAD) { i ->
                        Log.i(TAG, "handshake $i of caller $t")
                        expectRejected(url)
                    }
                }
            }.awaitAll()
            assertTrue("${handshakes.get()} handshakes", handshakes.get() >= THREADS * PER_THREAD)
        }
    }

    private suspend fun expectRejected(url: String) {
        try {
            app.rustket.serverInfo(url)
            fail("a self-signed certificate was accepted")
        } catch (e: FfiException.Certificate) {
            // expected
        }
    }

    /** Runs [block] against a self-signed server on 127.0.0.1 that handshakes every connection. */
    private suspend fun withServer(block: suspend (String, AtomicInteger) -> Unit) {
        val handshakes = AtomicInteger()
        val server = tlsServer()
        val acceptor = Thread {
            while (!server.isClosed) {
                val socket = try {
                    server.accept() as SSLSocket
                } catch (e: IOException) {
                    break // closed by the test
                }
                handshakes.incrementAndGet()
                Thread {
                    socket.use {
                        try {
                            it.startHandshake()
                        } catch (e: IOException) {
                            // The client aborts the handshake.
                        }
                    }
                }.apply { isDaemon = true; start() }
            }
        }.apply { isDaemon = true; start() }
        try {
            block("https://127.0.0.1:${server.localPort}", handshakes)
        } finally {
            server.close()
            acceptor.join(5_000)
        }
    }

    private fun tlsServer(): SSLServerSocket {
        // The certificate of NativeCoreTest: self-signed EC for IP 127.0.0.1.
        val testContext = InstrumentationRegistry.getInstrumentation().context
        val keyStore = KeyStore.getInstance("PKCS12")
        testContext.assets.open("tls-test-server.p12").use { keyStore.load(it, PASSWORD) }
        val keyManagers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
            .apply { init(keyStore, PASSWORD) }
            .keyManagers
        val tls = SSLContext.getInstance("TLS").apply { init(keyManagers, null, null) }
        return tls.serverSocketFactory
            .createServerSocket(0, 50, InetAddress.getByName("127.0.0.1")) as SSLServerSocket
    }

    private companion object {
        const val TAG = "TlsHandshakeLoopTest"
        const val SEQUENTIAL = 12
        const val THREADS = 4
        const val PER_THREAD = 6
        val PASSWORD = "rustket-test".toCharArray()
    }
}
