package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ColorSpace
import android.os.Build
import android.system.Os
import android.system.OsConstants
import androidx.core.graphics.createBitmap
import androidx.core.graphics.scale
import java.io.FileDescriptor
import kotlin.math.max

/** A picture's file where it is decoded. */
internal sealed interface Raw {
    class Bytes(val bytes: ByteArray) : Raw

    /** Open for reading; each pass over it begins at its start. */
    class Open(val file: FileDescriptor) : Raw
}

/** What reads a member's picture; the tests put another in its place. */
internal interface Decoding {
    /** The size the file says; null when it cannot be read. */
    fun bounds(from: Raw): Wire.Size?

    /** The finished picture of [plan], 8888 or 565 in sRGB, for [Wire.VIEW] also 8888 in Display P3; null when it cannot be decoded. */
    fun picture(from: Raw, plan: Wire.Plan): Bitmap?
}

/**
 * The platform's decoders. Nothing else in the app names them but the viewer for a picture that
 * moves, and only the picture process ([PictureService]) and [HeifHere] call this.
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
        if (!cover || scaled.width == scaled.height) return scaled
        val side = minOf(scaled.width, scaled.height)
        return Bitmap.createBitmap(scaled, (scaled.width - side) / 2, (scaled.height - side) / 2, side, side)
            .also { if (it !== scaled) scaled.recycle() }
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
