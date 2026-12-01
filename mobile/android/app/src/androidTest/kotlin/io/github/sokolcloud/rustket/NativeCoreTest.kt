package io.github.sokolcloud.rustket

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.ffiVersion
import java.io.IOException
import java.net.InetAddress
import java.security.KeyStore
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class NativeCoreTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext
        .applicationContext as RustketApp

    @Test
    fun bindingsLoad() {
        assertEquals(BuildConfig.VERSION_NAME, ffiVersion())
    }

    @Test
    fun initTlsSucceeds() {
        // RustketApp already called it; another call must succeed and do nothing.
        NativeBridge.initTls(app)
    }

    /**
     * A TLS handshake with a self-signed server on 127.0.0.1 that the test runs itself: the
     * certificate reaches the Android trust store through rustls-platform-verifier's JNI calls
     * and is rejected. Fails if initTls did not work or the verifier's Java classes are missing.
     */
    @Test
    fun selfSignedServerIsRejectedByThePlatformVerifier() = runBlocking {
        val handshakes = AtomicInteger()
        val server = tlsServer()
        val thread = Thread {
            while (!server.isClosed) {
                try {
                    (server.accept() as SSLSocket).use { socket ->
                        handshakes.incrementAndGet()
                        try {
                            socket.startHandshake()
                        } catch (e: IOException) {
                            // The client aborts the handshake.
                        }
                    }
                } catch (e: IOException) {
                    // Closed by the test.
                }
            }
        }.apply { isDaemon = true; start() }
        try {
            app.rustket.serverInfo("https://127.0.0.1:${server.localPort}")
            fail("a self-signed certificate was accepted")
        } catch (e: FfiException.Certificate) {
            // expected
        } finally {
            server.close()
            thread.join(5_000)
        }
        assertTrue("the request never reached the test server", handshakes.get() > 0)
    }

    private fun tlsServer(): SSLServerSocket {
        // A self-signed EC certificate for IP 127.0.0.1, generated with keytool (legacy PKCS12).
        val testContext = InstrumentationRegistry.getInstrumentation().context
        val keyStore = KeyStore.getInstance("PKCS12")
        testContext.assets.open("tls-test-server.p12").use { keyStore.load(it, PASSWORD) }
        val keyManagers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
            .apply { init(keyStore, PASSWORD) }
            .keyManagers
        val tls = SSLContext.getInstance("TLS").apply { init(keyManagers, null, null) }
        return tls.serverSocketFactory
            .createServerSocket(0, 1, InetAddress.getByName("127.0.0.1")) as SSLServerSocket
    }

    @Test
    fun appSecretsAreInTheKeystore() = runBlocking {
        assertEquals(SecretsBackend.PLATFORM, app.rustket.secretsStatus().backend)
    }

    /**
     * Needs `-e rustket.liveServer <url>`; without it the test is skipped and contacts nothing.
     */
    @Test
    fun serverInfoOfLiveServer() = runBlocking {
        val url = InstrumentationRegistry.getArguments().getString("rustket.liveServer")
        assumeTrue("instrumentation argument rustket.liveServer is not set", !url.isNullOrBlank())
        // The dev server is plain HTTP (http://10.0.2.2:3000 from the emulator).
        app.rustket.setAllowCleartext(true)
        val info = app.rustket.serverInfo(url!!)
        assertTrue(info.version, Regex("""\d+\.\d+.*""").matches(info.version))
    }

    private companion object {
        val PASSWORD = "rustket-test".toCharArray()
    }
}
