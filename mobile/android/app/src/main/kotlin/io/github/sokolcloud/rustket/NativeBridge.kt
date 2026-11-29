package io.github.sokolcloud.rustket

import android.content.Context

/**
 * Plain JNI entry points of librustket_ffi, outside the UniFFI bindings. The bindings load the
 * same library through JNA, which does not bind `Java_*` symbols to `native` methods, hence the
 * explicit [System.loadLibrary].
 */
object NativeBridge {
    init {
        System.loadLibrary("rustket_ffi")
    }

    /**
     * Hands rustls-platform-verifier the JVM and [context] (keep it the application context: it
     * is held for the life of the process). Must succeed before any network call of the facade,
     * which fails with `FfiException.NotInitialized` until then. Later calls do nothing; a
     * failure is thrown as a [RuntimeException].
     */
    external fun initTls(context: Context)
}
