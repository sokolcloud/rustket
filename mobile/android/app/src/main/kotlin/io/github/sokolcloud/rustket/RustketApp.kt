package io.github.sokolcloud.rustket

import android.app.Activity
import android.app.Application
import android.content.ComponentCallbacks2
import android.content.Context
import android.graphics.Bitmap
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.Bundle
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.core.content.edit
import io.github.sokolcloud.rustket.age.PlayAge
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.AvatarEvents
import io.github.sokolcloud.rustket.app.ForegroundTracker
import io.github.sokolcloud.rustket.app.LastAccount
import io.github.sokolcloud.rustket.app.LastStarted
import io.github.sokolcloud.rustket.app.NetworkReporter
import io.github.sokolcloud.rustket.app.PictureErrors
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.app.PushCalls
import io.github.sokolcloud.rustket.decoder.PictureDecoder
import io.github.sokolcloud.rustket.decoder.PictureDecoderEvents
import io.github.sokolcloud.rustket.ffi.AppSettings
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.KeepUnsent
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.setLogSink
import io.github.sokolcloud.rustket.push.AndroidPush
import io.github.sokolcloud.rustket.ui.Picture
import io.github.sokolcloud.rustket.uploads.UploadNotices
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob

/** [LastAccount] in a private preferences file: the server's id alone. */
private class SavedLastAccount(context: Context) : LastAccount {
    private val store = context.getSharedPreferences("navigation", Context.MODE_PRIVATE)

    override fun get(): String? = store.getString(KEY, null)

    override fun set(serverId: String) = store.edit { putString(KEY, serverId) }

    private companion object {
        const val KEY = "last_account"
    }
}

class RustketApp : Application() {
    /** The process-wide core. */
    lateinit var rustket: Rustket
        private set

    /** The app's state over [rustket]: accounts, navigation, lifecycle, links. */
    lateinit var core: AppCore
        private set

    /** The way to the process that decodes members' pictures. */
    lateinit var pictureDecoder: PictureDecoder<Bitmap>
        private set

    /** Avatars, message pictures and custom emoji, loaded through each account. */
    lateinit var pictures: PictureLoader<Picture>
        private set

    /** The app's own activity while it is started, for the age check. */
    private val startedActivity = LastStarted<Activity>()

    /** When [onCreate] ended (elapsed realtime), and whether an activity, a push or a button ran in this process since. */
    @Volatile var madeAt = 0L
        private set

    @Volatile var ranBefore = false

    /** The app's settings as shown, for an activity being made; null before [onCreate]. */
    fun appSettingsOrNull(): AppSettings? = if (::core.isInitialized) core.appSettings.value else null

    override fun onCreate() {
        super.onCreate()
        // The picture process starts here too: nothing of the app belongs into it.
        if (!isMainProcess()) return
        try {
            NativeBridge.initTls(applicationContext)
        } catch (e: RuntimeException) {
            // Network calls of the core then fail with NotInitialized; the rest still works.
            Log.e(TAG, "initTls failed", e)
        }
        try {
            // docs/mobile.md, Logging.
            setLogSink(AndroidLogSink, if (BuildConfig.DEBUG) LogLevel.DEBUG else LogLevel.WARN)
        } catch (e: FfiException) {
            Log.w(TAG, "log sink not installed: ${e.message}")
        }
        val push = AndroidPush(this) { core.appSettings.value.language }
        // Every version of the app makes this directory at its first start (hostDirs, below).
        push.prefs.processStarted(ranBefore = File(filesDir, CONFIG_DIR).exists())
        rustket = Rustket.withHostSecrets(hostDirs(), KeystoreSecretStore(this))
        // Only a debug build talks to http:// servers that are not this device (the dev server).
        rustket.setAllowCleartext(BuildConfig.DEBUG)
        // Unsent messages and drafts outlive the process: said at every start, before the core's.
        rustket.setKeepUnsent(KeepUnsent(messages = true, drafts = true, uploads = true, whileSuspended = true))
        pictureDecoder = PictureDecoder.of(
            this,
            object : PictureDecoderEvents {
                override fun availableChanged() = pictures.decoderChanged()

                override fun restEnded(file: String) = pictures.restEnded(file)
            },
        )
        pictures = PictureLoader(
            scope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
            fetch = { serverId, url -> core.fetchAsset(serverId, url) },
            decode = { fetched, key -> Picture.decode(fetched, key, pictureDecoder) },
            sizeOf = Picture::sizeOf,
            classify = PictureErrors::classify,
            // Avatars and a room's pictures share it: an eighth of the heap, at most 64 MiB.
            maxBytes = (Runtime.getRuntime().maxMemory() / 8).coerceAtMost(64L shl 20),
            clock = SystemClock::elapsedRealtime,
            available = { pictureDecoder.available.value },
            expect = pictureDecoder::expect,
            wanted = pictureDecoder::asked,
        )
        core = AppCore(
            rustket,
            debug = BuildConfig.DEBUG,
            // Durations on the monotonic clock; calendar moments (a status's expiry) on the wall clock.
            clock = SystemClock::elapsedRealtime,
            wallClock = System::currentTimeMillis,
            log = { Log.d(TAG, it) },
            avatarEvents = object : AvatarEvents {
                override fun dropAccount(serverId: String) = pictures.dropAccount(serverId)

                override fun changed(serverId: String, username: String?, userId: String?, rid: String?) =
                    pictures.invalidate(serverId, username, userId, rid)

                override fun retry(serverId: String) = pictures.retry(serverId)
            },
            versionName = BuildConfig.VERSION_NAME,
            revision = BuildConfig.GIT_REVISION,
            newSound = ::PlatformSound,
            audioFocus = PlatformAudioFocus(this),
            // The copies of files being sent; the file provider serves the camera's from here too.
            outgoingDir = File(File(cacheDir, CACHE_DIR), OUTGOING_DIR),
            extensionOf = { MimeTypeMap.getSingleton().getExtensionFromMimeType(it) },
            // Notifications in the app's language; the gateway routes by the package name.
            push = push,
            pushCalls = PushCalls.of(rustket, packageName),
            uploadHold = UploadNotices.of(this) { core.appSettings.value.language },
            ageCalls = PlayAge(this, startedActivity::get),
            lastAccount = SavedLastAccount(this),
        )
        core.launch()
        trackForeground()
        watchNetwork()
        madeAt = SystemClock.elapsedRealtime()
    }

