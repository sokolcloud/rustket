package io.github.sokolcloud.rustket

import android.util.Log
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.LogSink

/** Forwards the Rust side's tracing events to logcat, tagged with the Rust target. */
object AndroidLogSink : LogSink {
    override fun log(level: LogLevel, target: String, message: String) {
        val priority = when (level) {
            LogLevel.ERROR -> Log.ERROR
            LogLevel.WARN -> Log.WARN
            LogLevel.INFO -> Log.INFO
            LogLevel.DEBUG -> Log.DEBUG
            LogLevel.TRACE -> Log.VERBOSE
        }
        Log.println(priority, target, message)
    }
}
