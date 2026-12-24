package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first

/**
 * HEIC and AVIF are decoded in the app's own process, under the header check: the system reads them
 * in its media services, which an isolated process cannot reach ([Wire.isHeif]). One at a time on a
 * thread of its own; one that does not come back within [LIMIT_MS] is given up, and while its
 * thread is still away every other one is the file it is.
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
            if (turn.first { it != Turn.TAKEN } == Turn.STUCK) return Decoded.Cannot
        } while (!turn.compareAndSet(Turn.FREE, Turn.TAKEN))
        val answer = CompletableDeferred<Decoded<T>>()
        val timer = loop.later(LIMIT_MS) {
            synchronized(answer) { if (answer.complete(Decoded.Cannot)) turn.value = Turn.STUCK }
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
            synchronized(answer) {
                if (!answer.complete(picture?.let { Decoded.Picture(it) } ?: Decoded.Cannot)) picture?.let(free)
                turn.value = Turn.FREE
            }
        }
        return answer.await()
    }

    companion object {
        const val LIMIT_MS = 30_000L
    }
}

/** What the picture process does, in the app. */
internal fun decodeHere(request: PictureRequest): Bitmap? {
    val size = PlatformWork.bounds(request.bytes) ?: return null
    val plan = request.plan(size.width, size.height) ?: return null
    return PlatformWork.picture(request.bytes, plan)
}
