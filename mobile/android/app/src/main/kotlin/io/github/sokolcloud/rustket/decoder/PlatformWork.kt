package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.ColorSpace
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.graphics.drawable.AnimatedImageDrawable
import android.graphics.drawable.Drawable
import android.media.MediaDataSource
import android.media.MediaMetadataRetriever
import android.os.Build
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import androidx.annotation.RequiresApi
import androidx.core.graphics.createBitmap
import androidx.core.graphics.scale
import java.io.FileDescriptor
import java.io.FileInputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import kotlin.math.max

/** A picture's file where it is decoded. */
internal sealed interface Raw {
    class Bytes(val bytes: ByteArray) : Raw

    /** Open for reading; each pass over it begins at its start. */
    class Open(val file: FileDescriptor) : Raw
}

/** What reads a member's picture; the tests put another in its place. */
internal interface Decoding {
    /** The size the file says of the pixels it stores, before any turn; null when it cannot be read. */
    fun bounds(from: Raw): Wire.Size?

    /** The finished picture of [plan], upright, 8888 or 565 in sRGB, for [Wire.VIEW] also 8888 in Display P3; null when it cannot be decoded. */
    fun picture(from: Raw, plan: Wire.Plan): Bitmap?

    /** The moving picture, brought to [size]; null when it does not move. */
    fun moving(from: Raw, size: Wire.Size): Moving?
}

/** A picture that plays, a frame at a time. */
internal interface Moving {
    /** Draws the frame that is due onto [canvas], which holds nothing. Its time counts from when this was called. */
    fun draw(canvas: Canvas): Wire.Frame
}

/**
 * The platform's decoders. Nothing else in the app names them, and only the picture processes
 * ([PictureService]) and [HeifHere] call this.
 */
internal object PlatformWork : Decoding {
    private fun decode(from: Raw, options: BitmapFactory.Options): Bitmap? = when (from) {
        is Raw.Bytes -> BitmapFactory.decodeByteArray(from.bytes, 0, from.bytes.size, options)
        is Raw.Open -> {
            Os.lseek(from.file, 0, OsConstants.SEEK_SET)
            BitmapFactory.decodeFileDescriptor(from.file, null, options)
        }
    }

