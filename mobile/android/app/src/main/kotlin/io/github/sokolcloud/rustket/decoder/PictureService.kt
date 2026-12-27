package io.github.sokolcloud.rustket.decoder

import android.annotation.SuppressLint
import android.app.Service
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.SharedMemory
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import androidx.annotation.RequiresApi
import androidx.core.graphics.createBitmap
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/**
 * What moves plays in a process of its own (`:moving`), for as long as the viewer shows it: it neither
 * holds up the other pictures nor is blamed for them.
 */
internal class MovingPictureService : PictureService()

/**
 * The picture process (`:pictures`, an isolated one: no permission, no network, no file of the
 * app): it decodes what [Wire] brings it and sends the pixels back. It ends itself when it takes
 * more memory or time than the app allowed, and leaves a mark that says so. It logs nothing.
 */
internal open class PictureService : Service() {
    protected open val decoding: Decoding = PlatformWork

    private val sessions = ConcurrentHashMap<Int, Session>()

    /** Wakes [watch]. */
    private val opened = Semaphore(0)
    private val threads = Executors.newCachedThreadPool { Thread(it, "pictures").apply { isDaemon = true } }
    private val strips = object : ThreadLocal<ByteBuffer>() {
        override fun initialValue(): ByteBuffer = ByteBuffer.allocateDirect(Wire.STRIP)
    }

    @Volatile
    private var mark: ParcelFileDescriptor? = null

    /** What the process held before its first picture. */
    @Volatile
    private var held = 0L

    /** The call that opens a session may overtake the one-way call that brings its file: whichever comes first makes it. */
    private class Session {
        val ready = CountDownLatch(1)

        /** The memory the app allows it; 0 until its file is announced. */
        @Volatile
        var limit = 0L

        @Volatile
        var raw: Raw? = null

        /** The app's own file, open until the session closes. */
        @Volatile
        var file: ParcelFileDescriptor? = null

        @Volatile
        var size: Wire.Size? = null

        @Volatile
        var played: Played? = null

        /** It plays, and nothing runs until the app asks for the next frame. */
        val waits: Boolean get() = played != null && due.get() == 0L

        fun close() {
            file?.close()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) played?.close()
        }

