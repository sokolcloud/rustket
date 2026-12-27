package io.github.sokolcloud.rustket.decoder

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.ColorSpace
import android.os.Build
import android.os.Process
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.unit.dp
import androidx.core.graphics.createBitmap
import androidx.core.graphics.scale
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.acceptTermsForTest
import io.github.sokolcloud.rustket.app.AttachmentNode
import io.github.sokolcloud.rustket.app.Fetched
import io.github.sokolcloud.rustket.app.ImageBox
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.PictureErrors
import io.github.sokolcloud.rustket.app.PictureKind
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.app.Shown
import io.github.sokolcloud.rustket.app.StagedCopy
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.ui.AttachmentContext
import io.github.sokolcloud.rustket.ui.Attachments
import io.github.sokolcloud.rustket.ui.Avatar
import io.github.sokolcloud.rustket.ui.Decoded as Viewed
import io.github.sokolcloud.rustket.ui.LocalPictures
import io.github.sokolcloud.rustket.ui.Picture
import io.github.sokolcloud.rustket.ui.ProvideTexts
import io.github.sokolcloud.rustket.ui.RustketTheme
import io.github.sokolcloud.rustket.ui.ViewerFileDecoder
import io.github.sokolcloud.rustket.ui.rememberRoomFormats
import io.github.sokolcloud.rustket.ui.smallPicture
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.util.Base64
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.zip.CRC32
import kotlin.math.abs
import kotlin.math.max
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The real picture process: its pixels are those of a decode in the app, it stands apart from the
 * app, and what ends it ends nothing else. The files are small ones made here; what is to go wrong
 * says a word behind the end of one, which only [ObedientPictureService] heeds.
 */