    override fun bounds(from: Raw): Wire.Size? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        decode(from, options)
        return if (options.outWidth > 0 && options.outHeight > 0) Wire.Size(options.outWidth, options.outHeight) else null
    }

    override fun picture(from: Raw, plan: Wire.Plan): Bitmap? {
        val options = BitmapFactory.Options().apply {
            inSampleSize = plan.sample
            inPreferredConfig = if (plan.small) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888
            inPreferredColorSpace = Strips.SRGB
        }
        if (plan.rule == Wire.VIEW) {
            // A phone's photo keeps its colours: turning them into sRGB takes longer than the decode.
            val head = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            decode(from, head)
            if (head.outColorSpace == Strips.P3) options.inPreferredColorSpace = Strips.P3
        }
        val decoded = decode(from, options) ?: return null
        // Only for bright screens; on Android 14 what is drawn from a bitmap with one is not in its place.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) decoded.gainmap = null
        val plain = decoded.config == Bitmap.Config.ARGB_8888 || (plan.small && decoded.config == Bitmap.Config.RGB_565)
        val whole = if (plain) decoded else (decoded.copy(Bitmap.Config.ARGB_8888, false) ?: return null).also { decoded.recycle() }
        val cover = plan.rule == Wire.COVER
        val measured = if (cover) minOf(whole.width, whole.height) else maxOf(whole.width, whole.height)
        val scaled = if (measured > plan.side) {
            val by = plan.side.toFloat() / measured
            whole.scale(max(1, (whole.width * by).toInt()), max(1, (whole.height * by).toInt())).also { if (it !== whole) whole.recycle() }
        } else {
            whole
        }
        if (!cover || scaled.width == scaled.height) return upright(scaled, from)
        val side = minOf(scaled.width, scaled.height)
        val middle = Bitmap.createBitmap(scaled, (scaled.width - side) / 2, (scaled.height - side) / 2, side, side)
            .also { if (it !== scaled) scaled.recycle() }
        return upright(middle, from)
    }

    /** From Android 9 on. Whatever has one frame only is left before any of it is decoded. */
    override fun moving(from: Raw, size: Wire.Size): Moving? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
        var gif = false
        val drawable = try {
            ImageDecoder.decodeDrawable(ImageDecoder.createSource(held(from))) { decoder, info, _ ->
                if (!info.isAnimated) throw Still()
                gif = info.mimeType == "image/gif"
                // The process can have no other bitmap.
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                decoder.setTargetColorSpace(Strips.SRGB)
                decoder.setTargetSize(size.width, size.height)
            }
        } catch (_: Still) {
            null
        }
        return (drawable as? AnimatedImageDrawable)?.let { Animated(it, gif) }
    }

    private class Still : RuntimeException()

    /** All bytes of the file. An isolated process may map a file it was given from Android 10 on. */
    private fun held(from: Raw): ByteBuffer = when (from) {
        is Raw.Bytes -> ByteBuffer.wrap(from.bytes)
        is Raw.Open -> {
            val size = Os.fstat(from.file).st_size
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                // Not closed: the descriptor is the session's.
                FileInputStream(from.file).channel.map(FileChannel.MapMode.READ_ONLY, 0, size)
            } else {
                if (size > MOST_READ) throw IOException("too large")
                val bytes = ByteArray(size.toInt())
                var at = 0
                while (at < bytes.size) {
                    val n = Os.pread(from.file, bytes, at, bytes.size - at, at.toLong())
                    if (n <= 0) throw IOException("cut short")
                    at += n
                }
                ByteBuffer.wrap(bytes)
            }
        }
    }

    private const val MOST_READ = 32L shl 20

    /** It decodes each next frame as it is drawn, and says through its callback when it wants to be drawn again. */
    @RequiresApi(Build.VERSION_CODES.P)
    private class Animated(private val drawable: AnimatedImageDrawable, private val gif: Boolean) : Moving {
        private var inMs: Long? = null

        // The drawable holds it weakly, and R8 drops a field that nothing reads: [draw] does.
        private val callback = object : Drawable.Callback {
            override fun invalidateDrawable(who: Drawable) = Unit

            override fun scheduleDrawable(who: Drawable, what: Runnable, `when`: Long) {
                // Whole milliseconds, rounded down: drawn a moment too early it would show the same frame again.
                inMs = `when` - SystemClock.uptimeMillis() + 1
            }

            override fun unscheduleDrawable(who: Drawable, what: Runnable) = Unit
        }

        init {
            drawable.start()
        }

        override fun draw(canvas: Canvas): Wire.Frame {
            inMs = null
            drawable.callback = callback
            drawable.draw(canvas)
            return FrameTime.of(drawable.isRunning, inMs, gif)
        }
    }

    /**
     * [picture] turned as its file says, or as it is where there is no memory for a second one.
     * [BitmapFactory] turns nothing itself, of no format.
     */
    private fun upright(picture: Bitmap, from: Raw): Bitmap = try {
        val turn = turn(orientation(from))
        if (turn == null) {
            picture
        } else {
            Bitmap.createBitmap(picture, 0, 0, picture.width, picture.height, turn, false).also { if (it !== picture) picture.recycle() }
        }
    } catch (_: OutOfMemoryError) {
        picture
    }

    /** What brings pixels stored under [orientation] (a value of the EXIF tag) upright; null: nothing to do, or no such value. */
    private fun turn(orientation: Int): Matrix? = when (orientation) {
        2 -> Matrix().apply { setScale(-1f, 1f) }
        3 -> Matrix().apply { setRotate(180f) }
        4 -> Matrix().apply { setScale(1f, -1f) }
        5 -> Matrix().apply { setRotate(90f); postScale(-1f, 1f) }
        6 -> Matrix().apply { setRotate(90f) }
        7 -> Matrix().apply { setRotate(270f); postScale(-1f, 1f) }
        8 -> Matrix().apply { setRotate(270f) }
        else -> null
    }

    /**
     * How the file says its pixels are to be turned; upright when it says nothing that can be read. A
     * HEIF is turned by its own rotation box alone: a tag beside it only repeats what the box says.
     */
    private fun orientation(from: Raw): Int = try {
        val file = when (from) {
            is Raw.Bytes -> FileView.of(from.bytes)
            is Raw.Open -> OpenView(from.file)
        }
        when {
            !Wire.isHeif(ByteArray(minOf(file.size, Wire.HEAD.toLong()).toInt()) { file.at(it.toLong()).toByte() }) -> ExifTurn.of(file)
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.P -> boxed(from)
            else -> ExifTurn.UPRIGHT
        }
    } catch (_: Exception) {
        ExifTurn.UPRIGHT
    }

    /** An open file, a piece at a time; where it is read does not move. */
    private class OpenView(private val file: FileDescriptor) : FileView {
        override val size: Long = Os.fstat(file).st_size

        private val piece = ByteArray(PIECE)
        private var from = 0L
        private var held = 0

        override fun at(at: Long): Int {
            if (at !in 0 until size) return -1
            if (at !in from until from + held) {
                from = at
                held = Os.pread(file, piece, 0, PIECE, at)
                if (held <= 0) return -1
            }
            return piece[(at - from).toInt()].toInt() and 0xFF
        }

        private companion object {
            const val PIECE = 4_096
        }
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun boxed(from: Raw): Int {
        val reader = MediaMetadataRetriever()
        try {
            when (from) {
                is Raw.Bytes -> reader.setDataSource(Held(from.bytes))
                is Raw.Open -> reader.setDataSource(from.file)
            }
            return when (reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_IMAGE_ROTATION)) {
                "90" -> 6
                "180" -> 3
                "270" -> 8
                else -> ExifTurn.UPRIGHT
            }
        } finally {
            reader.release()
        }
    }

    private class Held(private val bytes: ByteArray) : MediaDataSource() {
        override fun getSize(): Long = bytes.size.toLong()

        override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
            if (position !in bytes.indices) return -1
            val n = minOf(size, bytes.size - position.toInt())
            bytes.copyInto(buffer, offset, position.toInt(), position.toInt() + n)
            return n
        }

        override fun close() = Unit
    }
}

/** Rows of a bitmap as bytes, a strip at a time; both sides of the pipe use it. */
internal object Strips {
    val SRGB: ColorSpace = ColorSpace.get(ColorSpace.Named.SRGB)
    val P3: ColorSpace = ColorSpace.get(ColorSpace.Named.DISPLAY_P3)

    private val copy = android.graphics.Paint().apply {
        xfermode = android.graphics.PorterDuffXfermode(android.graphics.PorterDuff.Mode.SRC)
    }

    /** A bitmap of [rows] rows beside [of], in its colours, without padding between its rows. */
    fun strip(of: Bitmap, rows: Int): Bitmap = tight(
        createBitmap(of.width, rows, of.config ?: Bitmap.Config.ARGB_8888, colorSpace = of.colorSpace ?: SRGB),
    )

    fun tight(bitmap: Bitmap): Bitmap {
        val each = if (bitmap.config == Bitmap.Config.RGB_565) 2 else 4
        if (bitmap.rowBytes != bitmap.width * each) throw java.io.IOException("padded rows")
        return bitmap
    }

    fun draw(from: Bitmap, onto: Bitmap, top: Int) = android.graphics.Canvas(onto).drawBitmap(from, 0f, top.toFloat(), copy)
}
