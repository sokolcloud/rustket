package io.github.sokolcloud.rustket

import android.app.Activity
import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ForegroundTracker
import io.github.sokolcloud.rustket.app.NetworkReporter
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

    /** The app's state over [rustket]: accounts, navigation, lifecycle, links. */
    lateinit var core: AppCore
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
        // Only a debug build talks to http:// servers that are not this device (the dev server).
        rustket.setAllowCleartext(BuildConfig.DEBUG)
        core = AppCore(
            rustket,
            debug = BuildConfig.DEBUG,
            clock = SystemClock::elapsedRealtime,
            log = { Log.d(TAG, it) },
        )
        core.launch()
        trackForeground()
        watchNetwork()
    }

    /** `suspend()` when the last activity stops, `resume()` when one starts again (not on rotation). */
    private fun trackForeground() {
        val tracker = ForegroundTracker(
            onBackground = core.lifecycle::background,
            onForeground = core.lifecycle::foreground,
        )
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) = tracker.activityStarted()

            override fun onActivityStopped(activity: Activity) =
                tracker.activityStopped(activity.isChangingConfigurations)

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit

            override fun onActivityResumed(activity: Activity) = Unit

            override fun onActivityPaused(activity: Activity) = Unit

            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

            override fun onActivityDestroyed(activity: Activity) = Unit
        })
    }

    /**
     * The default network, for `network_changed`. Registered once for the life of the process
     * (the core ignores reports while suspended), so it is never unregistered.
     */
    private fun watchNetwork() {
        val connectivity = getSystemService(ConnectivityManager::class.java) ?: return
        // The default network now: the callback announces it first, which is no change. With
        // none (an offline start) the first network the callback announces is one.
        val reporter = NetworkReporter(connectivity.activeNetwork?.networkHandle, core::networkChanged)
        try {
            connectivity.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = reporter.available(network.networkHandle)

                override fun onLost(network: Network) = reporter.lost(network.networkHandle)
            })
        } catch (e: RuntimeException) {
            Log.w(TAG, "no network callback: ${e.javaClass.simpleName}")
        }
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