@RunWith(AndroidJUnit4::class)
class PictureServiceTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as RustketApp
    private val scope = CoroutineScope(Dispatchers.Default)
    private val made = ArrayList<PictureDecoder<Bitmap>>()

    private val silent = object : PictureDecoderEvents {
        override fun availableChanged() = Unit

        override fun restEnded(file: String) = Unit
    }

    private fun decoder(
        service: Class<out PictureService> = PictureService::class.java,
        smallPipes: Boolean = false,
        events: PictureDecoderEvents = silent,
    ) = PictureDecoder.of(app as Context, events, service, smallPipes).also {
        made += it
        it.shown()
    }

    @After
    fun stop() {
        made.forEach { it.hidden() }
        scope.cancel()
    }

    private fun picture(w: Int, h: Int, alpha: Boolean): Bitmap = createBitmap(w, h).apply {
        val row = IntArray(w)
        var r = 12_345
        for (y in 0 until h) {
            for (x in 0 until w) {
                r = r * 1_103_515_245 + 12_345
                val n = (r ushr 16 and 0xFF) % 30
                row[x] = Color.argb(if (alpha) x * 255 / w else 255, (x * 255 / w + n).coerceAtMost(255), (y * 255 / h + n).coerceAtMost(255), n)
            }
            setPixels(row, 0, w, 0, y, w, 1)
        }
        setHasAlpha(alpha)
    }

    private fun Bitmap.file(format: Bitmap.CompressFormat): ByteArray =
        ByteArrayOutputStream().also { assertTrue(compress(format, 90, it)) }.toByteArray()

    private fun raw(b: Bitmap) = ByteArray(b.rowBytes * b.height).also { b.copyPixelsToBuffer(ByteBuffer.wrap(it)) }

    private fun request(bytes: ByteArray, plan: Wire.Plan, asked: Boolean = false) =
        PictureRequest(PictureSource.Bytes(bytes), false, 64L shl 20, plan.side, asked) { _, _ -> plan }

    private fun PictureDecoder<Bitmap>.now(bytes: ByteArray, plan: Wire.Plan): Decoded<Bitmap> =
        runBlocking { withTimeout(120_000) { decode(request(bytes, plan)) } }

    private fun Decoded<Bitmap>.bitmap() = (this as Decoded.Picture).picture

    private fun word(word: String): ByteArray = small() + word.toByteArray()

    private fun small() = createBitmap(1, 1).file(Bitmap.CompressFormat.PNG)

    /** As the app decoded it itself before. */
    private fun here(bytes: ByteArray, plan: Wire.Plan): Bitmap {
        val decoded = BitmapFactory.decodeByteArray(
            bytes, 0, bytes.size,
            BitmapFactory.Options().apply {
                inSampleSize = plan.sample
                if (plan.small) inPreferredConfig = Bitmap.Config.RGB_565
                inPreferredColorSpace = ColorSpace.get(ColorSpace.Named.SRGB)
            },
        )
        val side = if (plan.rule == Wire.COVER) minOf(decoded.width, decoded.height) else maxOf(decoded.width, decoded.height)
        if (side <= plan.side) return decoded
        val by = plan.side.toFloat() / side
        return decoded.scale(max(1, (decoded.width * by).toInt()), max(1, (decoded.height * by).toInt()))
    }

    @Suppress("DEPRECATION")
    private val formats = listOf(Bitmap.CompressFormat.PNG, Bitmap.CompressFormat.JPEG, Bitmap.CompressFormat.WEBP)

    @Test
    fun everyPixelIsThatOfADecodeInTheApp() {
        for (smallPipes in listOf(false, true)) {
            val decoder = decoder(smallPipes = smallPipes)
            for ((w, h) in listOf(161 to 97, 1301 to 977)) for (format in formats) for (alpha in listOf(false, true)) {
                val file = picture(w, h, alpha).file(format)
                for (sample in listOf(1, 2)) for (side in listOf(2_000, 377)) for (small in listOf(false, true)) {
                    val plan = Wire.Plan(sample, Wire.FIT, side, small)
                    val what = "$w×$h $format alpha=$alpha $plan small pipes=$smallPipes"
                    val here = here(file, plan)
                    val there = decoder.now(file, plan).bitmap()
                    assertEquals(what, here.width to here.height, there.width to there.height)
                    assertEquals(what, here.config, there.config)
                    assertEquals(what, here.hasAlpha(), there.hasAlpha())
                    assertEquals(what, ColorSpace.get(ColorSpace.Named.SRGB), there.colorSpace)
                    assertTrue(what, raw(here).contentEquals(raw(there)))
                }
            }
            assertEquals("no end", 0, decoder.link.ends)
        }
    }

    @Test
    fun anAvatarIsTheSquareInTheMiddle() {
        val decoder = decoder()
        for ((w, h) in listOf(300 to 200, 200 to 301, 60 to 90, 128 to 128)) {
            val file = picture(w, h, alpha = false).file(Bitmap.CompressFormat.PNG)
            val plan = Wire.Plan(1, Wire.COVER, 120, small = false)
            val whole = here(file, plan)
            val side = minOf(whole.width, whole.height)
            val middle = Bitmap.createBitmap(whole, (whole.width - side) / 2, (whole.height - side) / 2, side, side)
            assertTrue("$w×$h", raw(middle).contentEquals(raw(decoder.now(file, plan).bitmap())))
        }
    }

    @Test
    fun oneChangedPixelIsFound() {
        val decoder = decoder(ObedientPictureService::class.java)
        val file = picture(40, 30, alpha = false).file(Bitmap.CompressFormat.PNG)
        val plan = Wire.Plan(1, Wire.FIT, 100, small = false)
        assertTrue(raw(here(file, plan)).contentEquals(raw(decoder.now(file, plan).bitmap())))
        assertFalse(raw(here(file, plan)).contentEquals(raw(decoder.now(file + "change".toByteArray(), plan).bitmap())))
    }

    @Test
    fun aBrokenFileIsAnAnswerNotAnEnd() {
        val decoder = decoder()
        val plan = Wire.Plan(1, Wire.FIT, 100, small = false)
        decoder.now(small(), plan).bitmap()
        val pid = decoder.link.pid
        val gif = "GIF89a".toByteArray() + byteArrayOf(10, 0, 10, 0, 0)
        for (file in listOf(small().copyOf(20), gif, "nothing".toByteArray())) assertEquals(Decoded.Cannot, decoder.now(file, plan))
        assertEquals(1, decoder.now(small(), plan).bitmap().width)
        assertEquals(pid, decoder.link.pid)
        assertEquals(0, decoder.link.ends)
    }

    private fun <R> onDisk(bytes: ByteArray, block: (File) -> R): R {
        val file = File.createTempFile("picture", null, app.cacheDir).apply { writeBytes(bytes) }
        try {
            return block(file)
        } finally {
            file.delete()
        }
    }

    private suspend fun small(file: File, type: String, target: Int, decoder: PictureDecoder<Bitmap>) =
        smallPicture(StagedCopy(file, "a", type, file.length()), target, decoder)

    /** As the viewer asks: the process reads the app's file itself. */
    private fun PictureDecoder<Bitmap>.viewed(bytes: ByteArray, type: String?, asked: Boolean = false, still: Boolean = false): Viewed = onDisk(bytes) { file ->
        val own = ViewerFileDecoder(LocalFile(file.path, type, bytes.size.toLong()), this, asked, still)
        runBlocking { withTimeout(120_000) { ViewerRules.decode(type, own, Viewed.FileOnly, Viewed.Gone) } }
    }

    /** As the viewer decoded it itself before. */
    private fun viewedHere(bytes: ByteArray, sample: Int): Bitmap = bytes.inputStream().use {
        BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sample }) ?: error("not decoded")
    }

    @Test
    fun theViewersPictureIsAsSharpAsOneOfTheApp() {
        for (smallPipes in listOf(false, true)) {
            val decoder = decoder(smallPipes = smallPipes)
            for ((w, h) in listOf(161 to 97, 4_096 to 3_000, 5_001 to 1_200)) for (format in formats) {
                val file = picture(w, h, alpha = format == Bitmap.CompressFormat.PNG).file(format)
                val here = viewedHere(file, if (w > 4_096) 2 else 1)
                val there = (decoder.viewed(file, "image/${format.name.lowercase()}") as Viewed.Still).bitmap
                val what = "$w×$h $format small pipes=$smallPipes"
                assertEquals(what, here.width to here.height, there.width to there.height)
                assertEquals(what, Bitmap.Config.ARGB_8888, there.config)
                assertEquals(what, here.hasAlpha(), there.hasAlpha())
                assertTrue(what, raw(here).contentEquals(raw(there)))
                here.recycle()
                there.recycle()
            }
            assertEquals(18 / 2, decoder.link.sessions)
            assertEquals("no end", 0, decoder.link.ends)
        }
    }

    /** A photo that carries a gain map for bright screens shows its own pixels, wherever it is shown. */
    @Test
    fun aGainMapChangesNothing() {
        assumeTrue("gain maps came with Android 14", Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
        val decoder = decoder()
        val photo = picture(3_000, 2_000, alpha = false)
        photo.gainmap = android.graphics.Gainmap(picture(750, 500, alpha = false))
        val file = photo.file(Bitmap.CompressFormat.JPEG)
        val here = viewedHere(file, 1)
        assertTrue(here.hasGainmap())
        val there = (decoder.viewed(file, "image/jpeg") as Viewed.Still).bitmap
        assertFalse(there.hasGainmap())
        assertTrue("the viewer's", raw(here).contentEquals(raw(there)))
        // The same pixels in a file without one.
        val plain = here.copy(Bitmap.Config.ARGB_8888, true).apply { gainmap = null }.file(Bitmap.CompressFormat.PNG)
        for (plan in listOf(
            Wire.Plan(1, Wire.FIT, 3_000, small = false),
            Wire.Plan(1, Wire.FIT, 1_600, small = false),
            Wire.Plan(1, Wire.COVER, 1_500, small = false),
            Wire.Plan(1, Wire.COVER, 120, small = false),
        )) assertTrue("$plan", raw(decoder.now(plain, plan).bitmap()).contentEquals(raw(decoder.now(file, plan).bitmap())))
        for (plan in listOf(Wire.Plan(2, Wire.FIT, 1_500, small = true), Wire.Plan(2, Wire.FIT, 2_000, small = false))) {
            val bitmap = decoder.now(file, plan).bitmap()
            assertFalse(bitmap.hasGainmap())
            assertTrue("$plan", raw(here(file, plan)).contentEquals(raw(bitmap)))
        }
        val sheet = onDisk(file) { runBlocking { small(it, "image/jpeg", 250, decoder) } }.bitmap()
        assertFalse(sheet.hasGainmap())
        assertEquals(0, decoder.link.ends)
    }

    /** The largest difference between two pictures' values. */
    private fun apart(a: ByteArray, b: ByteArray): Int {
        assertEquals(a.size, b.size)
        return a.indices.maxOf { abs((a[it].toInt() and 255) - (b[it].toInt() and 255)) }
    }

    /** A phone's photo keeps its colours in the viewer. */
    @Test
    fun aPhotoInDisplayP3IsAsTheAppDecodedIt() {
        val p3 = ColorSpace.get(ColorSpace.Named.DISPLAY_P3)
        val wide = createBitmap(3_001, 2_000, colorSpace = p3)
        wide.copyPixelsFromBuffer(ByteBuffer.wrap(raw(picture(3_001, 2_000, alpha = false))))
        val decoder = decoder()
        for (format in formats) {
            val file = wide.file(format)
            val here = viewedHere(file, 1)
            assertEquals(p3, here.colorSpace)
            val there = (decoder.viewed(file, "image/${format.name.lowercase()}") as Viewed.Still).bitmap
            assertEquals("$format", p3, there.colorSpace)
            // Android 8 rounds the colours when it is told the colour space the file has already.
            val rounding = if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) 2 else 0
            val apart = apart(raw(here), raw(there))
            assertTrue("$format: $apart apart", apart <= rounding)
            // Everything else is in sRGB, as in a decode in the app.
            val plan = Wire.Plan(2, Wire.FIT, 1_000, small = false)
            val row = decoder.now(file, plan).bitmap()
            assertEquals(ColorSpace.get(ColorSpace.Named.SRGB), row.colorSpace)
            assertTrue("$format", raw(here(file, plan)).contentEquals(raw(row)))
        }
        assertEquals(0, decoder.link.ends)
    }

    /** An EXIF block that holds [tags] (type SHORT) and leads on to a directory at [next]. */
    private fun exif(vararg tags: Pair<Int, Int>, count: Int = tags.size, next: Int = 0): ByteArray =
        ByteBuffer.allocate(14 + 12 * tags.size).put("MM".toByteArray()).putShort(42).putInt(8).putShort(count.toShort()).apply {
            for ((tag, value) in tags) putShort(tag.toShort()).putShort(3).putInt(1).putShort(value.toShort()).putShort(0)
        }.putInt(next).array()

    private fun turnedBy(orientation: Int) = exif(0x0112 to orientation)

    private fun jpegWith(jpeg: ByteArray, exif: ByteArray): ByteArray {
        val body = "Exif".toByteArray() + ByteArray(2) + exif
        return jpeg.copyOf(2) + byteArrayOf(-1, 0xE1.toByte()) + ByteBuffer.allocate(2).putShort((body.size + 2).toShort()).array() + body + jpeg.drop(2)
    }

    private fun pngWith(png: ByteArray, exif: ByteArray): ByteArray {
        val body = "eXIf".toByteArray() + exif
        val sum = CRC32().apply { update(body) }.value.toInt()
        // After the header's own chunk.
        return png.copyOf(33) + ByteBuffer.allocate(4).putInt(exif.size).array() + body + ByteBuffer.allocate(4).putInt(sum).array() + png.drop(33)
    }

    /** A still [webp] of [w]×[h] in the extended form, which has room for a tag. */
    private fun webpWith(webp: ByteArray, w: Int, h: Int, exif: ByteArray): ByteArray {
        fun le(value: Int, n: Int) = ByteArray(n) { (value shr 8 * it).toByte() }
        // Some versions write that form themselves.
        val extended = String(webp, 12, 4) == "VP8X"
        val head = if (extended) webp.copyOfRange(12, 30).also { it[8] = (it[8].toInt() or 8).toByte() } else "VP8X".toByteArray() + le(10, 4) + le(8, 4) + le(w - 1, 3) + le(h - 1, 3)
        val body = "WEBP".toByteArray() + head + webp.drop(if (extended) 30 else 12) + "EXIF".toByteArray() + le(exif.size, 4) + exif + ByteArray(exif.size % 2)
        return "RIFF".toByteArray() + le(body.size, 4) + body
    }

    /** [b] as a viewer that knows the tag shows it: the pixel of each place, looked up by hand. */
    private fun turned(b: Bitmap, orientation: Int): Bitmap {
        val (w, h) = b.width to b.height
        // The bytes themselves: colours read one by one are converted on the way.
        val from = raw(b)
        val each = b.rowBytes / w
        val (tw, th) = if (orientation >= 5) h to w else w to h
        val to = ByteArray(from.size)
        for (y in 0 until th) for (x in 0 until tw) {
            val (fx, fy) = when (orientation) {
                2 -> w - 1 - x to y
                3 -> w - 1 - x to h - 1 - y
                4 -> x to h - 1 - y
                5 -> y to x
                6 -> y to h - 1 - x
                7 -> w - 1 - y to h - 1 - x
                8 -> w - 1 - y to x
                else -> x to y
            }
            for (i in 0 until each) to[(y * tw + x) * each + i] = from[(fy * w + fx) * each + i]
        }
        return createBitmap(tw, th, b.config!!, b.hasAlpha(), b.colorSpace!!).apply { copyPixelsFromBuffer(ByteBuffer.wrap(to)) }
    }

    private fun assertSame(what: String, expected: Bitmap, there: Bitmap) {
        assertEquals(what, expected.width to expected.height, there.width to there.height)
        assertEquals(what, expected.config, there.config)
        assertEquals(what, expected.colorSpace, there.colorSpace)
        assertEquals(what, expected.hasAlpha(), there.hasAlpha())
        assertTrue(what, raw(expected).contentEquals(raw(there)))
    }

    /** [file] in every place a picture is shown. */
    private fun PictureDecoder<Bitmap>.everywhere(file: ByteArray, type: String): Map<String, Bitmap> {
        fun loaded(side: Int, kind: PictureKind) = runBlocking {
            withTimeout(120_000) { Picture.decode(Fetched(file, type), PictureLoader.Key("s", "u", side, kind), this@everywhere) }
        }.let { (it as Picture.Bitmap).image.asAndroidBitmap() }
        return mapOf(
            "the row" to loaded(100, PictureKind.IMAGE),
            "an avatar" to loaded(40, PictureKind.AVATAR),
            "the viewer" to (viewed(file, type) as Viewed.Still).bitmap,
            "the sheet" to onDisk(file) { f ->
                val copy = StagedCopy(f, "a", type, f.length())
                val small = runBlocking { smallPicture(copy, 60, this@everywhere) }.bitmap()
                assertTrue("the file stays as it is", file.contentEquals(f.readBytes()))
                val whole = (viewed(file, type) as Viewed.Still).bitmap
                assertEquals("the sides the file is sent with", whole.width to whole.height, copy.sides)
                small
            },
        )
    }

    private fun assertTurned(decoder: PictureDecoder<Bitmap>, what: String, type: String, plain: ByteArray, tagged: ByteArray, orientation: Int) {
        val upright = decoder.everywhere(plain, type)
        for ((place, there) in decoder.everywhere(tagged, type)) assertSame("$what in $place", turned(upright.getValue(place), orientation), there)
    }

    /** A photo stands as it was taken, whatever the camera did with it. */
    @Test
    fun aPhotoIsTurnedAsItsTagSays() {
        val decoder = decoder()
        val jpeg = picture(300, 200, alpha = false).file(Bitmap.CompressFormat.JPEG)
        for (orientation in 1..8) assertTurned(decoder, "JPEG $orientation", "image/jpeg", jpeg, jpegWith(jpeg, turnedBy(orientation)), orientation)
        // In the colours it came with, and with half the bytes a pixel.
        val wide = createBitmap(300, 200, colorSpace = ColorSpace.get(ColorSpace.Named.DISPLAY_P3))
        wide.copyPixelsFromBuffer(ByteBuffer.wrap(raw(picture(300, 200, alpha = false))))
        val p3 = wide.file(Bitmap.CompressFormat.JPEG)
        assertTurned(decoder, "Display P3", "image/jpeg", p3, jpegWith(p3, turnedBy(6)), 6)
        assertEquals(wide.colorSpace, (decoder.viewed(jpegWith(p3, turnedBy(6)), "image/jpeg") as Viewed.Still).bitmap.colorSpace)
        val small = Wire.Plan(1, Wire.FIT, 300, small = true)
        assertSame("565", turned(decoder.now(jpeg, small).bitmap(), 8), decoder.now(jpegWith(jpeg, turnedBy(8)), small).bitmap())
        assertEquals(Bitmap.Config.RGB_565, decoder.now(jpegWith(jpeg, turnedBy(8)), small).bitmap().config)
        assertEquals(0, decoder.link.ends)
    }

    @Test
    fun aPngAndAWebpAreTurnedToo() {
        val decoder = decoder()
        for (alpha in listOf(false, true)) {
            val png = picture(300, 200, alpha).file(Bitmap.CompressFormat.PNG)
            assertTurned(decoder, "PNG", "image/png", png, pngWith(png, turnedBy(6)), 6)
        }
        @Suppress("DEPRECATION")
        val webp = picture(300, 200, alpha = false).file(Bitmap.CompressFormat.WEBP)
        assertTurned(decoder, "WebP", "image/webp", webp, webpWith(webp, 300, 200, turnedBy(8)), 8)
        assertEquals(0, decoder.link.ends)
    }

    /** The colours of the four corners: stored, both files have red, green, blue and white from the top left. */
    private fun corners(b: Bitmap): String = listOf(b.width / 4 to b.height / 4, b.width * 3 / 4 to b.height / 4, b.width / 4 to b.height * 3 / 4, b.width * 3 / 4 to b.height * 3 / 4)
        .joinToString("") { (x, y) ->
            val c = b.getPixel(x, y)
            when (listOf(Color.red(c), Color.green(c), Color.blue(c)).map { it > 128 }) {
                listOf(true, false, false) -> "R"
                listOf(false, true, false) -> "G"
                listOf(false, false, true) -> "B"
                listOf(true, true, true) -> "W"
                else -> "?"
            }
        }

    /** [heif] with its rotation box at [box] quarters to the left and its tag at [tag]. */
    private fun heif(heif: String, box: Int, tag: Int): ByteArray {
        val bytes = Base64.getDecoder().decode(heif)
        val text = String(bytes, Charsets.ISO_8859_1)
        bytes[text.indexOf("irot") + 4] = box.toByte()
        val entry = String(turnedBy(6), 0, 18, Charsets.ISO_8859_1)
        assertTrue(text.contains("irot") && text.contains(entry))
        bytes[text.indexOf(entry) + 19] = tag.toByte()
        return bytes
    }

    /** A HEIF has a box of its own for the turn, and a camera writes the tag beside it: only the box counts, once. */
    @Test
    fun aHeifIsTurnedByItsBoxAndOnlyOnce() {
        val kinds = buildList {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) add("image/heic" to HEIC)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) add("image/avif" to AVIF)
        }
        assumeTrue("HEIC came with Android 9", kinds.isNotEmpty())
        val decoder = decoder()
        for ((type, heif) in kinds) for (tag in listOf(1, 6, 8)) for ((box, corners) in listOf("RGBW", "GWRB", "WBGR", "BRWG").withIndex()) {
            val what = "$type, box $box, tag $tag"
            for ((place, there) in decoder.everywhere(heif(heif, box, tag), type)) {
                assertEquals("$what in $place", corners, corners(there))
                if (place != "an avatar") assertEquals("$what in $place", box % 2 == 1, there.height > there.width)
            }
        }
        assertEquals("not in the process", 0, decoder.link.sessions)
    }

    /** What is no turn, or cannot be read, leaves the picture as it is stored. */
    @Test
    fun aTagThatSaysNothingTurnsNothing() {
        val decoder = decoder()
        val jpeg = picture(300, 200, alpha = false).file(Bitmap.CompressFormat.JPEG)
        val png = picture(300, 200, alpha = false).file(Bitmap.CompressFormat.PNG)
        for ((what, exif) in listOf(
            "0" to turnedBy(0),
            "9" to turnedBy(9),
            "65535" to turnedBy(65_535),
            "a directory that leads to itself" to exif(0x0112 to 0, next = 8),
            "one inside that is itself" to exif(0x8769 to 8, 0x8825 to 8, 0xA005 to 8),
            "more entries than there are" to exif(0x0112 to 0, count = 65_535),
            "cut short" to turnedBy(6).copyOf(9),
            "nothing" to ByteArray(0),
            "noise" to ByteArray(60_000) { (it * 31).toByte() },
        )) {
            assertTurned(decoder, "JPEG, $what", "image/jpeg", jpeg, jpegWith(jpeg, exif), 1)
            assertTurned(decoder, "PNG, $what", "image/png", png, pngWith(png, exif), 1)
        }
        // Other sizes in the tag change nothing about the picture's own.
        assertTurned(decoder, "other sizes", "image/jpeg", jpeg, jpegWith(jpeg, exif(0x0100 to 9_000, 0x0101 to 7, 0x0112 to 6)), 6)
        // One of two counts, once.
        val twice = decoder.now(jpegWith(jpeg, exif(0x0112 to 6, 0x0112 to 6)), Wire.Plan(1, Wire.FIT, 300, small = false)).bitmap()
        assertEquals(200 to 300, twice.width to twice.height)
        assertEquals(0, decoder.link.ends)
    }

    /** Files made to keep a reader of the tag busy are ordinary pictures: the first block's first directory counts, and it is short work. */
    @Test
    fun filesFullOfTagsOpenAsOrdinaryPicturesDo() {
        val decoder = decoder()
        val jpeg = picture(128, 64, alpha = false).file(Bitmap.CompressFormat.JPEG)
        val png = picture(128, 64, alpha = false).file(Bitmap.CompressFormat.PNG)
        // As many entries as a segment holds, all of them directories to look into.
        val full = exif(*Array(5_400) { listOf(0x8769, 0x8825, 0xA005)[it % 3] to 8 })
        val pid = decoder.run { now(jpeg, Wire.Plan(1, Wire.FIT, 128, small = false)); link.pid }
        fun check(what: String, type: String, plain: ByteArray, file: ByteArray, orientation: Int) {
            val at = SystemClock.elapsedRealtime()
            assertTurned(decoder, what, type, plain, file, orientation)
            assertTrue("$what in ${SystemClock.elapsedRealtime() - at} ms", SystemClock.elapsedRealtime() - at < 30_000)
            assertEquals("$what: ${decoder.link.lastEnd}", 0, decoder.link.ends)
        }
        val many = (1..64).fold(ByteArrayOutputStream().apply { write(jpeg, 0, 2) }) { out, _ -> out.apply { write(jpegWith(jpeg, full).let { it.copyOfRange(2, it.size - jpeg.size + 2) }) } }.toByteArray() + jpeg.drop(2)
        check("64 blocks", "image/jpeg", jpeg, many, 1)
        check("64 blocks behind a tag", "image/jpeg", jpeg, jpegWith(many, turnedBy(6)), 6)
        val large = exif(*Array(65_535) { listOf(0x8769, 0x8825, 0xA005)[it % 3] to 8 })
        check("one large block", "image/png", png, pngWith(png, large + ByteArray(1 shl 20)), 1)
        assertEquals("the same process", pid, decoder.link.pid)
        assertTurned(decoder, "an ordinary one after them", "image/jpeg", jpeg, jpegWith(jpeg, turnedBy(8)), 8)
    }

    /** The largest a viewer shows: both the picture and the turned one are within what the process may hold. */
    @Test
    fun theLargestPictureIsTurnedWithinItsLimits() {
        val decoder = decoder()
        val side = ViewerRules.MAX_DECODED
        val jpeg = picture(side, side - 96, alpha = false).file(Bitmap.CompressFormat.JPEG)
        val plain = (decoder.viewed(jpeg, "image/jpeg") as Viewed.Still).bitmap
        val there = (decoder.viewed(jpegWith(jpeg, turnedBy(6)), "image/jpeg") as Viewed.Still).bitmap
        assertEquals(side - 96 to side, there.width to there.height)
        for ((x, y) in listOf(0 to 0, 4_095 to 0, 0 to 3_999, 4_095 to 3_999, 1_234 to 2_345)) assertEquals(plain.getPixel(x, y), there.getPixel(3_999 - y, x))
        assertEquals(0, decoder.link.ends)
    }

    /** What may move by its bytes has a player ([MovingPictureTest]); everything else is a still picture, whatever its type. */
    @Test
    fun onlyWhatMayMoveHasAPlayer() {
        val decoder = decoder()
        // 1×1, two frames; without the second it is a still picture.
        val head = "GIF89a".toByteArray() + byteArrayOf(1, 0, 1, 0, 0x80.toByte(), 0, 0, 0, 0, 0, -1, -1, -1)
        val frame = byteArrayOf(0x21, 0xF9.toByte(), 4, 0, 10, 0, 0, 0, 0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0)
        val end = byteArrayOf(0x3B)
        val plays = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
        for (file in listOf(head + frame + end, head + frame + frame + end)) {
            assertTrue(if (plays) decoder.viewed(file, "image/gif") is Viewed.Moving else decoder.viewed(file, "image/gif") is Viewed.Still)
            assertTrue(decoder.viewed(file, "image/gif", still = true) is Viewed.Still)
        }
        assertEquals("nothing runs before the player does", 0, decoder.moving?.sessions ?: 0)
        // By its bytes, not by the type it was sent with.
        val sessions = decoder.link.sessions
        val jpeg = picture(40, 30, alpha = false).file(Bitmap.CompressFormat.JPEG)
        for (type in listOf("image/gif", "image/webp", "image/heic", null)) assertTrue("$type", decoder.viewed(jpeg, type) is Viewed.Still)
        assertEquals(sessions + 4, decoder.link.sessions)
        // The box of a HEIF with another brand is no matter for the app.
        val box = byteArrayOf(0, 0, 0, 24) + "ftypcrx ".toByteArray() + ByteArray(4) + "crx isom".toByteArray() + ByteArray(100)
        for (type in listOf("image/gif", "image/heic", null)) assertEquals("$type", Viewed.FileOnly, decoder.viewed(box, type))
        assertEquals("asked of the process", sessions + 7, decoder.link.sessions)
        assertEquals(0, decoder.link.ends)
    }

    @Test
    fun whatEndsTheProcessLeavesTheViewerItsWords() {
        val own = Process.myPid()
        for ((word, answers) in listOf("eat" to setOf(Viewed.FileOnly), "lie" to setOf(Viewed.FileOnly), "die" to setOf(Viewed.FileOnly, Viewed.NotNow(noProcess = false)))) {
            val decoder = decoder(ObedientPictureService::class.java)
            val answer = decoder.viewed(word(word), "image/png")
            assertTrue("$word $answer", answer in answers)
            assertTrue("$word ended it", decoder.link.ends > 0)
            assertTrue(decoder.viewed(small(), "image/png") is Viewed.Still)
            assertEquals(own, Process.myPid())
        }
        // Without a process: not now, never a decode here; and by itself once it is there.
        val decoder = decoder()
        decoder.hidden()
        assertEquals(Viewed.NotNow(noProcess = true), decoder.viewed(small(), "image/png"))
        assertEquals(0, decoder.link.sessions)
        decoder.shown()
        assertTrue(decoder.viewed(small(), "image/png") is Viewed.Still)
        // A file that went.
        val gone = onDisk(small()) { it }
        assertEquals(Viewed.Gone, runBlocking { ViewerRules.decode("image/png", ViewerFileDecoder(LocalFile(gone.path, "image/png", 1), decoder), Viewed.FileOnly, Viewed.Gone) })
    }

    /** The send sheet with two picks of ten: every one has its picture, also those that came while the process could not be had. */
    @Test
    fun twentyLargePhotosEachGetTheirSmallPicture() = runBlocking<Unit> {
        val decoder = decoder()
        decoder.hidden()
        val photo = picture(4_000, 3_000, alpha = false).file(Bitmap.CompressFormat.JPEG)
        // Each a file of its own.
        val files = (1..20).map { i -> File.createTempFile("photo", null, app.cacheDir).apply { writeBytes(photo + i.toByte()) } }
        try {
            val shown = files.map { async(Dispatchers.IO) { small(it, "image/jpeg", 250, decoder) } }
            delay(100)
            decoder.shown()
            for (picture in withTimeout(240_000) { shown.awaitAll() }) assertEquals(250 to 187, picture.bitmap().let { it.width to it.height })
            assertEquals(20, decoder.link.sessions)
            assertEquals(0, decoder.link.ends)
        } finally {
            files.forEach { it.delete() }
        }
        assertEquals(Decoded.Cannot, small(files[0], "image/jpeg", 250, decoder))
        assertEquals("never an SVG", Decoded.Cannot, onDisk(photo) { runBlocking { small(it, "image/svg+xml", 250, decoder) } })
        // What the header check refuses for a message is not opened here either.
        val raw = byteArrayOf(0x49, 0x49, 0x2A, 0) + ByteArray(100)
        assertEquals(Decoded.Cannot, onDisk(raw) { runBlocking { small(it, "image/tiff", 250, decoder) } })
        assertEquals(20, decoder.link.sessions)
    }

    /** What the sender writes where a HEIF has its first word does not bring a file into the app's own process. */
    @Test
    fun aFileThatNamesItselfAHeifIsDecodedInTheProcess() {
        val jpeg = picture(40, 30, alpha = false).file(Bitmap.CompressFormat.JPEG)
        val head = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xFE.toByte()) + "ftypheic".toByteArray()
        // A comment as long as its first two letters say.
        val file = head + ByteArray(0x6674 - 8) + jpeg.drop(2)
        val decoder = decoder()
        for (kind in PictureKind.entries) {
            val shown = runBlocking { withTimeout(120_000) { Picture.decode(Fetched(file, "image/jpeg"), PictureLoader.Key("s", "u", 100, kind), decoder) } }
            assertTrue("$kind", shown is Picture.Bitmap)
        }
        assertEquals(2, decoder.link.sessions)
    }

    @Test
    fun aHeicIsNoMatterForTheProcess() {
        val decoder = decoder()
        val file = byteArrayOf(0, 0, 0, 24) + "ftypheic".toByteArray() + ByteArray(4) + "mif1heic".toByteArray() + ByteArray(100)
        assertEquals(Decoded.Cannot, decoder.now(file, Wire.Plan(1, Wire.FIT, 100, small = false)))
        assertEquals(0, decoder.link.sessions)
    }

    /** The file may be another one by the time it is opened for the decoder. */
    @Test
    fun theAppDecodesNoFileThatIsNoHeif() = onDisk(picture(40, 30, alpha = false).file(Bitmap.CompressFormat.JPEG)) { file ->
        val request = PictureRequest(PictureSource.OnDisk(file), false, 64L shl 20, 100, false) { _, _ -> Wire.Plan(1, Wire.FIT, 100, small = false) }
        assertEquals(null, decodeHere(request))
    }

    /** What a suspect relies on: the process that was let go is not the one that comes next, however soon. */
    @Test
    fun aProcessLetGoDoesNotComeBack() {
        val system = AndroidDecoderSystem(app, PictureService::class.java)
        val pids = (1..10).map {
            val (bound, connected) = bind(system)
            try {
                val mark = system.pipe()
                Wire.hello(connected.get(30, TimeUnit.SECONDS).ask(Wire.HELLO, Wire.VERSION, mark.writing)).also { mark.close() }
            } finally {
                bound.unbind()
            }
        }
        assertEquals(pids.toString(), 10, pids.filterNotNull().toSet().size)
    }

    private fun bind(system: AndroidDecoderSystem, gone: () -> Unit = {}): Pair<DecoderSystem.Bound, CompletableFuture<Remote>> {
        val connected = CompletableFuture<Remote>()
        val bound = system.bind(object : DecoderSystem.Events {
            override fun connected(remote: Remote) {
                connected.complete(remote)
            }

            override fun gone() = gone()
        })
        return bound!! to connected
    }

    @Test
    fun aBadOneAmongGoodOnesIsJudgedAlone() = runBlocking<Unit> {
        val (loader, decoder) = loader((1..9).associate { "$it" to picture(50 + it, 50, alpha = false).file(Bitmap.CompressFormat.PNG) } + ("bad" to word("eat")))
        val urls = listOf("1", "2", "bad") + (3..9).map { "$it" }
        val shown = withTimeout(120_000) {
            urls.map { url -> async(Dispatchers.Default) { url to loader.load(PictureLoader.Key("s", url, 100, PictureKind.IMAGE)) } }.awaitAll().toMap()
        }
        assertEquals(PictureLoader.Result.Loaded(Picture.NotRaster), shown["bad"])
        for (i in 1..9) assertEquals(50 + i, ((shown["$i"] as PictureLoader.Result.Loaded).image as Picture.Bitmap).image.width)
        assertEquals(End.Marked, decoder.link.lastEnd)
    }

    @Test
    fun severalAtOnceEachGetTheirOwn() = runBlocking<Unit> {
        val decoder = decoder()
        val files = (1..12).map { picture(900 + it, 700, alpha = false).file(Bitmap.CompressFormat.JPEG) }
        val plan = Wire.Plan(1, Wire.FIT, 2_000, small = true)
        val there = withTimeout(120_000) { files.map { async(Dispatchers.Default) { decoder.decode(request(it, plan)) } }.awaitAll() }
        for ((file, result) in files.zip(there)) assertTrue(raw(here(file, plan)).contentEquals(raw(result.bitmap())))
        assertEquals(0, decoder.link.ends)
    }

    /** Sessions that open and close all the time, under the eyes of the process's own watch. */
    @Test
    fun manySmallPicturesInARowEndNothing() = runBlocking<Unit> {
        val decoder = decoder()
        val file = small()
        val plan = Wire.Plan(1, Wire.FIT, 10, small = false)
        withTimeout(240_000) { repeat(5_000) { decoder.decode(request(file, plan)).bitmap() } }
        assertEquals("${decoder.link.lastEnd}", 0, decoder.link.ends)
    }

    /** The protocol by hand: a session closed while the process still writes its pixels. */
    @Test
    fun aSessionClosedInTheMiddleOfItsPixelsHurtsNobody() {
        val system = AndroidDecoderSystem(app, PictureService::class.java, smallPipes = true)
        val gone = CompletableFuture<Unit>()
        val (bound, connected) = bind(system) { gone.complete(Unit) }
        try {
            val remote = connected.get(30, TimeUnit.SECONDS)
            val mark = system.pipe()
            assertTrue(Wire.hello(remote.ask(Wire.HELLO, Wire.VERSION, mark.writing))!! != Process.myPid())
            mark.writing.close()
            // Something of the app's own that cannot be sent is not the process's fault.
            val closed = system.pipe().also { it.close() }
            try {
                remote.tell(Wire.SOURCE, 99, 1L, 1, closed.reading)
                fail("sent")
            } catch (e: Exception) {
                assertFalse("$e", e is Broke)
            }
            val file = picture(1_500, 1_000, alpha = false).file(Bitmap.CompressFormat.JPEG)
            for (id in 1..5) {
                val source = system.pipe()
                remote.tell(Wire.SOURCE, id, 200L shl 20, file.size, source.reading)
                source.reading.close()
                var at = 0
                while (at < file.size) at += source.writing.write(file, at)
                source.writing.close()
                assertEquals(Wire.Answer.Said(Wire.Size(1_500, 1_000)), Wire.open(remote.ask(Wire.OPEN, id)))
                val pixels = system.pipe()
                val plan = Wire.Plan(1, Wire.FIT, 1_500, small = false)
                assertTrue(Wire.picture(remote.ask(Wire.DECODE, id, 1, Wire.FIT, 1_500, 0, pixels.writing), plan) is Wire.Answer.Said)
                pixels.writing.close()
                assertTrue(pixels.reading.ready(10_000))
                pixels.reading.close()
                remote.tell(Wire.CLOSE, id)
            }
            assertFalse("no mark and no end", mark.reading.ready(500))
            assertFalse(gone.isDone)
        } finally {
            bound.unbind()
        }
        // Letting go ends it.
        gone.get(30, TimeUnit.SECONDS)
    }

    @Test
    fun thePictureProcessHasNothingOfTheApps() {
        val secret = File(app.filesDir, "picture-process-test").apply { writeText("x") }
        val server = ServerSocket(0, 5, InetAddress.getByName("127.0.0.1"))
        try {
            val told = decoder(ObedientPictureService::class.java)
                .now(word("tell ${server.localPort} ${secret.path}"), Wire.Plan(1, Wire.FIT, 10, small = false)).bitmap()
            fun number(at: Int) = told.getPixel(at, 0) and 0xFFFFFF
            assertNotEquals("its uid", Process.myUid(), number(0))
            assertTrue("isolated: ${number(0)}", number(0) % 100_000 >= 90_000)
            assertEquals("the app started in it", 0, number(1))
            assertEquals("it read a file of the app", 0, number(2))
            assertEquals("it reached the network", 0, number(3))
            // Both can be had from here.
            assertEquals("x", secret.readText())
            java.net.Socket("127.0.0.1", server.localPort).close()
        } finally {
            server.close()
            secret.delete()
        }
    }

    /** Runs the file with [word] through a loader and its next picture after it; the decoder, for what became of the process. */
    private fun ended(word: String): Triple<PictureDecoder<Bitmap>, PictureLoader.Result<Picture>, PictureLoader.Result<Picture>> {
        val own = Process.myPid()
        val (loader, decoder) = loader(mapOf("good" to picture(50, 50, alpha = false).file(Bitmap.CompressFormat.PNG), "bad" to word(word)))
        fun load(url: String, kind: PictureKind) = runBlocking { withTimeout(120_000) { loader.load(PictureLoader.Key("s", url, 100, kind)) } }
        assertTrue(load("good", PictureKind.AVATAR) is PictureLoader.Result.Loaded)
        val pid = decoder.link.pid
        assertTrue(pid > 0 && pid != own)
        assertEquals(1, decoder.link.sessions)
        val message = load("bad", PictureKind.IMAGE)
        assertTrue("$word reached it", decoder.link.sessions > 1)
        assertTrue("$word ended it", decoder.link.ends > 0)
        val avatar = load("bad", PictureKind.AVATAR)
        // The app lives, and the next picture is decoded in another process.
        assertEquals(own, Process.myPid())
        val next = (load("good", PictureKind.IMAGE) as PictureLoader.Result.Loaded).image as Picture.Bitmap
        assertEquals(50, next.image.width)
        assertNotEquals(pid, decoder.link.pid)
        return Triple(decoder, message, avatar)
    }

    private fun loader(files: Map<String, ByteArray>): Pair<PictureLoader<Picture>, PictureDecoder<Bitmap>> {
        // Told of the first change before it is made.
        var made: PictureLoader<Picture>? = null
        val decoder = decoder(
            ObedientPictureService::class.java,
            events = object : PictureDecoderEvents {
                override fun availableChanged() {
                    made?.decoderChanged()
                }

                override fun restEnded(file: String) {
                    made?.restEnded(file)
                }
            },
        )
        val loader = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(files.getValue(url), "image/png") },
            decode = { fetched, key -> Picture.decode(fetched, key, decoder) },
            sizeOf = Picture::sizeOf,
            classify = PictureErrors::classify,
            maxBytes = 10_000_000,
            clock = SystemClock::elapsedRealtime,
            available = { decoder.available.value },
            expect = decoder::expect,
            wanted = decoder::asked,
        )
        made = loader
        return loader to decoder
    }

    private fun assertCardAndLetter(message: PictureLoader.Result<Picture>, avatar: PictureLoader.Result<Picture>) {
        assertEquals("the file card", PictureLoader.Result.Loaded(Picture.NotRaster), message)
        assertTrue("its letter", avatar is PictureLoader.Result.Failed && avatar.lasting)
    }

    @Test
    fun aCrashIsThePictureProcessesOwn() {
        val (decoder, message, avatar) = ended("die")
        // The system does not always have a record of it: then the place to tap.
        val card = message == PictureLoader.Result.Loaded(Picture.NotRaster)
        assertTrue("$message ${decoder.link.lastEnd}", card || message is PictureLoader.Result.Failed && !message.lasting)
        assertTrue("$avatar", avatar is PictureLoader.Result.Failed && avatar.lasting == card)
        // On a busy device the system's crash report takes longer than the picture may: then its time was up.
        val why = decoder.link.lastEnd
        assertTrue("$why", why == End.Crashed || why == End.Unexplained || why is End.Blamed && card)
    }

    /** Android 8 puts its window "… has stopped" over the app for every crash it learns of. */
    @Test
    fun aCrashShowsNoWindowOnAndroid8() {
        assumeTrue("later versions leave out a first crash", Build.VERSION.SDK_INT < Build.VERSION_CODES.P)
        val automation = InstrumentationRegistry.getInstrumentation().uiAutomation
        ended("die")
        val until = SystemClock.uptimeMillis() + 5_000
        while (SystemClock.uptimeMillis() < until) {
            // The system's own window that names the app.
            val window = automation.rootInActiveWindow?.takeIf { it.packageName == "android" }
            val said = window?.findAccessibilityNodeInfosByText(app.getString(R.string.app_name)).orEmpty().map { it.text?.toString() }
            assertEquals(emptyList<String?>(), said)
            Thread.sleep(100)
        }
    }

    @Test
    fun aHangEndsAtItsTime() {
        val at = SystemClock.uptimeMillis()
        val (decoder, message, avatar) = ended("hang")
        assertCardAndLetter(message, avatar)
        assertTrue("${decoder.link.lastEnd}", decoder.link.lastEnd is End.Blamed)
        assertTrue(SystemClock.uptimeMillis() - at < 60_000)
    }

    @Test
    fun tooMuchMemoryLeavesItsMark() {
        val (decoder, message, avatar) = ended("eat")
        assertCardAndLetter(message, avatar)
        assertEquals(End.Marked, decoder.link.lastEnd)
    }

    @Test
    fun anErrorLeavesItsMark() {
        val (decoder, message, avatar) = ended("throw")
        assertCardAndLetter(message, avatar)
        assertEquals(End.Marked, decoder.link.lastEnd)
    }

    @Test
    fun aLieAboutTheSizeIsNotBelieved() {
        val (decoder, message, avatar) = ended("lie")
        assertCardAndLetter(message, avatar)
        assertTrue("${decoder.link.lastEnd}", decoder.link.lastEnd is End.Blamed)
    }

    private fun texts(): Set<String> {
        val found = HashSet<String>()
        fun walk(node: AccessibilityNodeInfo?) {
            node ?: return
            node.text?.let { found += it.toString() }
            node.contentDescription?.let { found += it.toString() }
            for (i in 0 until node.childCount) walk(node.getChild(i))
        }
        walk(InstrumentationRegistry.getInstrumentation().uiAutomation.rootInActiveWindow)
        return found
    }

    @Test
    fun theScreenShowsTheFileAndTheLetter() {
        // Android 8 lays "Rustket has stopped" over the app, though only its picture process ended.
        assumeTrue(Build.VERSION.SDK_INT >= Build.VERSION_CODES.P)
        app.acceptTermsForTest()
        val good = picture(50, 50, alpha = false).file(Bitmap.CompressFormat.PNG)
        val (loader, decoder) = loader(mapOf("good" to good, "bad" to word("eat")))
        val shown = listOf("good" to "good-picture.png", "bad" to "bad-picture.png").map { (url, name) ->
            AttachmentNode(Shown.Picture(url, ImageBox(100, 100), null, name, null, null))
        }
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.setContent {
                    RustketTheme(darkTheme = false) {
                        ProvideTexts {
                            CompositionLocalProvider(LocalPictures provides loader) {
                                Column {
                                    Avatar("s", "bad", "Zoe", KindIcon.CHANNEL, 44.dp, { SystemClock.elapsedRealtime() })
                                    Attachments(shown, AttachmentContext("s", rememberRoomFormats(), true, { _, _ -> }, {}, {}, SystemClock::elapsedRealtime))
                                }
                            }
                        }
                    }
                }
            }
            runBlocking {
                withTimeout(120_000) {
                    while (true) {
                        val keys = listOf(PictureKind.IMAGE, PictureKind.AVATAR).map { kind ->
                            loader.load(PictureLoader.Key("s", "bad", 100, kind))
                        }
                        val other = loader.load(PictureLoader.Key("s", "good", 100, PictureKind.IMAGE))
                        if (other is PictureLoader.Result.Loaded && keys[0] == PictureLoader.Result.Loaded(Picture.NotRaster) && texts().any { "bad-picture.png" in it }) {
                            assertTrue(keys[1] is PictureLoader.Result.Failed)
                            break
                        }
                        delay(100)
                    }
                }
            }
            scenario.onActivity { assertFalse(it.isFinishing) }
        }
        assertTrue(decoder.link.ends > 0)
    }
}

