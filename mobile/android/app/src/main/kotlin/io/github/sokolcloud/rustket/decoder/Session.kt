package io.github.sokolcloud.rustket.decoder

import java.nio.ByteBuffer
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/** What the caller wants decoded. */
internal class PictureRequest(
    val source: PictureSource,
    /** Decoded alone among its like. */
    val heavy: Boolean,
    /** Bytes the decoding may hold besides the file and the finished picture. */
    val memory: Long,
    /** The longest side of what comes out. */
    val side: Int,
    /** A person asked for it. */
    val asked: Boolean,
    /** A person looks at it alone: it goes before all others that wait. */
    val front: Boolean = false,
    /** What to ask for a picture of the size given; null: not decoded. */
    val plan: (width: Int, height: Int) -> Wire.Plan?,
) {
    /** Room for the finished picture at the widest format while it is scaled, and for the process's own needs. */
    val limit: Long get() = memory + side.toLong() * side * 8 + source.held + (64L shl 20)
}

/** How one conversation with the picture process ended. */
internal sealed interface Ended<out T> {
    data class Done<T>(val picture: T) : Ended<T>

    data object Cannot : Ended<Nothing>

    /** Something of the app's own could not be had (a descriptor, memory). */
    data object Passing : Ended<Nothing>

    data object Late : Ended<Nothing>

    data object Lied : Ended<Nothing>

    /** The process broke it off: it died, or stopped answering as it should. */
    data object Broken : Ended<Nothing>
}

/** What [DecoderLink] gives a conversation. */
internal class Line(
    val remote: Remote,
    val id: Int,
    /** The system was perhaps short of memory at its last try: a [Wire.VIEW] comes at half the size. */
    val coarser: Boolean,
    val now: () -> Long,
    /** One of at least so many bytes, at most [Wire.STRIP]. */
    val buffer: (bytes: Int) -> ByteBuffer,
    private val later: (ms: Long, block: () -> Unit) -> Loop.Timer,
    /** It has played well for [DecoderPolicy.PLAYED_MS] once more. */
    val played: () -> Unit,
    /**
     * Sets the time from now on by which the app lets the process go, which frees every blocked
     * step; null: no limit.
     */
    val limit: (Long?) -> Unit,
) {
    private val lock = ReentrantLock()
    private val changed = lock.newCondition()
    private var turns = 0
    private var stopped = false

    /** The process goes, or nobody wants the picture any more: whoever waits here goes on. */
    fun stop() = lock.withLock {
        stopped = true
        changed.signalAll()
    }

    /** What a [wait] waits for may have changed. */
    fun look() = lock.withLock {
        turns++
        changed.signalAll()
    }

    /** Blocks until [left] says 0, asked again after the ms it says and at each [look]; false: stopped. */
    fun wait(left: () -> Long): Boolean {
        while (true) {
            val turn = lock.withLock { if (stopped) return false else turns }
            val ms = left()
            if (ms <= 0) return true
            val timer = later(ms, ::look)
            lock.withLock { while (!stopped && turns == turn) changed.await() }
            timer.cancel()
        }
    }
}

/**
 * One picture's conversation with the picture process, on one thread, blocking: the file goes
 * through a pipe, or as it lies on the disk, and the size comes back. Every descriptor is closed however it ends.
 */
internal abstract class Conversation<R : Any>(
    protected val system: DecoderSystem<*>,
    protected val line: Line,
    protected val request: PictureRequest,
) {
    protected class Lie : Exception()

    protected val remote get() = line.remote
    protected val id get() = line.id

    fun run(): Ended<R> = try {
        talk()
    } catch (_: Broke) {
        Ended.Broken
    } catch (_: Lie) {
        Ended.Lied
    } catch (_: Exception) {
        Ended.Passing
    } catch (_: OutOfMemoryError) {
        Ended.Passing
    } finally {
        line.limit(null)
        try {
            remote.tell(Wire.CLOSE, id)
        } catch (_: Exception) {
            // Gone with its sessions, or nothing left to tell it with.
        } catch (_: OutOfMemoryError) {
            // The same.
        }
    }

    protected abstract fun talk(): Ended<R>

    /** null: it cannot be decoded. */
    protected fun open(): Wire.Size? = system.section("picture open") {
        send()
        line.limit(Wire.OPEN_MS)
        Wire.open(remote.ask(Wire.OPEN, id)).said()
    }

    private fun send() = when (val source = request.source) {
        is PictureSource.Bytes -> send(source.bytes)
        is PictureSource.OnDisk -> system.file(source.file).use {
            line.limit(Wire.SOURCE_MS)
            remote.tell(Wire.SOURCE, id, request.limit, Wire.WHOLE_FILE, it)
        }
    }

    private fun send(bytes: ByteArray) {
        val pipe = system.pipe()
        try {
            line.limit(Wire.SOURCE_MS)
            remote.tell(Wire.SOURCE, id, request.limit, bytes.size, pipe.reading)
            pipe.reading.close()
            var at = 0
            try {
                while (at < bytes.size) at += pipe.writing.write(bytes, at)
            } catch (_: Exception) {
                // Nobody reads: the next call says what became of it.
            }
        } finally {
            pipe.close()
        }
    }

    /** null: it cannot be decoded. */
    protected fun <A> Wire.Answer<A>.said(): A? = when (this) {
        is Wire.Answer.Said -> value
        Wire.Answer.Cannot -> null
        Wire.Answer.Lie -> throw Lie()
    }
}

/** A still picture: its pixels come through a pipe. */
internal class Session<T : Any>(
    private val pictures: DecoderSystem<T>,
    line: Line,
    request: PictureRequest,
) : Conversation<T>(pictures, line, request) {
    override fun talk(): Ended<T> {
        val size = open() ?: return Ended.Cannot
        val asked = request.plan(size.width, size.height) ?: return Ended.Cannot
        val plan = if (line.coarser && asked.rule == Wire.VIEW) asked.copy(sample = asked.sample * 2) else asked
        val pipe = system.pipe()
        try {
            val ms = Wire.decodeMs(size.width, size.height, plan.rule)
            val until = line.now() + ms
            line.limit(ms)
            val shape = system.section("picture decode") {
                val reply = try {
                    remote.ask(Wire.DECODE, id, plan.sample, plan.rule, plan.side, if (plan.small) 1 else 0, pipe.writing)
                } finally {
                    pipe.writing.close()
                }
                Wire.picture(reply, plan).said()
            } ?: return Ended.Cannot
            return system.section("picture copy") { copy(pipe.reading, shape, until) }
        } finally {
            pipe.close()
        }
    }

    /** Reads exactly the pixels of [shape], whatever the process still sends after them. */
    private fun copy(from: DecoderSystem.PipeEnd, shape: Wire.Shape, until: Long): Ended<T> {
        val buffer = line.buffer(minOf(Wire.STRIP.toLong(), shape.rowBytes.toLong() * shape.height).toInt())
        val sheet = pictures.sheet(shape)
        var whole = false
        try {
            val most = buffer.capacity() / shape.rowBytes
            var top = 0
            while (top < shape.height) {
                val rows = minOf(most, shape.height - top)
                buffer.clear()
                buffer.limit(rows * shape.rowBytes)
                while (buffer.hasRemaining()) {
                    val left = until - line.now()
                    if (left <= 0 || !from.ready(left)) return Ended.Late
                    if (from.read(buffer) <= 0) throw Broke()
                }
                buffer.clear()
                sheet.put(buffer, top, rows)
                top += rows
            }
            whole = true
            return Ended.Done(sheet.done())
        } finally {
            if (!whole) sheet.drop()
        }
    }
}