        /** When what runs now must have ended ([SystemClock.uptimeMillis]); 0 while nothing does. */
        val due = AtomicLong()
    }

    /** A picture that plays, and the memory its frames go into. */
    @RequiresApi(Build.VERSION_CODES.P)
    private class Played(private val moving: Moving, private val memory: ByteBuffer, size: Wire.Size) {
        private val bitmap = createBitmap(size.width, size.height, colorSpace = Strips.SRGB)
        private val canvas = Canvas(bitmap)
        private var closed = false

        @Synchronized
        fun frame(): Wire.Frame {
            if (closed) throw IOException("closed")
            val since = SystemClock.uptimeMillis()
            // Through what is see-through the frame before would show.
            bitmap.eraseColor(Color.TRANSPARENT)
            val frame = moving.draw(canvas)
            memory.rewind()
            Strips.tight(bitmap).copyPixelsToBuffer(memory)
            val took = SystemClock.uptimeMillis() - since
            return if (frame.ms <= 0) frame else frame.copy(ms = (frame.ms - took).coerceAtLeast(0).toInt())
        }

        @Synchronized
        fun close() {
            if (!closed) SharedMemory.unmap(memory)
            closed = true
        }
    }

    /** The system's own handler is left out on purpose: it would tell the person that the app has stopped, over one bad picture. */
    @SuppressLint("DefaultUncaughtExceptionDelegation")
    override fun onBind(intent: Intent?): IBinder {
        Thread.setDefaultUncaughtExceptionHandler { _, _ -> end(Wire.MARK_EXCEPTION) }
        dieQuietly()
        return door
    }

    private val door = object : Binder() {
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            if (code !in Wire.HELLO..Wire.FRAME) return super.onTransact(code, data, reply, flags)
            dieQuietly()
            guarded(failed = { reply?.cannot() }) {
                when (code) {
                    Wire.HELLO -> hello(data, reply)
                    Wire.SOURCE -> source(data)
                    Wire.OPEN -> open(data, reply)
                    Wire.DECODE -> decode(data, reply)
                    Wire.PLAY -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) play(data, reply) else reply?.cannot()
                    Wire.FRAME -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) frame(data, reply) else reply?.cannot()
                    Wire.CLOSE -> sessions.remove(data.readInt())?.close()
                }
            }
            return true
        }
    }

    /**
     * Android 8 shows its window "Rustket has stopped" for each crash a decoder dies of (later versions
     * only for one that repeats). It learns of the crash from the program that a dying process starts for the
     * record, and a process that may gain no privileges starts none. A thread's own setting, which
     * the threads it makes take over; it gives nothing up that is used here.
     */
    private fun dieQuietly() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) Os.prctl(OsConstants.PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
    }

    /** The platform's decoders throw for a merely broken file: that is an answer. Any other error ends the process. */
    private inline fun guarded(failed: () -> Unit, block: () -> Unit) {
        try {
            block()
        } catch (_: Exception) {
            failed()
        } catch (_: OutOfMemoryError) {
            failed()
        } catch (_: Throwable) {
            end(Wire.MARK_EXCEPTION)
        }
    }

    private fun Parcel.cannot() {
        setDataSize(0)
        setDataPosition(0)
        writeInt(Wire.CANNOT)
    }

    private fun hello(data: Parcel, reply: Parcel?) {
        data.readInt()
        mark?.close()
        mark = data.descriptor()
        if (held == 0L) {
            held = resident()
            thread(name = "limits", isDaemon = true, priority = Thread.MAX_PRIORITY) { watch() }
        }
        reply?.writeInt(Wire.VERSION)
        reply?.writeInt(Process.myPid())
    }

    private fun source(data: Parcel) {
        val id = data.readInt()
        val limit = data.readLong()
        val length = data.readInt()
        val from = data.descriptor()
        val session = session(id)
        session.limit = limit
        if (length == Wire.WHOLE_FILE) {
            session.file = from
            session.raw = Raw.Open(from.fileDescriptor)
            return session.ready.countDown()
        }
        val until = session.runs(Wire.SOURCE_MS)
        inThread(from) {
            try {
                val bytes = ByteArray(length)
                var at = 0
                while (at < length) {
                    val n = Os.read(from.fileDescriptor, bytes, at, length - at)
                    if (n <= 0) break
                    at += n
                }
                if (at == length) session.raw = Raw.Bytes(bytes)
            } finally {
                session.ready.countDown()
                session.due.compareAndSet(until, 0)
            }
        }
    }

    private fun open(data: Parcel, reply: Parcel?) {
        val session = session(data.readInt())
        session.runs(Wire.OPEN_MS)
        try {
            val size = if (session.ready.await(Wire.OPEN_MS, TimeUnit.MILLISECONDS)) session.raw?.let(decoding::bounds) else null
            if (size == null) {
                reply?.cannot()
            } else {
                session.size = size
                reply?.writeInt(Wire.OK)
                reply?.writeInt(size.width)
                reply?.writeInt(size.height)
            }
        } finally {
            session.due.set(0)
        }
    }

    private fun decode(data: Parcel, reply: Parcel?) {
        val id = data.readInt()
        val plan = Wire.Plan(data.readInt(), data.readInt(), data.readInt(), data.readInt() == 1)
        val into = data.descriptor()
        var writing = false
        try {
            val session = sessions[id]
            val raw = session?.raw ?: throw IOException("no session")
            val size = session.size ?: throw IOException("not opened")
            session.runs(Wire.decodeMs(size.width, size.height, plan.rule))
            val picture = decoding.picture(raw, plan) ?: throw IOException("no picture")
            reply?.writeInt(Wire.OK)
            reply?.writeInt(picture.width)
            reply?.writeInt(picture.height)
            reply?.writeInt(
                when {
                    picture.config == Bitmap.Config.RGB_565 -> Wire.CONFIG_565
                    picture.colorSpace == Strips.P3 -> Wire.CONFIG_P3
                    else -> Wire.CONFIG_8888
                },
            )
            reply?.writeInt(if (picture.hasAlpha()) 0 else 1)
            writing = true
            inThread(into) {
                try {
                    pour(picture, into)
                } finally {
                    picture.recycle()
                    session.due.set(0)
                }
            }
        } finally {
            if (!writing) {
                into.close()
                sessions[id]?.due?.set(0)
            }
        }
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun play(data: Parcel, reply: Parcel?) {
        val session = sessions[data.readInt()]
        val size = Wire.Size(data.readInt(), data.readInt())
        SharedMemory.CREATOR.createFromParcel(data).use { memory ->
            val raw = session?.raw ?: throw IOException("no session")
            val whole = session.size ?: throw IOException("not opened")
            session.runs(Wire.decodeMs(whole.width, whole.height, Wire.VIEW))
            try {
                val moving = decoding.moving(raw, size) ?: throw IOException("does not move")
                session.played = Played(moving, memory.mapReadWrite(), size)
            } finally {
                session.due.set(0)
            }
        }
        reply?.writeInt(Wire.OK)
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun frame(data: Parcel, reply: Parcel?) {
        val session = sessions[data.readInt()]
        val played = session?.played ?: throw IOException("does not play")
        session.runs(Wire.FRAME_MS)
        opened.release()
        val frame = try {
            played.frame()
        } finally {
            session.due.set(0)
        }
        reply?.writeInt(Wire.OK)
        reply?.writeInt(frame.ms)
        reply?.writeInt(if (frame.last) 1 else 0)
    }

    /** All rows of [picture] into the pipe, from the top. */
    private fun pour(picture: Bitmap, into: ParcelFileDescriptor) {
        val buffer = strips.get() ?: throw IOException("no buffer")
        val rows = minOf(picture.height, Wire.STRIP / Strips.tight(picture).rowBytes)
        val strip = if (rows == picture.height) null else Strips.strip(picture, rows)
        var top = 0
        while (top < picture.height) {
            val n = minOf(rows, picture.height - top)
            buffer.clear()
            if (strip == null) {
                picture.copyPixelsToBuffer(buffer)
            } else {
                Strips.draw(picture, strip, -top)
                strip.copyPixelsToBuffer(buffer)
            }
            buffer.position(0).limit(n * picture.rowBytes)
            while (buffer.hasRemaining()) Os.write(into.fileDescriptor, buffer)
            top += n
        }
        strip?.recycle()
    }

    /** [work] on a thread of the session's own, which closes [descriptor]. */
    private fun inThread(descriptor: ParcelFileDescriptor, work: () -> Unit) {
        try {
            threads.execute { guarded(failed = {}) { descriptor.use { work() } } }
        } catch (e: Throwable) {
            descriptor.close()
            throw e
        }
    }

    private fun session(id: Int): Session {
        val session = sessions.getOrPut(id) { Session() }
        opened.release()
        return session
    }

    /** What runs now ends within [ms], and the app's own clock comes first. */
    private fun Session.runs(ms: Long): Long = (SystemClock.uptimeMillis() + ms + LATER_MS).also(due::set)

    /** Ends the process over its memory or its time; sleeps while no session is open or the one that is only waits. */
    private fun watch() {
        while (true) {
            while (sessions.values.all { it.waits }) {
                opened.acquire()
                opened.drainPermits()
            }
            // Not `toList()`, which fails when the only session closes meanwhile.
            val open = ArrayList(sessions.values)
            val now = SystemClock.uptimeMillis()
            if (open.any { session -> session.due.get().let { it != 0L && now > it } }) end(Wire.MARK_TIME)
            val known = open.isNotEmpty() && open.all { it.limit > 0 }
            if (known && resident() > held + open.sumOf { it.limit }) end(Wire.MARK_MEMORY)
            Thread.sleep(EACH_MS)
        }
    }

    private fun resident(): Long =
        File("/proc/self/statm").readText().split(' ')[1].toLong() * Os.sysconf(OsConstants._SC_PAGESIZE)

    private fun end(why: Int): Nothing {
        try {
            mark?.let { Os.write(it.fileDescriptor, byteArrayOf(why.toByte()), 0, 1) }
        } catch (_: Exception) {
            // The app has let go.
        }
        Process.killProcess(Process.myPid())
        throw IllegalStateException()
    }

    private fun Parcel.descriptor(): ParcelFileDescriptor = ParcelFileDescriptor.CREATOR.createFromParcel(this)

    private companion object {
        const val EACH_MS = 20L
        const val LATER_MS = 2_000L
    }
}
