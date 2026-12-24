package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import java.io.FileInputStream
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first

/**
 * HEIC and AVIF are decoded in the app's own process, under the header check: the system reads them
 * in its media services, which an isolated process cannot reach ([Wire.isHeif]). One at a time on a
 * thread of its own; one that does not come back within [LIMIT_MS] is given up, and while its
 * thread is still away every other one is the file it is, in the viewer "not now".
 */
internal class HeifHere<T : Any>(
    private val loop: Loop,
    private val free: (T) -> Unit,
    private val thread: Executor = Executors.newSingleThreadExecutor { Thread(it, "heif").apply { isDaemon = true } },
    private val decode: (PictureRequest) -> T?,
) {
    private enum class Turn { FREE, TAKEN, STUCK }

    private val turn = MutableStateFlow(Turn.FREE)

    suspend fun picture(request: PictureRequest): Decoded<T> {
        do {
            if (turn.first { it != Turn.TAKEN } == Turn.STUCK) return if (request.front) Decoded.Passing else Decoded.Cannot
        } while (!turn.compareAndSet(Turn.FREE, Turn.TAKEN))
        val answer = CompletableDeferred<Decoded<T>>()
        val lock = Any()
        var back = false
        var given: T? = null
        // The caller left, or was told already.
        var over = false
        val timer = loop.later(LIMIT_MS) {
            synchronized(lock) {
                if (back) return@later
                over = true
                turn.value = Turn.STUCK
            }
            answer.complete(Decoded.Cannot)
        }
        thread.execute {
            val picture = try {
                decode(request)
            } catch (_: Exception) {
                null
            } catch (_: OutOfMemoryError) {
                null
            }
            timer.cancel()
            synchronized(lock) {
                back = true
                if (over) picture?.let(free) else given = picture
                turn.value = Turn.FREE
            }
            answer.complete(picture?.let { Decoded.Picture(it) } ?: Decoded.Cannot)
        }
        try {
            return answer.await()
        } catch (e: CancellationException) {
            synchronized(lock) {
                over = true
                given?.let(free)
            }
            throw e
        }
    }

    companion object {
        const val LIMIT_MS = 30_000L
    }
}

/** What the picture process does, in the app. */
internal fun decodeHere(request: PictureRequest): Bitmap? {
    fun decode(from: Raw): Bitmap? {
        val size = PlatformWork.bounds(from) ?: return null
        val plan = request.plan(size.width, size.height) ?: return null
        return PlatformWork.picture(from, plan)
    }
    return when (val source = request.source) {
        is PictureSource.Bytes -> decode(Raw.Bytes(source.bytes))
        // Judged as it is opened now: this process decodes nothing else, also when the file was replaced since.
        is PictureSource.OnDisk -> FileInputStream(source.file).use { if (Wire.isHeif(headOf(it))) decode(Raw.Open(it.fd)) else null }
    }
}
