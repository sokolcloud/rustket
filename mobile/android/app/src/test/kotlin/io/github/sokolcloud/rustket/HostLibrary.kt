package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.LogSink
import io.github.sokolcloud.rustket.ffi.setLogSink
import java.io.File
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assume.assumeTrue

/** The host build of librustket_ffi that app/build.gradle.kts passes to the test JVM. */
object HostLibrary {
    private const val PROPERTY = "uniffi.component.rustket_ffi.libraryOverride"

    /** Skips the calling test unless the host library is there (touching the bindings loads it). */
    fun assume() {
        val path = System.getProperty(PROPERTY)
        val present = path != null && File(path).isFile
        if (!present) {
            System.err.println(
                "SKIPPED: no host librustket_ffi ($PROPERTY=$path); run mobile/android/build-rust.sh",
            )
        }
        assumeTrue(
            "no host librustket_ffi ($PROPERTY=$path); run mobile/android/build-rust.sh",
            present,
        )
    }

    /**
     * Skips the calling test when a proxy from the environment would carry requests to
     * 127.0.0.1: the core's HTTP client takes it from there and does not bypass loopback.
     */
    fun assumeNoProxyFor127() {
        fun env(name: String) = System.getenv(name)?.takeIf { it.isNotBlank() }
        val proxy = listOf("HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy").firstNotNullOfOrNull(::env)
        val noProxy = (env("NO_PROXY") ?: env("no_proxy") ?: "").split(',').map { it.trim() }
        val bypassed = noProxy.any { it == "*" || it == "127.0.0.1" || it.startsWith("127.0.0.1/") }
        assumeTrue("a proxy is set in the environment and NO_PROXY lacks 127.0.0.1", proxy == null || bypassed)
    }

    fun tempDirs(): HostDirs {
        val base = Files.createTempDirectory("rustket-test").toFile().apply { deleteOnExit() }
        fun dir(name: String) = File(base, name).apply { mkdirs() }.absolutePath
        return HostDirs(configDir = dir("config"), dataDir = dir("data"), cacheDir = dir("cache"))
    }
}

data class LogEvent(val level: LogLevel, val target: String, val message: String)

/** The one log sink of this JVM: set_log_sink accepts a single call per process. */
object TestLogSink : LogSink {
    val events = CopyOnWriteArrayList<LogEvent>()

    @Volatile
    private var installed = false

    override fun log(level: LogLevel, target: String, message: String) {
        events += LogEvent(level, target, message)
    }

    @Synchronized
    fun install() {
        if (!installed) {
            setLogSink(this, LogLevel.DEBUG)
            installed = true
        }
    }
}