    /** Not the isolated picture process ([io.github.sokolcloud.rustket.decoder.PictureService]), nor any other of the app's. */
    private fun isMainProcess(): Boolean {
        if (Process.myUid() != applicationInfo.uid) return false
        val name = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            getProcessName()
        } else {
            File("/proc/self/cmdline").readText().substringBefore('\u0000')
        }
        return name == packageName
    }

    /**
     * The system asks for memory: every decoded picture goes. Hidden screens alone keep the faces
     * ([trackForeground]), and so do the milder levels of an app in use, which before Android 14 may
     * come again and again while somebody scrolls.
     */
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level < TRIM_RUNNING_CRITICAL || level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) return
        if (::pictures.isInitialized) pictures.trimTo(0)
    }

    /**
     * `suspend()` when the last activity stops, `resume()` when one starts (also the first: the
     * core starts suspended, since the process may have been started for a push), not on rotation.
     */
    private fun trackForeground() {
        val tracker = ForegroundTracker(
            // No background playback: the sound stops with the app's screens.
            onBackground = {
                core.audio?.stop()
                pictureDecoder.hidden()
                pictures.hidden()
                core.appHidden()
                core.toBackground()
            },
            onForeground = {
                pictureDecoder.shown()
                pictures.shown()
                core.appShown()
                core.toForeground()
            },
        )
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                // Shows nothing and stands in another app's task.
                if (activity is ShareActivity) return
                // First: the move to the foreground may ask for it. Not a library's own activity.
                if (activity is MainActivity) startedActivity.started(activity)
                tracker.activityStarted()
            }

            override fun onActivityStopped(activity: Activity) {
                if (activity is ShareActivity) return
                startedActivity.stopped(activity)
                tracker.activityStopped(activity.isChangingConfigurations)
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
                ranBefore = true
            }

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
                Log.w(TAG, "cannot create the directory $name")
            }
            return dir.absolutePath
        }
        // The cache lived in no_backup/cache before the files slice and held nothing.
        File(noBackupFilesDir, "cache").takeIf { it.exists() }?.let { old ->
            if (!old.deleteRecursively()) Log.w(TAG, "old cache directory not removed")
        }
        return HostDirs(
            configDir = dir(filesDir, CONFIG_DIR),
            dataDir = dir(filesDir, "data"),
            // In the system's cache: it may clear it, Settings counts it as cache, and the
            // file provider serves the downloads from it (res/xml/file_paths.xml).
            cacheDir = dir(cacheDir, CACHE_DIR),
        )
    }

    private companion object {
        const val TAG = "RustketApp"

        /** The core's configuration directory under the app's files. */
        const val CONFIG_DIR = "config"

        /** The core's cache directory under the app's cache (`<cacheDir>/rustket`). */
        const val CACHE_DIR = "rustket"

        /** The app's copies of picked files being sent (`<cacheDir>/rustket/outgoing`, res/xml/file_paths.xml). */
        const val OUTGOING_DIR = "outgoing"

        /** `ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL`, whose name is deprecated: Android 14 and later never send it. */
        const val TRIM_RUNNING_CRITICAL = 15
    }
}
