package io.github.sokolcloud.rustket.decoder

import java.io.Closeable
import java.io.File
import java.nio.ByteBuffer

/** What [DecoderLink] needs of the system; the tests play one ([T] is the finished picture). */
internal interface DecoderSystem<T : Any> {
    /** Android 8.0 or 8.1 ([DecoderPolicy]). */
    val old: Boolean

    /** Starts the picture process, or null when the system refuses; [events] come on any thread. */
    fun bind(events: Events): Bound?

    fun pipe(): Pipe

    /** [file] opened for reading, to be handed over; an `IOException` when it cannot be. */
    fun file(file: File): PipeEnd

    /** An empty picture to be filled from the top. */
    fun sheet(shape: Wire.Shape): Sheet<T>

    /** Memory both processes hold, for the frames of a picture that plays; from Android 9 on. */
    fun film(size: Wire.Size): Film<T>

    /** Frees a picture nobody waits for any more. */
    fun free(picture: T)

    /** Whether the system has it on record that process [pid], started after [since] ([wallClock]), crashed. */
    fun crashed(pid: Int, since: Long): Boolean

    fun wallClock(): Long

    fun <R> section(name: String, block: () -> R): R

    interface Events {
        fun connected(remote: Remote)

        /** The process or the way to it is gone, whichever way the system says so. */
        fun gone()
    }

    /** The binding; letting go ends the process, also in the middle of a decode. */
    fun interface Bound {
        fun unbind()
    }

    class Pipe(val reading: PipeEnd, val writing: PipeEnd) : Closeable {
        override fun close() {
            reading.close()
            writing.close()
        }
    }

    interface PipeEnd : Closeable {
        fun write(bytes: ByteArray, from: Int): Int

        /** Bytes read; 0 or less at the end. */
        fun read(into: ByteBuffer): Int

        /** Waits at most [ms] for something to read, or for the end. */
        fun ready(ms: Long): Boolean
    }

    /** One whole frame in memory that the picture process writes too, and the app's own two pictures of it, shown by turns. An argument of [Remote]. */
    interface Film<T> : Closeable {
        /** The frame that lies there now, in the picture that [take] did not give the last time. */
        fun take(): T

        /** The memory goes; the pictures stay. */
        override fun close()

        /** The pictures go; nobody draws them any more. */
        fun free()
    }

    interface Sheet<T> {
        /** [rows] rows from [top] on, at the start of [from]. */
        fun put(from: ByteBuffer, top: Int, rows: Int)

        fun done(): T

        fun drop()
    }
}

/**
 * The calls to the picture process. Whatever goes wrong with one is [Broke]: what the other side
 * answers as an error is its own text. Only what the app cannot even send (no descriptor left for
 * the copy) is another exception.
 */
internal interface Remote {
    /** [args] are ints, longs, ends of pipes and [DecoderSystem.Film]s. */
    fun ask(code: Int, vararg args: Any): IntArray

    /** One-way. */
    fun tell(code: Int, vararg args: Any)
}

/** The process is gone, or answers with an error. */
internal class Broke : Exception()

/** The one thread of a [DecoderLink]'s state, and its clock. */
internal interface Loop {
    fun now(): Long

    fun post(block: () -> Unit)

    fun later(ms: Long, block: () -> Unit): Timer

    fun interface Timer {
        fun cancel()
    }
}
