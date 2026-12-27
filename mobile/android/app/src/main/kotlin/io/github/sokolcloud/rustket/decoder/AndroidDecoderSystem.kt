package io.github.sokolcloud.rustket.decoder

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.Bitmap
import android.os.Build
import android.os.IBinder
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.os.RemoteException
import android.os.SharedMemory
import android.os.Trace
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import androidx.annotation.RequiresApi
import androidx.core.graphics.createBitmap
import java.io.File
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean

/** Android under [DecoderLink]: the binding of [service], pipes, bitmaps. */
internal class AndroidDecoderSystem(
    private val context: Context,
    private val service: Class<out PictureService>,
    /** Leaves the pipes at the system's own size (tests). */
    private val smallPipes: Boolean = false,
) : DecoderSystem<Bitmap> {
    override val old = Build.VERSION.SDK_INT < Build.VERSION_CODES.P

    override fun bind(events: DecoderSystem.Events): DecoderSystem.Bound? {
        val connection = Connection(events)
        val intent = Intent(context, service)
        val bound = try {
            // Nothing but this flag: the process then stands just below the app itself.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                context.bindService(intent, Context.BIND_AUTO_CREATE, Runnable::run, connection)
            } else {
                context.bindService(intent, connection, Context.BIND_AUTO_CREATE)
            }
        } catch (_: SecurityException) {
            false
        }
        if (!bound) {
            connection.unbind()
            return null
        }
        return connection
    }

    private inner class Connection(private val events: DecoderSystem.Events) : ServiceConnection, DecoderSystem.Bound {
        private val binding = AtomicBoolean(true)
        private val cookie = System.identityHashCode(this)

        init {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) Trace.beginAsyncSection(BIND, cookie)
        }

        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            trace()
            try {
                if (binder == null) return events.gone()
                binder.linkToDeath({ events.gone() }, 0)
                events.connected(BinderRemote(binder))
            } catch (_: RemoteException) {
                events.gone()
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) = events.gone()

        override fun onBindingDied(name: ComponentName?) = events.gone()

        override fun onNullBinding(name: ComponentName?) = events.gone()

        override fun unbind() {
            trace()
            try {
                context.unbindService(this)
            } catch (_: IllegalArgumentException) {
                // The system has forgotten it already.
            }
        }

        private fun trace() {
            if (binding.getAndSet(false) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) Trace.endAsyncSection(BIND, cookie)
        }
    }

    override fun pipe(): DecoderSystem.Pipe {
        val (reading, writing) = ParcelFileDescriptor.createPipe()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && !smallPipes) {
            try {
                Os.fcntlInt(writing.fileDescriptor, F_SETPIPE_SZ, 1 shl 20)
            } catch (_: Exception) {
                // It stays at the system's size.
            }
        }
        return DecoderSystem.Pipe(Descriptor(reading), Descriptor(writing))
    }

    override fun file(file: File): DecoderSystem.PipeEnd =
        Descriptor(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY))

    override fun sheet(shape: Wire.Shape): DecoderSystem.Sheet<Bitmap> = BitmapSheet(shape)

    override fun film(size: Wire.Size): DecoderSystem.Film<Bitmap> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) throw UnsupportedOperationException()
        return SharedFilm(size)
    }

    override fun free(picture: Bitmap) = picture.recycle()

    override fun crashed(pid: Int, since: Long): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        val record = try {
            context.getSystemService(ActivityManager::class.java)?.getHistoricalProcessExitReasons(null, pid, 1)?.firstOrNull()
        } catch (_: RuntimeException) {
            null
        } ?: return false
        return record.timestamp >= since &&
            (record.reason == ApplicationExitInfo.REASON_CRASH || record.reason == ApplicationExitInfo.REASON_CRASH_NATIVE)
    }

    override fun wallClock(): Long = System.currentTimeMillis()

    override fun <R> section(name: String, block: () -> R): R {
        Trace.beginSection(name)
        try {
            return block()
        } finally {
            Trace.endSection()
        }
    }

    private companion object {
        const val F_SETPIPE_SZ = 1031
        const val BIND = "picture bind"
    }
}

private class Descriptor(val descriptor: ParcelFileDescriptor) : DecoderSystem.PipeEnd {
    override fun write(bytes: ByteArray, from: Int): Int = Os.write(descriptor.fileDescriptor, bytes, from, bytes.size - from)

