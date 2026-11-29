package io.github.sokolcloud.rustket

import android.app.Application
import android.util.Log
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.setLogSink
import java.io.File

class RustketApp : Application() {
    /** The process-wide core. */
    lateinit var rustket: Rustket
        private set

    override fun onCreate() {
        super.onCreate()
        try {
            NativeBridge.initTls(applicationContext)
        } catch (e: RuntimeException) {
            // Network calls of the core then fail with NotInitialized; the rest still works.
            Log.e(TAG, "initTls failed", e)
        }
        try {
            setLogSink(AndroidLogSink, if (BuildConfig.DEBUG) LogLevel.DEBUG else LogLevel.INFO)
        } catch (e: FfiException) {
            Log.w(TAG, "log sink not installed: ${e.message}")
        }
        rustket = Rustket.withHostSecrets(hostDirs(), KeystoreSecretStore(this))
    }

    private fun hostDirs(): HostDirs {
        fun dir(parent: File, name: String): String {
            val dir = File(parent, name)
            if (!dir.isDirectory && !dir.mkdirs()) {
                Log.w(TAG, "cannot create $dir")
            }
            return dir.absolutePath
        }
        return HostDirs(
            configDir = dir(filesDir, "config"),
            dataDir = dir(filesDir, "data"),
            cacheDir = dir(noBackupFilesDir, "cache"),
        )
    }

    private companion object {
        const val TAG = "RustketApp"
    }
}
