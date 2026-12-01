package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.ConnectionListener
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.ffiVersion
import io.github.sokolcloud.rustket.ffi.hello
import io.github.sokolcloud.rustket.ffi.setLogSink
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test

class FfiTest {
    @Before
    fun needsHostLibrary() = HostLibrary.assume()

    @Test
    fun helloAndVersion() {
        assertEquals(BuildConfig.VERSION_NAME, ffiVersion())
        assertEquals("Hello, JVM, from Rustket ${ffiVersion()}", hello("JVM"))
    }

    @Test
    fun pingReportsStatesInOrder() = runBlocking {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            val states = CopyOnWriteArrayList<ConnectionState>()
            rustket.setConnectionListener(object : ConnectionListener {
                override fun onConnectionState(state: ConnectionState) {
                    states += state
                }
            })
            assertEquals("pong", rustket.ping(10UL))
            assertEquals(listOf(ConnectionState.CONNECTING, ConnectionState.ONLINE), states)
            rustket.setConnectionListener(null)
        }
    }

    @Test
    fun logSinkReceivesRustEvents() = runBlocking {
        TestLogSink.install()
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            // The facade logs a failing listener at debug level.
            rustket.setConnectionListener(object : ConnectionListener {
                override fun onConnectionState(state: ConnectionState) {
                    throw IllegalStateException("listener test failure")
                }
            })
            assertEquals("pong", rustket.ping(0UL))
            rustket.setConnectionListener(null)
        }
        // The sink gets lines on its own Rust thread, a moment later.
        waitUntil("the log event from the Rust side") {
            TestLogSink.events.any { it.message.contains("listener test failure") }
        }
        val event = TestLogSink.events.first { it.message.contains("listener test failure") }
        assertEquals(LogLevel.DEBUG, event.level)
        assertTrue(event.target, event.target.startsWith("rustket_ffi"))
    }

    @Test
    fun secondLogSinkIsRejected() {
        TestLogSink.install()
        try {
            setLogSink(TestLogSink, LogLevel.INFO)
            fail("a second setLogSink succeeded")
        } catch (e: FfiException.InvalidArgument) {
            // expected
        }
    }

    @Test
    fun relativeDirectoryIsRejected() {
        val dirs = HostLibrary.tempDirs().copy(dataDir = "relative/data")
        try {
            Rustket.withMemorySecrets(dirs).close()
            fail("a relative data_dir was accepted")
        } catch (e: FfiException.InvalidArgument) {
            assertTrue(e.reason, e.reason.contains("data_dir"))
        }
    }
}
