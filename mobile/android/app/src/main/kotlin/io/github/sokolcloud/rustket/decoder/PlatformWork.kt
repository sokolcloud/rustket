package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ColorSpace
import androidx.core.graphics.createBitmap
import androidx.core.graphics.scale
import kotlin.math.max

/** What reads a member's picture; the tests put another in its place. */
internal interface Decoding {
    /** The size the file says; null when it cannot be read. */
    fun bounds(bytes: ByteArray): Wire.Size?

    /** The finished picture of [plan], 8888 or 565 in sRGB; null when it cannot be decoded. */
    fun picture(bytes: ByteArray, plan: Wire.Plan): Bitmap?
}

/**
 * The platform's decoders. Nothing else in the app names them for a picture of a message, an avatar
 * or an emoji, and only the picture process ([PictureService]) and [HeifHere] call this.
 */
internal object PlatformWork : Decoding {
    override fun bounds(bytes: ByteArray): Wire.Size? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        return if (options.outWidth > 0 && options.outHeight > 0) Wire.Size(options.outWidth, options.outHeight) else null
    }

    override fun picture(bytes: ByteArray, plan: Wire.Plan): Bitmap? {
        val options = BitmapFactory.Options().apply {
            inSampleSize = plan.sample
            inPreferredConfig = if (plan.small) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888
            inPreferredColorSpace = ColorSpace.get(ColorSpace.Named.SRGB)
        }
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options) ?: return null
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
    private val copy = android.graphics.Paint().apply {
        xfermode = android.graphics.PorterDuffXfermode(android.graphics.PorterDuff.Mode.SRC)
    }

    /** A bitmap of [rows] rows beside [of], without padding between its rows. */
    fun strip(of: Bitmap, rows: Int): Bitmap = tight(createBitmap(of.width, rows, of.config ?: Bitmap.Config.ARGB_8888))

    fun tight(bitmap: Bitmap): Bitmap {
        val each = if (bitmap.config == Bitmap.Config.RGB_565) 2 else 4
        if (bitmap.rowBytes != bitmap.width * each) throw java.io.IOException("padded rows")
        return bitmap
    }

    fun draw(from: Bitmap, onto: Bitmap, top: Int) = android.graphics.Canvas(onto).drawBitmap(from, 0f, top.toFloat(), copy)
}
