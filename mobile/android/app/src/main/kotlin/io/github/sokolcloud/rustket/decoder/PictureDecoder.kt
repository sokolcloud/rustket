package io.github.sokolcloud.rustket.decoder

import android.app.ActivityManager
import android.content.Context
import android.graphics.Bitmap
import android.os.Build
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.suspendCancellableCoroutine

/** What the picture process has to tell without being asked. */
interface PictureDecoderEvents {
    /** [PictureDecoder.available] changed. Called on any thread. */
    fun availableChanged()

    /** The file named by a [Decoded.Resting] may be asked for again. */
    fun restEnded(file: String)
}

/**
 * Decodes pictures that members sent, in a process of their own ([PictureService]); HEIC and AVIF
 * in the app ([HeifHere]). The app never decodes instead when that process cannot be had.
 */
class PictureDecoder<T : Any> internal constructor(
    system: DecoderSystem<T>,
    loop: Loop,
    threads: Executor,
    idleMs: Long,
    log: (String) -> Unit,
    events: PictureDecoderEvents,
    private val heif: HeifHere<T>,
    /** The way to the process of what moves; null: nothing plays. */
    private val films: DecoderSystem<T>? = null,
) {
    private val free: (T) -> Unit = system::free
    private val pictures = system

    internal val link = DecoderLink<T>(system, loop, threads, idleMs, log, events::availableChanged, events::restEnded)

    /** One picture plays at a time, in a process that goes with it. What it does is no matter for [available]. */
    internal val moving = films?.let { DecoderLink<Boolean>(it, loop, threads, idleMs = 0, { line -> log("moving, $line") }, {}, {}, parallel = 1) }

    /** False while the app's screens are hidden, and while the picture process cannot be had. */
    val available: StateFlow<Boolean> get() = link.available

    /**
     * Cancelling the caller takes the picture out of the queue; one already being decoded is freed when it is done.
     * Reads the file first: not on the main thread. A file on the disk that cannot be read is an `IOException`.
     */
    internal suspend fun decode(request: PictureRequest): Decoded<T> {
        if (Wire.isHeif(request.source.head())) return heif.picture(request)
        val file = request.source.id()
        return suspendCancellableCoroutine { caller ->
            val job = DecoderLink.Job<T>(
                file, request, if (request.front) DecoderLink.LAST_MS else null, free,
                answer = { result -> caller.resume(result) { _, late, _ -> (late as? Decoded.Picture)?.let { free(it.picture) } } },
                talk = { Session(pictures, it, request).run() },
            )
            caller.invokeOnCancellation { link.leave(job) }
            link.submit(job)
        }
    }

    /**
     * Plays a GIF or a WebP that moves ([PictureRequest.side]: the longer side it is brought to); null: nothing plays
     * here. [plays]: at once, else it shows its first frame.
     */
    internal fun player(plays: Boolean, request: (asked: Boolean) -> PictureRequest): Player<T>? =
        if (films == null || moving == null) null else Player(moving, films, plays, request)

    /** A picture may follow soon. */
    fun expect() = link.expect()

    /** A person tapped for a picture. */
    fun asked() = link.asked()

    /** The app's first screen is there. */
    fun shown() {
        link.shown()
        moving?.shown()
    }

    /** The app's last screen went. */
    fun hidden() {
        link.hidden()
        moving?.hidden()
    }

    companion object {
        /** The decoder over [service], a [PictureService]. */
        internal fun of(
            context: Context,
            events: PictureDecoderEvents,
            service: Class<out PictureService> = PictureService::class.java,
            smallPipes: Boolean = false,
            moving: Class<out PictureService> = MovingPictureService::class.java,
        ): PictureDecoder<Bitmap> {
            val low = context.getSystemService(ActivityManager::class.java)?.isLowRamDevice == true
            val loop = SystemLoop()
            return PictureDecoder(
                system = AndroidDecoderSystem(context.applicationContext, service, smallPipes),
                loop = loop,
                threads = Executors.newCachedThreadPool { Thread(it, "picture-calls").apply { isDaemon = true } },
                idleMs = if (low) DecoderLink.IDLE_LOW_MS else DecoderLink.IDLE_MS,
                log = { Log.i(TAG, it) },
                events = events,
                heif = HeifHere(loop, free = Bitmap::recycle, decode = ::decodeHere),
                // The system plays them from Android 9 on.
                films = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) AndroidDecoderSystem(context.applicationContext, moving) else null,
            )
        }

        fun of(context: Context, events: PictureDecoderEvents): PictureDecoder<Bitmap> = of(context, events, PictureService::class.java)

        private const val TAG = "PictureDecoder"
    }
}

/** A thread of its own, on the clock that stands still while the phone sleeps. */
private class SystemLoop : Loop {
    private val executor = ScheduledThreadPoolExecutor(1) { Thread(it, "picture-link").apply { isDaemon = true } }
        .apply { removeOnCancelPolicy = true }

    override fun now(): Long = SystemClock.uptimeMillis()

    override fun post(block: () -> Unit) = executor.execute(block)

    override fun later(ms: Long, block: () -> Unit): Loop.Timer {
        val timer = executor.schedule(block, ms, TimeUnit.MILLISECONDS)
        return Loop.Timer { timer.cancel(false) }
    }
}
