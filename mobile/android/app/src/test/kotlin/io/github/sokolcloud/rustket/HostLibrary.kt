package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.LogSink
import io.github.sokolcloud.rustket.ffi.setLogSink
import java.io.File
import java.nio.file.Files
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assume.assumeTrue

/** The host build of librustket_ffi that app/build.gradle.kts passes to the test JVM. */
object HostLibrary {
    private const val PROPERTY = "uniffi.component.rustket_ffi.libraryOverride"

    /** The directories of [tempDirs], deleted with their contents when the test JVM ends. */
    private val created = ConcurrentLinkedQueue<File>()

    init {
        Runtime.getRuntime().addShutdownHook(
            Thread({ created.forEach { it.deleteRecursively() } }, "rustket-test-cleanup"),
        )
    }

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
    fun assumeNoProxyFor127() = assumeNoProxyFor("127.0.0.1")

    /** [assumeNoProxyFor127] for any host (the live server's, for example `localhost`). */
    fun assumeNoProxyFor(host: String) {
        fun env(name: String) = System.getenv(name)?.takeIf { it.isNotBlank() }
        val proxy = listOf("HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy").firstNotNullOfOrNull(::env)
        val noProxy = (env("NO_PROXY") ?: env("no_proxy") ?: "").split(',').map { it.trim() }
        val bypassed = noProxy.any { it == "*" || it == host || it.startsWith("$host/") }
        if (proxy != null && !bypassed) {
            System.err.println("SKIPPED: a proxy is set in the environment and NO_PROXY lacks $host")
        }
        assumeTrue("a proxy is set in the environment and NO_PROXY lacks $host", proxy == null || bypassed)
    }

    /**
     * The live server of the opt-in tests (`-Prustket.liveServer=http://localhost:3000`);
     * skips the calling test without it.
     */
    fun assumeLiveServer(): String {
        val url = System.getProperty("rustket.liveServer")?.trim()?.takeIf { it.isNotEmpty() }
        if (url == null) {
            System.err.println("SKIPPED: no live server; pass -Prustket.liveServer=http://localhost:3000")
        }
        assumeTrue("no live server; pass -Prustket.liveServer=http://localhost:3000", url != null)
        return checkNotNull(url)
    }

    fun tempDirs(): HostDirs {
        // deleteOnExit cannot remove a directory that is not empty: the shutdown hook above
        // deletes the whole tree.
        val base = Files.createTempDirectory("rustket-test").toFile()
        created += base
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