    override fun read(into: ByteBuffer): Int = Os.read(descriptor.fileDescriptor, into)

    override fun ready(ms: Long): Boolean {
        val poll = StructPollfd().apply {
            fd = descriptor.fileDescriptor
            events = OsConstants.POLLIN.toShort()
        }
        return Os.poll(arrayOf(poll), ms.coerceIn(0, Int.MAX_VALUE.toLong()).toInt()) > 0
    }

    override fun close() = descriptor.close()
}

/** Ints, longs and descriptors one way, ints the other: nothing of a reply is built into an object. */
private class BinderRemote(private val binder: IBinder) : Remote {
    override fun ask(code: Int, vararg args: Any): IntArray {
        val reply = Parcel.obtain()
        try {
            call(code, args, reply, 0)
            if (reply.hasFileDescriptors() || reply.dataSize() % 4 != 0 || reply.dataSize() > MOST) return IntArray(0)
            return IntArray(reply.dataSize() / 4) { reply.readInt() }
        } finally {
            reply.recycle()
        }
    }

    override fun tell(code: Int, vararg args: Any) = call(code, args, null, IBinder.FLAG_ONEWAY)

    private fun call(code: Int, args: Array<out Any>, reply: Parcel?, flags: Int) {
        val data = Parcel.obtain()
        try {
            // What fails here is the app's own and says nothing of the other side.
            for (arg in args) {
                when (arg) {
                    is Int -> data.writeInt(arg)
                    is Long -> data.writeLong(arg)
                    is Descriptor -> arg.descriptor.writeToParcel(data, 0)
                    is SharedFilm -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) arg.write(data)
                    else -> throw IllegalArgumentException()
                }
            }
            val taken = try {
                binder.transact(code, data, reply, flags)
            } catch (_: RemoteException) {
                false
            } catch (_: RuntimeException) {
                // Also what the other side answered as a status.
                false
            } catch (_: OutOfMemoryError) {
                false
            }
            if (!taken) throw Broke()
        } finally {
            data.recycle()
        }
    }

    private companion object {
        /** More than any answer takes. */
        const val MOST = 64
    }
}

/** Mapped before the other side has it: what that one does to its own share cannot take the app's away. */
@RequiresApi(Build.VERSION_CODES.P)
private class SharedFilm(private val size: Wire.Size) : DecoderSystem.Film<Bitmap> {
    private val memory = SharedMemory.create(null, size.width * size.height * 4)
    private val frame: ByteBuffer = try {
        memory.mapReadOnly()
    } catch (e: Exception) {
        memory.close()
        throw e
    }
    private val pictures = arrayOfNulls<Bitmap>(2)
    private var at = 0

    fun write(into: Parcel) = memory.writeToParcel(into, 0)

    override fun take(): Bitmap {
        at = 1 - at
        val picture = pictures[at] ?: Strips.tight(createBitmap(size.width, size.height, colorSpace = Strips.SRGB)).also { pictures[at] = it }
        frame.rewind()
        picture.copyPixelsFromBuffer(frame)
        picture.prepareToDraw()
        return picture
    }

    override fun close() {
        SharedMemory.unmap(frame)
        memory.close()
    }

    override fun free() = pictures.forEach { it?.recycle() }
}

/** A bitmap filled from the top, through a strip when it is larger than the buffer. */
private class BitmapSheet(private val shape: Wire.Shape) : DecoderSystem.Sheet<Bitmap> {
    private val bitmap = createBitmap(
        shape.width,
        shape.height,
        if (shape.small) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888,
        colorSpace = if (shape.p3) Strips.P3 else Strips.SRGB,
    )
    private var strip: Bitmap? = null

    override fun put(from: ByteBuffer, top: Int, rows: Int) {
        if (rows == shape.height) {
            Strips.tight(bitmap).copyPixelsFromBuffer(from)
            return
        }
        // The first strip is the highest; what the last one holds below its rows falls outside.
        val strip = strip ?: Strips.strip(bitmap, rows).also { strip = it }
        strip.copyPixelsFromBuffer(from)
        Strips.draw(strip, bitmap, top)
    }

    override fun done(): Bitmap {
        strip?.recycle()
        // Drawn without blending.
        if (shape.opaque) bitmap.setHasAlpha(false)
        bitmap.prepareToDraw()
        return bitmap
    }

    override fun drop() {
        strip?.recycle()
        bitmap.recycle()
    }
}