/** 128×64, four colours, a rotation box and a tag; made with libheif and libavif. */
private const val HEIC =
    "AAAAHGZ0eXBoZWljAAAAAG1pZjFoZWljbWlhZgAAAY1tZXRhAAAAAAAAACFoZGxyAAAAAAAAAABwaWN0AAAAAAAAAAAAAAAAAAAAAA5waXRtAAAAAAABAAAANGlsb2MAAAAAREAAAgAB" +
        "AAAAAAGxAAEAAAAAAAAASwACAAAAAAH8AAEAAAAAAAAAJAAAADhpaW5mAAAAAAACAAAAFWluZmUCAAAAAAEAAGh2YzEAAAAAFWluZmUCAAABAAIAAEV4aWYAAAAAzGlwcnAAAACtaXBj" +
        "bwAAAHhodmNDAQNwAAAAAAAAAAAAHvAA/P34+AAADwMgAAEAGEABDAH//wNwAAADAJAAAAMAAAMAHroCQCEAAQArQgEBA3AAAAMAkAAAAwAAAwAeoBAgQWW6kkprm4CGgwIAAAMAAgAA" +
        "AwACECIAAQAHRAHBcrAiQAAAABRpc3BlAAAAAAAAAIAAAABAAAAAEHBpeGkAAAAAAwgICAAAAAlpcm90AwAAABdpcG1hAAAAAAAAAAEAAQSBAgOEAAAAGmlyZWYAAAAAAAAADmNkc2MA" +
        "AgABAAEAAAB3bWRhdAAAAEcoAa8TgOaocNP//iaUf/0654fp5dLQln/903sL/Nyhf/HjNXP/9KbUwKx+Ocnf3sa//On63ARgf+R26f+aBzDnjCPh/qbvcAAAAAZFeGlmAABNTQAqAAAA" +
        "CAABARIAAwAAAAEABgAAAAAAAA=="

private const val AVIF =
    "AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAAE9bWV0YQAAAAAAAAAoaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAGxpYmF2aWYAAAAADnBpdG0AAAAAAAEAAAAsaWxv" +
        "YwAAAABEAAACAAEAAAABAAABiQAAADgAAgAAAAEAAAFlAAAAJAAAAEFpaW5mAAAAAAACAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAAAZaW5mZQIAAAAAAgAARXhpZkV4aWYAAAAA" +
        "GmlyZWYAAAAAAAAADmNkc2MAAgABAAEAAAB0aXBycAAAAFRpcGNvAAAAFGlzcGUAAAAAAAAAgAAAAEAAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAIAAgAC" +
        "gAAAAAlpcm90AwAAABhpcG1hAAAAAAAAAAEAAQUBAoMEhQAAAGRtZGF0AAAABkV4aWYAAE1NACoAAAAIAAEBEgADAAAAAQAGAAAAAAAAEgAKBhgZf//IhDIsF8AAAEAA8sjR0HmPs60t" +
        "QF3qA1tqqxSC/egjWny4IxjiDl9nJsxi0livW4w="
