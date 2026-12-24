package io.github.sokolcloud.rustket.decoder

import android.app.ActivityManager
import android.content.Context
import android.graphics.Bitmap
import android.os.SystemClock
import android.util.Log
import java.security.MessageDigest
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
) {
    private val free: (T) -> Unit = system::free

    internal val link = DecoderLink(system, loop, threads, idleMs, log, events::availableChanged, events::restEnded)

    /** False while the app's screens are hidden, and while the picture process cannot be had. */
    val available: StateFlow<Boolean> get() = link.available

    /** Cancelling the caller takes the picture out of the queue; one already being decoded is freed when it is done. */
    internal suspend fun decode(request: PictureRequest): Decoded<T> {
        if (Wire.isHeif(request.bytes)) return heif.picture(request)
        val file = FileId.of(request.bytes)
        return suspendCancellableCoroutine { caller ->
            val job = DecoderLink.Job(file, request, free) { result: Decoded<T> ->
                caller.resume(result) { _, late, _ -> (late as? Decoded.Picture)?.let { free(it.picture) } }
            }
            caller.invokeOnCancellation { link.leave(job) }
            link.submit(job)
        }
    }

    /** A picture may follow soon. */
    fun expect() = link.expect()

    /** A person tapped for a picture. */
    fun asked() = link.asked()

    /** The app's first screen is there. */
    fun shown() = link.shown()

    /** The app's last screen went. */
    fun hidden() = link.hidden()

    companion object {
        /** The decoder over [service], a [PictureService]. */
        internal fun of(
            context: Context,
            events: PictureDecoderEvents,
            service: Class<out PictureService> = PictureService::class.java,
            smallPipes: Boolean = false,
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
            )
        }

        fun of(context: Context, events: PictureDecoderEvents): PictureDecoder<Bitmap> = of(context, events, PictureService::class.java)

        private const val TAG = "PictureDecoder"
    }
}

/**
 * Which file a picture is, whoever sent it and wherever it shows: by all its bytes, for what is held
 * against one file must not fall on another that somebody made to look like it.
 */
internal object FileId {
    fun of(bytes: ByteArray): String = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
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
