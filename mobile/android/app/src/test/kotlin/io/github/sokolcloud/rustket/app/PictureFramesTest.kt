package io.github.sokolcloud.rustket.app

import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ImageBitmapConfig
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import io.github.sokolcloud.rustket.decoder.NoDecoderSystem
import io.github.sokolcloud.rustket.ui.Picture
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.RandomAccessFile
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A letter avatar as Rocket.Chat makes one. */
internal const val LETTER_SVG =
    """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200" pointer-events="none"><rect width="100%" height="100%" fill="#F44336"/><text text-anchor="middle" y="50%" x="50%" dy="0.36em" pointer-events="auto" fill="#ffffff" font-family="'Helvetica'" font-weight="400" font-size="125">B</text></svg>"""

/** Which pictures are decoded, judged by their headers alone (no pixel of any of them exists here). */
class PictureFramesTest {
    private val mib = 1L shl 20

    /** The least and the most a phone gives a decode. */
    private val small = PictureFrames.limit(heap = 1)
    private val large = PictureFrames.limit(heap = Long.MAX_VALUE)

    private fun bytes(vararg b: Int) = ByteArray(b.size) { b[it].toByte() }

    private fun be(v: Int, n: Int) = ByteArray(n) { (v shr 8 * (n - 1 - it)).toByte() }

    private fun le(v: Int, n: Int) = ByteArray(n) { (v shr 8 * it).toByte() }

    private fun join(vararg parts: ByteArray) = ByteArrayOutputStream().apply { parts.forEach(::write) }.toByteArray()

    private fun png(w: Int, h: Int, interlaced: Boolean = false, depth: Int = 8) = join(
        bytes(0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A), be(13, 4), "IHDR".toByteArray(),
        be(w, 4), be(h, 4), bytes(depth, 6, 0, 0, if (interlaced) 1 else 0), be(0, 4),
    )

    private fun pngChunk(name: String, data: ByteArray) = join(be(data.size, 4), name.toByteArray(), data, be(0, 4))

    /** A plain 10 × 10 PNG with [before] and [after] its pixels. */
    private fun pngWith(before: List<ByteArray> = emptyList(), after: List<ByteArray> = emptyList()) =
        join(png(10, 10), *before.toTypedArray(), pngChunk("IDAT", ByteArray(30)), *after.toTypedArray(), pngChunk("IEND", ByteArray(0)))

    private fun itxt(packed: Boolean, size: Int) =
        pngChunk("iTXt", join("XML:com.adobe.xmp".toByteArray(), bytes(0, if (packed) 1 else 0, 0, 0, 0), ByteArray(size) { 'x'.code.toByte() }))

    private fun gif(w: Int, h: Int) = join("GIF89a".toByteArray(), le(w, 2), le(h, 2), bytes(0, 0, 0))

    private fun chunk(name: String, data: ByteArray) = join(name.toByteArray(), le(data.size, 4), data, ByteArray(data.size % 2))

    private fun webp(vararg chunks: ByteArray) = join("RIFF".toByteArray(), le(4 + chunks.sumOf { it.size }, 4), "WEBP".toByteArray(), *chunks)

    private fun vp8x(w: Int, h: Int) = chunk("VP8X", join(bytes(0, 0, 0, 0), le(w - 1, 3), le(h - 1, 3)))

    private fun vp8(w: Int, h: Int) = chunk("VP8 ", join(bytes(0, 0, 0, 0x9D, 0x01, 0x2A), le(w, 2), le(h, 2)))

    private fun vp8l(w: Int, h: Int) = chunk("VP8L", join(bytes(0x2F), le(w - 1 or (h - 1 shl 14), 4)))

    private fun sof(marker: Int, w: Int, h: Int, sampling: Int = 0x22, parts: Int = 3) = join(
        bytes(0xFF, marker), be(8 + 3 * parts, 2), bytes(8), be(h, 2), be(w, 2), bytes(parts),
        *Array(parts) { bytes(it + 1, if (it == 0) sampling else 0x11, 0) },
    )

    private fun sos(parts: Int) = join(bytes(0xFF, 0xDA), be(6 + 2 * parts, 2), bytes(parts), ByteArray(2 * parts + 3))

    private fun segment(marker: Int, data: ByteArray) = join(bytes(0xFF, marker), be(data.size + 2, 2), data)

    private fun jpeg(vararg parts: ByteArray) = join(bytes(0xFF, 0xD8), segment(0xE0, ByteArray(14)), *parts, bytes(0, 1, 2, 0xFF, 0, 0xFF, 0xD9))

    private val xmp = "http://ns.adobe.com/xap/1.0/\u0000".toByteArray()

    /** [text] as the extended XMP of a JPEG, in as many segments as it takes; [whole] is the length it claims. */
    private fun extended(text: ByteArray, whole: Int = text.size) = join(
        *(text.indices step 65_400).map { at ->
            segment(0xE1, join("http://ns.adobe.com/xmp/extension/\u0000".toByteArray(), ByteArray(32) { 'A'.code.toByte() }, be(whole, 4), be(at, 4), text.copyOfRange(at, minOf(at + 65_400, text.size))))
        }.toTypedArray(),
    )

    /** The list of [n] pictures of a JPEG. */
    private fun mpf(n: Int, little: Boolean = false): ByteArray {
        fun v(v: Int, n: Int) = if (little) le(v, n) else be(v, n)
        return segment(
            0xE2,
            join(
                "MPF\u0000".toByteArray(), (if (little) "II" else "MM").toByteArray(), v(42, 2), v(8, 4), v(3, 2),
                v(0xB000, 2), v(7, 2), v(4, 4), "0100".toByteArray(), v(0xB001, 2), v(4, 2), v(1, 4), v(n, 4), v(0xB002, 2), v(7, 2), v(16 * n, 4), v(50, 4),
                v(0, 4), ByteArray(16 * n),
            ),
        )
    }

    private fun box(name: String, vararg data: ByteArray, long: Boolean = false): ByteArray {
        val size = data.sumOf { it.size } + if (long) 16 else 8
        return join(be(if (long) 1 else size, 4), name.toByteArray(), if (long) join(be(0, 4), be(size, 4)) else ByteArray(0), *data)
    }

    private fun ispe(w: Int, h: Int, long: Boolean = false) = box("ispe", be(0, 4), be(w, 4), be(h, 4), long = long)

    private fun infe(id: Int, type: String) = box("infe", be(2 shl 24, 4), be(id, 2), be(0, 2), type.toByteArray(), bytes(0))

    /** Pictures by id, each at its place among the bytes of the idat box. */
    private fun iloc(places: Map<Int, Int>, extents: Int = 1, method: Int = 1) = box(
        "iloc", be(1 shl 24, 4), be(0x4400, 2), be(places.size, 2),
        *places.map { (id, at) -> join(be(id, 2), be(method, 2), be(0, 2), be(extents, 2), *Array(extents) { join(be(at, 4), be(8, 4)) }) }.toTypedArray(),
    )

    private fun grid(w: Int, h: Int, wide: Boolean = false) = join(bytes(0, if (wide) 1 else 0, 5, 7), be(w, if (wide) 4 else 2), be(h, if (wide) 4 else 2))

    private fun heif(vararg meta: ByteArray, brand: String = "heic") =
        join(box("ftyp", brand.toByteArray(), be(0, 4), "mif1".toByteArray()), box("meta", be(0, 4), *meta), box("mdat", ByteArray(500)))

    private fun header(b: ByteArray) = PictureHeader.read(PictureBytes.of(b))

    private fun shown(b: ByteArray, w: Int, h: Int, limit: Long) = PictureFrames.sample(header(b), w, h, 800, limit) != null

    @Test
    fun theLimitFollowsThePhonesMemory() {
        assertEquals(64 * mib, small)
        assertEquals(192 * mib, PictureFrames.limit(heap = 192 * mib))
        assertEquals(256 * mib, large)
    }

    @Test
    fun hugeFramesBecomeCards() {
        // A side of 10 000 is no measure: 10 000 × 10 000 pixels held whole are 400 MB.
        val (w, h) = 10_000 to 10_000
        for ((name, b) in listOf(
            "interlaced PNG" to png(w, h, interlaced = true),
            "GIF" to gif(w, h),
            "lossless WebP" to webp(vp8l(w, h)),
            "lossless WebP, extended" to webp(vp8x(w, h), chunk("ICCP", ByteArray(3)), vp8l(w, h)),
            "transparent WebP" to webp(vp8x(w, h), chunk("ALPH", ByteArray(5)), vp8(w, h)),
            "moving WebP" to webp(vp8x(w, h), chunk("ANIM", ByteArray(6))),
            "progressive JPEG" to jpeg(sof(0xC2, w, h), sos(3)),
            "JPEG in several scans" to jpeg(sof(0xC0, w, h), segment(0xC4, ByteArray(20)), sos(1)),
            "JPEG with a progressive picture inside" to jpeg(sof(0xC0, 100, 100), sos(3), bytes(1, 2, 3, 0xFF, 0xD9, 0xFF, 0xD8), sof(0xC2, w, h), sos(1)),
            "raw photo" to join(bytes(0x49, 0x49, 0x2A, 0), ByteArray(100)),
            "raw photo, the other byte order" to join(bytes(0x4D, 0x4D, 0, 0x2A), ByteArray(100)),
            "icon" to join(bytes(0, 0, 1, 0, 1, 0), png(w, h)),
            "HEIF" to join(be(24, 4), "ftypheic".toByteArray(), ByteArray(12)),
            "BMP" to join("BM".toByteArray(), ByteArray(60)),
            "unknown" to ByteArray(100),
            "nothing" to ByteArray(0),
        )) {
            assertFalse(name, shown(b, w, h, large))
            assertTrue(name, header(b).heavy)
            assertNull(name, PictureFrames.avatarSample(header(b), w, h, 100, large))
        }
        // The size the platform's decoder reads counts, also where the header says less.
        assertFalse(shown(gif(10, 10), w, h, large))
    }

    @Test
    fun aGifSaysOneOfItsTwoVersions() {
        for (version in listOf("GIF87a", "GIF89a")) {
            val b = join(version.toByteArray(), gif(300, 200).copyOfRange(6, 13))
            assertEquals(300 to 200, header(b).run { width to height })
            assertTrue(version, shown(b, 300, 200, small))
        }
        for (other in listOf("GIF88a", "GIF8aa", "GIF89b", "GIF87A", "GIF80a")) assertCard(other, join(other.toByteArray(), gif(100, 100).copyOfRange(6, 13)))
        assertCard("cut short", "GIF89".toByteArray())
    }

    @Test
    fun anIconThatNamesItselfAHeifIsAnIcon() {
        val rest = join("ftypheic".toByteArray(), be(0, 4), "mif1".toByteArray(), box("meta", be(0, 4), ispe(10, 10)))
        assertTrue(header(join(be(20, 4), rest)).opens(large))
        for (kind in 1..2) assertFalse(header(join(bytes(0, 0, kind, 0), rest)).opens(large))
    }

    /** Refused as a message's picture, and as an avatar, when the platform reads its size as 100 × 100. */
    private fun assertCard(name: String, b: ByteArray) {
        assertFalse(name, header(b).opens(large) && shown(b, 100, 100, large))
        assertNull(name, PictureFrames.avatarSample(header(b), 100, 100, 100, large))
        assertTrue(name, header(b).heavy)
    }

    @Test
    fun aPictureInsideAPngCounts() {
        fun outer(vararg maps: ByteArray) = join(png(100, 100), *maps.map { pngChunk("gdAT", it) }.toTypedArray(), pngChunk("IDAT", ByteArray(30)), pngChunk("IEND", ByteArray(0)))
        val texts = pngWith(List(200) { pngChunk("zTXt", ByteArray(7_700)) })
        for ((name, b) in listOf(
            "texts" to outer(texts),
            "texts of one of several" to outer(png(50, 50), texts, png(50, 50)),
            "interlaced" to outer(png(20_000, 20_000, interlaced = true)),
            "plain" to outer(png(20_000, 20_000)),
            "plain, the first of several" to outer(png(20_000, 20_000), png(10, 10)),
            "after the pixels" to pngWith(after = listOf(pngChunk("gdAT", png(20_000, 20_000)))),
        )) assertCard(name, b)
        assertFalse(header(outer(texts)).opens(large))
        // Larger than the outer picture it is written out whole, four bytes a pixel; no larger, it is shrunk with it.
        val small = png(200, 100)
        assertEquals(3L * small.size + 4 * 20_000, header(outer(small)).held(100, 100))
        assertEquals(3L * small.size, header(outer(png(100, 100))).held(100, 100))
        // One of 16 bits takes eight, and counts also where another has more pixels.
        val deep = png(200, 100, depth = 16)
        assertEquals(3L * deep.size + 8 * 20_000, header(outer(deep)).held(100, 100))
        assertEquals(3L * (deep.size + small.size) + 8 * 20_000, header(outer(png(250, 100), deep)).held(100, 100))
        assertCard("16 bits", outer(png(8_000, 8_000, depth = 16)))
        // What is no PNG is not opened, nor a picture inside the one inside.
        assertEquals(3L * 500, header(outer(ByteArray(500))).held(100, 100))
        val nested = outer(png(20_000, 20_000))
        assertEquals(3L * nested.size + 3L * png(1, 1).size, header(outer(nested)).held(100, 100))
    }

    @Test
    fun anHdrScreenshotStaysAPicture() {
        for ((w, h) in listOf(1080 to 2400, 1440 to 3200)) for (part in listOf(1, 2)) {
            val map = join(png(w / part, h / part), pngChunk("gmAP", ByteArray(60)), pngChunk("iCCP", ByteArray(500)), pngChunk("IDAT", ByteArray(3 shl 20)), pngChunk("IEND", ByteArray(0)))
            val b = join(png(w, h), pngChunk("iCCP", ByteArray(500)), pngChunk("gmAP", ByteArray(4)), pngChunk("gdAT", map), pngChunk("IDAT", ByteArray(100)), pngChunk("IEND", ByteArray(0)))
            assertTrue(header(b).opens(small) && shown(b, w, h, small))
            // The system collects a long one slowly, so nothing waits behind it.
            assertTrue(header(b).heavy)
        }
        val most = 4 shl 20
        assertTrue(shown(pngWith(listOf(pngChunk("gdAT", ByteArray(most)))), 10, 10, small))
        assertFalse(shown(pngWith(listOf(pngChunk("gdAT", ByteArray(most + 1)))), 10, 10, large))
        assertFalse(header(pngWith(listOf(pngChunk("gdAT", ByteArray(2 shl 20))))).heavy)
    }

    @Test
    fun aPictureInsideAJpegCounts() {
        val outer = arrayOf(sof(0xC0, 100, 100), sos(3), bytes(0xFF, 0xD9))
        val huge = join(bytes(0xFF, 0xD8), sof(0xC0, 20_000, 20_000), sos(3))
        val map = "HDR_GAIN_MAP\u0000".toByteArray()
        for ((name, b) in listOf(
            "plain" to jpeg(*outer, huge),
            "in a segment before it" to jpeg(segment(0xE1, huge), *outer),
            "in segments of its own" to jpeg(segment(0xEF, join(map, bytes(1, 2), png(20_000, 20_000))), segment(0xEF, join(map, bytes(2, 2), ByteArray(50))), *outer),
            "in segments of its own, after fill bytes" to jpeg(bytes(0xFF, 0xFF), segment(0xEF, join(map, bytes(1, 1), ByteArray(50))), *outer),
        )) assertCard(name, b)
        // Four bytes a pixel, only when it is the larger one.
        assertEquals(4L * 20_000, header(jpeg(*outer, sof(0xC0, 200, 100), sos(3))).held(100, 100))
        assertEquals(0, header(jpeg(*outer, sof(0xC0, 100, 100), sos(3))).held(100, 100))
        // An APP15 of another kind says nothing.
        assertEquals(0, header(jpeg(segment(0xEF, ByteArray(50)), *outer)).held(100, 100))
    }

    @Test
    fun theCoefficientsOfTwoPicturesAreHeldAtOnce() {
        // 6 000 × 6 000 keep 108 MB: one is within the limit, two are, a third is not opened.
        val one = join(sof(0xC2, 6_000, 6_000), sos(3))
        val two = join(sof(0xC2, 6_000, 3_000), sos(3))
        assertEquals(108_000_000L, header(jpeg(one)).held(6_000, 6_000))
        assertEquals(162_000_000L, header(jpeg(one, two)).held(6_000, 6_000))
        assertEquals(162_000_000L, header(jpeg(two, one, two)).held(6_000, 6_000))
        // A list of pictures may name the same one twice.
        assertEquals(216_000_000L, header(jpeg(segment(0xE2, "MPF\u0000MM".toByteArray()), one)).held(6_000, 6_000))
    }

    @Test
    fun theSizeOfAJpegIsThatOfItsOwnFrame() {
        val preview = segment(0xE1, join(bytes(0xFF, 0xD8), sof(0xC0, 1920, 1080), sos(3)))
        val b = jpeg(preview, bytes(0xFF, 0xFF), segment(0xE2, ByteArray(20)), sof(0xC0, 100, 80), sos(3), bytes(0xFF, 0xD9, 0xFF, 0xD8), sof(0xC0, 200, 200))
        assertEquals(100 to 80, header(b).run { width to height })
        assertEquals(0 to 0, header(jpeg(preview, sos(3))).run { width to height })
        // A cropped photo with the preview of the whole one is still small.
        assertTrue(shown(b, 100, 80, small))
        assertFalse(header(b).heavy)
    }

    @Test
    fun aMarkerWithoutALengthEndsTheWalkToTheFirstScan() {
        for (marker in listOf(0x00, 0x01, 0xD0, 0xD7)) {
            // The next segment's own marker taken for a length ends 65 534 bytes on, at a scan of all components.
            val scans = join(*Array(3_000) { sos(3) })
            val lure = join(segment(0xFE, scans), segment(0xFE, join(ByteArray(6), scans)))
            assertEquals(listOf(0xFF, 0xDA), List(2) { lure[0xFFFE + it].toInt() and 0xFF })
            val b = jpeg(sof(0xC0, 10_000, 10_000), bytes(0xFF, marker), lure, sos(1))
            assertCard("$marker", b)
            assertEquals("$marker", 300_000_000L, header(b).held(10_000, 10_000))
        }
    }

    @Test
    fun theTextsOfAJpegCountWhatTheyAreReadInto() {
        fun nested(n: Int) = join(*Array(n) { "<a>".toByteArray() })
        val frame = join(sof(0xC0, 100, 100), sos(3))
        for ((name, b) in listOf(
            "elements" to jpeg(extended(nested(1_100_000)), frame),
            "elements, after the picture" to jpeg(frame, bytes(0xFF, 0xD9, 0xFF, 0xD8), extended(nested(1_100_000)), frame),
            "elements, listed" to jpeg(mpf(2), extended(nested(600_000)), frame),
            "attributes" to jpeg(extended(join(*Array(1_100_000) { " a=''".toByteArray() })), frame),
            "a length past the file" to jpeg(extended(ByteArray(10), whole = 0xFFFFFFF0.toInt()), frame),
            "a length past the file, below an Int's end" to jpeg(extended(ByteArray(10), whole = 1_000_000), frame),
            "a list of many pictures" to jpeg(mpf(4_000), frame),
            "many lists" to jpeg(*Array(17) { mpf(1) }, frame),
            "a list of many pictures, the other byte order" to jpeg(mpf(17, little = true), frame),
        )) assertCard(name, b)
        // Each element once, the longer text twice; all of it once more for a picture that is listed.
        assertEquals(256L * 1_000, header(jpeg(segment(0xE1, join(xmp, nested(1_000))), frame)).held(100, 100))
        val long = extended(nested(100_000))
        assertEquals(256L * 100_000 + 2 * 300_000, header(jpeg(long, frame)).held(100, 100))
        assertEquals(2 * (256L * 100_000 + 2 * 300_000), header(jpeg(mpf(3), long, frame)).held(100, 100))
        // Other segments are not read as text.
        assertEquals(0, header(jpeg(segment(0xE1, nested(1_000)), frame)).held(100, 100))
    }

    @Test
    fun aTextWithADeclarationIsNotRead() {
        val frame = join(sof(0xC0, 100, 100), sos(3))
        val text = "<!DOCTYPE r[<!ATTLIST a b CDATA ''>]><r><a/></r>"
        for (set in listOf(Charsets.UTF_8, Charsets.UTF_16LE, Charsets.UTF_16BE)) {
            val b = text.toByteArray(set)
            assertCard("$set", jpeg(segment(0xE1, join(xmp, b)), frame))
            // Cut within both openings, the parts in either order.
            val wide = b.size / text.length
            for (cut in 1..wide) {
                val first = if (set == Charsets.UTF_16BE) cut + 1 else cut
                val second = first + wide * text.indexOf("<!A")
                val parts = listOf(b.copyOfRange(0, first), b.copyOfRange(first, second), b.copyOfRange(second, b.size)).map { extended(it, whole = b.size) }
                assertCard("$set, $cut", jpeg(*parts.toTypedArray(), frame))
                assertCard("$set, $cut, turned", jpeg(*parts.reversed().toTypedArray(), frame))
            }
        }
        assertTrue(header(jpeg(segment(0xE1, join(xmp, "<a b='What a day!'/>".toByteArray())), frame)).opens(small))
    }

    @Test
    fun aFrameMayFillTheLimit() {
        for ((w, h) in listOf(8192 to 6144, 8192 to 8192, 4096 to 4096)) {
            val b = heif(infe(1, "hvc1"), iloc(mapOf(1 to 0)), ispe(w, h), box("idat", ByteArray(16)))
            assertTrue("$w", shown(b, w, h, 4L * w * h))
            // Of tiles, as a phone writes it, with a colour profile and the properties of each tile.
            val n = w * h / 512 / 512
            val tiled = heif(
                *Array(n) { infe(it + 1, "hvc1") }, infe(n + 1, "grid"), iloc(mapOf(n + 1 to 0)), box("idat", grid(w, h)),
                box("ipco", ispe(512, 512), ispe(w, h), box("colr", ByteArray(4_000))),
                box("ipma", be(0, 4), be(n + 1, 4), *Array(n + 1) { join(be(it + 1, 2), bytes(3, 1, 2, 3)) }),
                box("iref", be(0, 4), box("dimg", be(n + 1, 2), be(n, 2), *Array(n) { be(it + 1, 2) })),
            )
            assertTrue("$w, tiles", shown(tiled, w, h, 4L * w * h))
        }
    }

    @Test
    fun whoHasWhatCounts() {
        fun owners(n: Int) = box("ipma", be(0, 4), be(1, 4), be(1, 2), bytes(0), ByteArray(n) { 1 })
        for (brand in listOf("heic", "avif")) for ((name, meta) in listOf(
            "a long property of many" to arrayOf(ispe(100, 100), box("ipco", ByteArray(500 shl 10)), owners(4_080)),
            "the same in several lists" to arrayOf(ispe(100, 100), *Array(20) { owners(204) }, box("ipco", ByteArray(500 shl 10), long = true)),
            "many that belong together" to arrayOf(ispe(100, 100), box("iref", ByteArray(4 shl 20))),
        )) assertCard("$name, $brand", heif(*meta, brand = brand))
        // The picture, a property for each byte of the list, and what each byte of both lists can name.
        val counted = heif(ispe(100, 100), box("ipco", ByteArray(1_000)), owners(9), box("iref", ByteArray(30)))
        assertEquals(4L * 10_000 + 20 * 1_000 + (20 + 30) * 128, header(counted).held(100, 100))
    }

    @Test
    fun aPhotoWithLongTextsStaysAPhoto() {
        val frame = join(sof(0xC0, 4000, 3000), segment(0xC4, ByteArray(20)), sos(3))
        val depth = join("<x:xmpmeta><rdf:Description GDepth:Data=\"".toByteArray(), ByteArray(5_000_000) { 'A'.code.toByte() }, "==\"/></x:xmpmeta>".toByteArray())
        val edits = "<rdf:li crs:What=\"Mask/Paint\">d 0.345678 0.123456</rdf:li>\n".repeat(900).toByteArray()
        val many = "<rdf:li crs:What=\"Mask/Paint\">d 0.345678 0.123456</rdf:li>\n".repeat(5_000).toByteArray()
        for ((name, b) in listOf(
            "a depth map" to jpeg(segment(0xE1, join(xmp, "<x/>".toByteArray())), extended(depth), frame),
            "a depth map and a list" to jpeg(extended(depth), mpf(2), frame),
            "thousands of elements" to jpeg(segment(0xE1, join(xmp, edits)), extended(many), frame),
            "a list of three pictures" to jpeg(mpf(3), frame, bytes(0xFF, 0xD9, 0xFF, 0xD8), sof(0xC0, 1000, 750, parts = 1), sos(1), bytes(0xFF, 0xD9)),
            "a list of three pictures, the other byte order" to jpeg(mpf(3, little = true), frame),
            "a list of sixteen" to jpeg(mpf(16), *Array(15) { mpf(1) }, frame),
        )) {
            assertTrue(name, header(b).opens(small) && shown(b, 4000, 3000, small))
            assertFalse(name, header(b).heavy)
        }
    }

    @Test
    fun theTextsOfAJpegAreCountedInOnePass() {
        // Segments that lie over one another, each as long as one can be.
        val b = join(bytes(0xFF, 0xD8), *Array(50_000) { join(bytes(0xFF, 0xE1, 0xFF, 0xFF), xmp, "<a>".toByteArray()) }, sof(0xC0, 100, 100), sos(3))
        var reads = 0L
        val whole = PictureBytes.of(b)
        val header = PictureHeader.read(object : PictureBytes {
            override val size = whole.size

            override fun at(at: Long): Int {
                reads++
                return whole.at(at)
            }
        })
        assertTrue("$reads", reads < 10L * b.size)
        assertEquals(256L * 50_000, header.held(100, 100))
    }

    @Test
    fun whatAHeifListsCounts() {
        fun listed(n: Int, beside: Int, method: Int = 1, extents: Int = 1) =
            arrayOf(ispe(100, 100), iloc(List(n) { it + 1 to 0 }.toMap(), extents = extents, method = method), box("idat", ByteArray(beside)))
        // Entries without a byte for their extents.
        val empty = box("iloc", be(1 shl 24, 4), be(0, 2), be(200, 2), *Array(200) { join(be(it + 1, 2), be(0, 4), be(0xFFFF, 2)) })
        for (brand in listOf("heic", "avif")) for ((name, meta) in listOf(
            "many places beside" to listed(4_000, 500 shl 10),
            "a long box beside" to listed(1_000, 7 shl 20),
            "a long box beside, in its long form" to arrayOf(iloc(List(1_000) { it + 1 to 0 }.toMap()), box("idat", ByteArray(7 shl 20), long = true), ispe(100, 100)),
            "the longest of several" to arrayOf(*listed(1_000, 7 shl 20), box("idat", ByteArray(10))),
            "more places than are read" to listed(10_001, 10, method = 0),
            "more items than are read" to arrayOf(ispe(100, 100), *Array(10_001) { infe(it, "av01") }),
            "pieces without end" to arrayOf(ispe(100, 100), empty, empty),
        )) assertCard("$name, $brand", heif(*meta, brand = brand))
        // The picture and the one inside, an entry, a piece of its bytes and a copy of the box.
        assertEquals(4L * 10_000 + 3 * (512 + 64 + 1_000), header(heif(*listed(3, 1_000))).held(100, 100))
        assertEquals(4L * 10_000 + 3 * (512 + 64), header(heif(*listed(3, 1_000, method = 0))).held(100, 100))
        // To the end of the box around it.
        val open = join(be(0, 4), "idat".toByteArray(), ByteArray(992))
        assertEquals(4L * 10_000 + 512 + 64 + 992, header(heif(ispe(100, 100), iloc(mapOf(1 to 0)), open)).held(100, 100))
        // The tiles of a photo of 200 megapixels.
        val tiles = heif(*Array(800) { infe(it + 1, "hvc1") }, iloc(List(800) { it + 1 to 0 }.toMap(), method = 0), box("idat", grid(100, 100)), ispe(100, 100))
        assertTrue(header(tiles).opens(small) && !header(tiles).heavy)
    }

    @Test
    fun aPictureInsideAHeifCounts() {
        val outer = ispe(100, 100)
        for (brand in listOf("heic", "avif")) for ((name, meta) in listOf(
            "larger" to arrayOf(outer, ispe(20_000, 20_000)),
            "larger, the long form" to arrayOf(ispe(20_000, 20_000, long = true), outer),
            "a side past an Int" to arrayOf(outer, ispe(-1, 100)),
            "composed" to arrayOf(infe(1, "av01"), infe(2, "grid"), iloc(mapOf(1 to 0, 2 to 8)), outer, box("idat", grid(100, 100), grid(16_000, 16_000))),
            "composed, long sides" to arrayOf(iloc(mapOf(2 to 0)), outer, box("idat", grid(16_000, 16_000, wide = true)), infe(2, "grid")),
            "composed of layers" to arrayOf(infe(2, "iovl"), iloc(mapOf(2 to 0)), outer, box("idat", ByteArray(10), be(16_000, 2), be(16_000, 2))),
            "composed, in pieces" to arrayOf(infe(2, "grid"), iloc(mapOf(2 to 0), extents = 2), outer, box("idat", grid(100, 100), grid(100, 100))),
            "composed, from another picture" to arrayOf(infe(2, "grid"), iloc(mapOf(2 to 0), method = 2), outer, box("idat", grid(100, 100))),
            "composed of more than are read" to Array(20) { infe(it, "grid") },
        )) assertCard("$name, $brand", heif(*meta, brand = brand))
        // Behind the boxes.
        val at = heif(infe(2, "grid"), iloc(mapOf(2 to 0), method = 0), outer).size
        assertCard("composed, elsewhere", join(heif(infe(2, "grid"), iloc(mapOf(2 to at), method = 0), outer), grid(16_000, 16_000)))
        // Read whole, and written out beside it.
        assertEquals(8L * 20_000, header(heif(outer, ispe(200, 100))).held(100, 100))
        assertEquals(4L * 10_000, header(heif(outer, ispe(100, 50))).held(100, 100))
    }

    @Test
    fun thePhotosOfAPhoneStayPhotos() {
        // An iPhone's HEIC: tiles, the photo, its gain map, a depth map, a preview; the sizes of what is composed among the bytes.
        fun heic(w: Int, h: Int) = heif(
            infe(1, "hvc1"), infe(49, "grid"), infe(50, "hvc1"), infe(63, "grid"), infe(64, "tmap"),
            iloc(mapOf(1 to 0, 49 to 0, 50 to 0, 63 to 8, 64 to 0)),
            box("idat", grid(w, h), grid(w / 2, h / 2)),
            ispe(512, 512), ispe(w, h), ispe(w / 2, h / 2), ispe(768, 576), ispe(320, 240),
        )
        for ((w, h) in listOf(4032 to 3024, 4000 to 3000)) assertTrue(header(heic(w, h)).opens(small) && shown(heic(w, h), w, h, small))
        // A maker's own bytes behind the boxes, which look like a box shorter than its head.
        val trailer = join(heic(4000, 3000), be(4, 4), "SEFH".toByteArray(), ByteArray(100) { 1 })
        assertTrue(header(trailer).opens(small) && shown(trailer, 4000, 3000, small))
        // Turned on its side by the platform.
        assertTrue(shown(heic(4032, 3024), 3024, 4032, small))
        for ((w, h) in listOf(5712 to 4284, 8064 to 6048, 16_000 to 4_000)) {
            // Beside its pixels, its lists: five items, their places, and the 16 bytes beside for each.
            assertEquals(4L * w * h + 5 * 512 + 5 * (512 + 64 + 16), header(heic(w, h)).held(w, h))
            assertTrue(header(heic(w, h)).opens(large) && shown(heic(w, h), w, h, large))
        }
        // HDR photos as JPEG: a preview, a maker's preview, a colour profile, texts, a list of pictures, the gain map behind.
        for ((w, h, part) in listOf(Triple(4080, 3072, 4), Triple(4000, 3000, 2), Triple(4032, 3024, 2), Triple(16_320, 12_240, 4), Triple(4000, 3000, 1), Triple(12_000, 2_500, 4))) {
            val preview = join(bytes(0xFF, 0xD8), sof(0xC0, 512, 384), sos(3), bytes(0xFF, 0xD9))
            val b = jpeg(
                segment(0xE1, join("Exif\u0000\u0000".toByteArray(), preview)), segment(0xE1, "http://ns.adobe.com/xap/1.0/\u0000<x/>".toByteArray()),
                segment(0xE2, "ICC_PROFILE\u0000".toByteArray()), mpf(2), segment(0xE4, join(bytes(0xFF, 0xD8), sof(0xC0, 1920, 1440), sos(3))),
                sof(0xC0, w, h), segment(0xC4, ByteArray(20)), sos(3), bytes(1, 2, 0xFF, 0, 0xFF, 0xD9),
                bytes(0xFF, 0xD8), sof(0xC0, w / part, h / part, parts = if (part == 1) 3 else 1), sos(if (part == 1) 3 else 1),
            )
            // Its one element, once more for the list.
            assertEquals(2 * 256L, header(b).held(w, h))
            assertTrue(header(b).opens(small) && shown(b, w, h, small))
        }
        // Screenshots, and a WebP with a profile and texts.
        val shot = join(png(1440, 3200), pngChunk("iCCP", ByteArray(3_000)), itxt(packed = false, size = 3_000), pngChunk("eXIf", ByteArray(500)))
        assertTrue(header(shot).opens(small) && shown(shot, 1440, 3200, small))
        assertFalse(header(shot).heavy)
        val webp = webp(vp8x(1440, 3200), chunk("ICCP", ByteArray(3_000)), vp8(1440, 3200), chunk("EXIF", ByteArray(500)), chunk("XMP ", ByteArray(3_000)))
        assertTrue(header(webp).opens(small) && shown(webp, 1440, 3200, small))
    }

    @Test
    fun ordinaryPicturesOfTheseFormatsAreShown() {
        for (b in listOf(png(1920, 1080, interlaced = true), gif(1920, 1080), webp(vp8l(1920, 1080)), jpeg(sof(0xC2, 1920, 1080), sos(3)), join(be(24, 4), "ftypavif".toByteArray()), join("BM".toByteArray(), ByteArray(60)))) {
            assertTrue(shown(b, 1920, 1080, small))
        }
        // A 12-megapixel progressive photo on the smallest phone, one of 48 on a larger one only.
        assertTrue(shown(jpeg(sof(0xC2, 4000, 3000), sos(3)), 4000, 3000, small))
        val photo = jpeg(sof(0xC2, 8000, 6000), sos(3))
        assertFalse(shown(photo, 8000, 6000, small))
        assertTrue(shown(photo, 8000, 6000, large))
        // What it holds follows its sampling and depth.
        assertEquals(3L * 48_000_000, header(photo).held(8000, 6000))
        assertEquals(6L * 48_000_000, header(jpeg(sof(0xC2, 8000, 6000, sampling = 0x11), sos(3))).held(8000, 6000))
        assertEquals(8L * 100, header(png(10, 10, interlaced = true, depth = 16)).held(10, 10))
        assertEquals(8, header(png(10, 10, depth = 16)).output)
        assertEquals(4, header(png(10, 10)).output)
        assertEquals(ViewerDecode.Decode(2), ViewerRules.plan("image/png", 4096, 4096, header(png(4096, 4096, depth = 16)), large))
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan("image/png", 4096, 4096, header(png(4096, 4096)), large))
    }

    @Test
    fun aFormatNotListedIsNeverDecoded() {
        for ((name, b) in listOf(
            "raw photo" to join(bytes(0x49, 0x49, 0x2A, 0), ByteArray(100)),
            "raw photo, the other byte order" to join(bytes(0x4D, 0x4D, 0, 0x2A), ByteArray(100)),
            "icon" to join(bytes(0, 0, 1, 0, 1, 0), png(10, 10)),
            "unknown" to ByteArray(100),
            "nothing" to ByteArray(0),
        )) {
            assertFalse(name, header(b).opens(large))
            assertFalse(name, shown(b, 10, 10, large))
            assertNull(name, PictureFrames.avatarSample(header(b), 10, 10, 100, large))
        }
    }

    @Test
    fun theTextsOfAPngCountWhatTheyMayUnpackTo() {
        val packed = mapOf(
            "zTXt" to pngChunk("zTXt", ByteArray(7_700)),
            "iTXt" to itxt(packed = true, size = 7_700),
        )
        for ((name, one) in packed) {
            val many = List(200) { one }
            // Wherever they stand.
            for (b in listOf(pngWith(before = many), pngWith(after = many), pngWith(many.take(100), many.take(100)))) {
                assertFalse(name, header(b).opens(large))
                assertFalse(name, shown(b, 10, 10, large))
                assertNull(name, PictureFrames.avatarSample(header(b), 10, 10, 100, large))
                assertTrue(name, header(b).heavy)
            }
        }
        // At most 8 MB each, and no more than their bytes can unpack to.
        assertEquals(2 * 8_000_000L, header(pngWith(List(2) { pngChunk("zTXt", ByteArray(100_000)) })).held(10, 10))
        assertEquals(1_032L * 100, header(pngWith(listOf(pngChunk("zTXt", ByteArray(100))))).held(10, 10))
        assertEquals(1_032L * 100, header(pngWith(listOf(pngChunk("iCCP", ByteArray(100))))).held(10, 10))
        assertEquals(100L + 22 + 50 + 2 * 60, header(pngWith(listOf(itxt(packed = false, size = 100), pngChunk("tEXt", ByteArray(50)), pngChunk("sPLT", ByteArray(60))))).held(10, 10))
        // Beside the frame of an interlaced one.
        assertEquals(4L * 100 + 50, header(join(png(10, 10, interlaced = true), pngChunk("tEXt", ByteArray(50)))).held(10, 10))
    }

    @Test
    fun aPngWithOrdinaryTextsStaysAPicture() {
        for (b in listOf(
            pngWith(listOf(itxt(packed = false, size = 5_000))),
            pngWith(listOf(itxt(packed = true, size = 5_000))),
            pngWith(listOf(pngChunk("zTXt", ByteArray(20_000)))),
            pngWith(listOf(pngChunk("iCCP", ByteArray(3_000)), itxt(packed = false, size = 5_000), pngChunk("tEXt", ByteArray(200_000)))),
            // A moving one: its frames are not texts.
            pngWith(after = List(100) { pngChunk("fdAT", ByteArray(100_000)) }),
        )) {
            assertTrue(header(b).opens(small))
            assertTrue(shown(b, 10, 10, small))
            assertFalse(header(b).heavy)
        }
    }

    @Test
    fun aLongChunkOfAPngIsNotCollected() {
        val most = 2 shl 20
        for (name in listOf("iTXt", "tEXt", "eXIf", "fdAT")) {
            assertTrue(name, shown(pngWith(listOf(pngChunk(name, ByteArray(most)))), 10, 10, small))
            assertFalse(name, shown(pngWith(listOf(pngChunk(name, ByteArray(most + 1)))), 10, 10, large))
        }
        // Pixels are read as they come.
        assertTrue(shown(pngWith(listOf(pngChunk("IDAT", ByteArray(most + 1)))), 10, 10, small))
    }

    @Test
    fun whatHoldsTooMuchNeverReachesThePlatform() = runBlocking {
        val system = NoDecoderSystem()
        val decoder = system.decoder()
        suspend fun decode(b: ByteArray, kind: PictureKind) =
            Picture.decode(Fetched(b, "image/png"), PictureLoader.Key("s", "u", 100, kind), decoder)
        for (b in listOf(pngWith(List(200) { pngChunk("zTXt", ByteArray(7_700)) }), join(bytes(0x49, 0x49, 0x2A, 0), ByteArray(100)))) {
            assertEquals(Picture.NotRaster, decode(b, PictureKind.IMAGE))
            assertNull(decode(b, PictureKind.AVATAR))
            // Nor does it wait to be decoded alone.
            assertFalse(Fetched(b, "image/png").heavy)
        }
        assertEquals(0, system.starts.get())
        // An ordinary one gets there.
        for (kind in PictureKind.entries) {
            val failed = runCatching { decode(png(10, 10), kind) }.exceptionOrNull() as PictureFailed
            assertEquals(PictureFailure.NO_DECODER, failed.failure)
        }
        assertEquals(1, system.starts.get())
    }

    @Test
    fun aLargePhotoStaysAPhoto() {
        // 64, 108 and 200 megapixels, on the smallest phone.
        for ((w, h) in listOf(9248 to 6936, 12_000 to 9_000, 16_320 to 12_240)) {
            for (b in listOf(jpeg(sof(0xC0, w, h), segment(0xC4, ByteArray(20)), sos(3)), jpeg(sof(0xC1, w, h, parts = 1), sos(1)))) {
                assertEquals(0, header(b).held(w, h))
                assertTrue(shown(b, w, h, small))
                // Decoded alone all the same.
                assertTrue(header(b).heavy)
            }
        }
        assertEquals(0, header(webp(vp8(9000, 7000))).held(9000, 7000))
        assertEquals(0, header(webp(vp8x(9000, 7000), vp8(9000, 7000))).held(9000, 7000))
        // The small picture inside an HDR photo changes nothing, nor the one a camera leaves in its notes.
        val hdr = jpeg(segment(0xE1, join(sof(0xC0, 160, 120), sos(1))), sof(0xC0, 12_000, 9_000), sos(3), bytes(0xFF, 0xD9, 0xFF, 0xD8), sof(0xC0, 3000, 2250, parts = 1), sos(1))
        assertTrue(shown(hdr, 12_000, 9_000, small))
        // A PNG or a WebP is unpacked to its last pixel however small it is shown: up to 100 million.
        assertTrue(shown(png(9248, 6936), 9248, 6936, small))
        assertTrue(shown(png(100_000, 1_000), 100_000, 1_000, small))
        for (b in listOf(png(10_001, 10_000), webp(vp8(10_001, 10_000)))) assertFalse(shown(b, 10_001, 10_000, large))
        // Without end it is not: a decode cannot be stopped.
        assertFalse(shown(jpeg(sof(0xC0, 65_000, 65_000), sos(3)), 65_000, 65_000, large))
        assertFalse(shown(png(Int.MAX_VALUE, Int.MAX_VALUE), Int.MAX_VALUE, Int.MAX_VALUE, large))
    }

    @Test
    fun theCacheCountsTheBytesOfEachPixel() {
        class Image(override val config: ImageBitmapConfig) : ImageBitmap {
            override val width = 100
            override val height = 50
            override val colorSpace = ColorSpaces.Srgb
            override val hasAlpha = false

            override fun readPixels(buffer: IntArray, startX: Int, startY: Int, width: Int, height: Int, bufferOffset: Int, stride: Int) = Unit

            override fun prepareToDraw() = Unit
        }
        for ((config, bytes) in listOf(ImageBitmapConfig.Rgb565 to 2, ImageBitmapConfig.Argb8888 to 4, ImageBitmapConfig.F16 to 8)) {
            assertEquals(bytes * 5_000, Picture.sizeOf(Picture.Bitmap(Image(config))))
        }
    }

    @Test
    fun anOrdinaryPictureWaitsForNoOther() {
        for (b in listOf(png(1920, 1080), gif(480, 360), webp(vp8(1920, 1080)), jpeg(sof(0xC0, 4000, 3000), sos(3)), jpeg(sof(0xC2, 1920, 1080), sos(3)))) {
            assertFalse(header(b).heavy)
        }
    }

    @Test
    fun theSampleKeepsThePictureAtLeastAsLargeAsItsPlace() {
        val h = header(png(4000, 3000))
        assertEquals(4, PictureFrames.sample(h, 4000, 3000, 800))
        assertEquals(2, PictureFrames.avatarSample(h, 4000, 3000, 800))
        assertEquals(1, PictureFrames.sample(h, 100, 100, 800))
        for (bad in listOf(PictureFrames.sample(h, 0, 10, 800), PictureFrames.sample(h, 10, -1, 800), PictureFrames.sample(h, 10, 10, 0))) assertNull(bad)
        // An avatar is filled by its shorter side, so a long one would stay large.
        assertNull(PictureFrames.avatarSample(h, 100_000, 200, 120))
        assertNotNull(PictureFrames.sample(h, 100_000, 200, 120))
    }

    @Test
    fun aBrokenHeaderIsReadToItsEndAndNoFurther() {
        val whole = listOf(png(10, 10), pngWith(listOf(itxt(packed = true, size = 9), pngChunk("zTXt", ByteArray(5)))), gif(10, 10), webp(vp8x(10, 10), vp8l(10, 10)), jpeg(sof(0xC0, 10, 10), sos(3)))
        val inside = listOf(
            pngWith(listOf(pngChunk("gdAT", pngWith(listOf(itxt(packed = true, size = 9)))))),
            jpeg(mpf(3), mpf(3, little = true), extended("<a b='c'/>".toByteArray()), sof(0xC0, 10, 10), sos(3)),
            jpeg(segment(0xEF, "HDR_GAIN_MAP".toByteArray()), sof(0xC0, 10, 10), sos(3)),
            heif(infe(2, "grid"), iloc(mapOf(1 to 0, 2 to 0)), ispe(10, 10, long = true), box("idat", grid(10, 10, wide = true))),
        )
        for (b in whole + inside) for (n in 0..b.size) header(b.copyOf(n)).held(10, 10)
        // Chunks and segments without end, and frame headers one after another.
        header(webp(*Array(100) { chunk("JUNK", ByteArray(0)) }))
        header(pngWith(List(100_000) { pngChunk("iTXt", ByteArray(0)) }))
        for (length in listOf(-1, Int.MIN_VALUE, Int.MAX_VALUE)) header(join(png(10, 10), be(length, 4), "zTXt".toByteArray(), ByteArray(100)))
        for (length in listOf(-1, Int.MIN_VALUE, Int.MAX_VALUE, 0, 1)) header(join(box("ftyp", ByteArray(12)), be(length, 4), "meta".toByteArray(), ByteArray(100) { -1 }))
        header(heif(box("iloc", ByteArray(2) { 2 }, ByteArray(300) { -1 }), infe(0xFFFF, "grid")))
        header(join(box("ftyp", ByteArray(12)), *Array(100_000) { box("free") }))
        header(jpeg(sof(0xC0, 9_000, 9_000), *Array(200) { segment(0xFE, ByteArray(0)) }))
        header(join(bytes(0xFF, 0xD8, 0xFF), ByteArray(100_000) { -1 }))
        header(join(bytes(0xFF, 0xD8), *Array(5_000) { sof(0xC0, 5_000 + it, 5_000) }))
    }

    @Test
    fun aJpegOfManyFramesIsLeftAfterAFew() {
        // Each frame header is followed by segments that lead far through the file.
        val far = join(*Array(64) { segment(0xE1, ByteArray(1_000)) })
        val b = join(bytes(0xFF, 0xD8), *Array(2_000) { sof(0xC0, 100, 100) }, far)
        var reads = 0
        val bytes = PictureBytes.of(b)
        val header = PictureHeader.read(object : PictureBytes {
            override val size = bytes.size

            override fun at(at: Long): Int {
                reads++
                return bytes.at(at)
            }
        })
        assertTrue("$reads", reads < 20_000)
        assertFalse(header.fits(100, 100, large))
        // What a camera writes is far from it: a preview in the notes, the picture, its gain map.
        assertTrue(shown(jpeg(*Array(15) { sof(0xC0, 100, 100) }, sos(3)), 100, 100, small))
    }

    @Test
    fun onlyWhatADecoderSeesIsHeavy() {
        val svg = LETTER_SVG.toByteArray()
        assertTrue(header(svg).heavy)
        for (type in listOf(PictureRoutes.SVG, null, "image/png")) assertFalse("$type", Fetched(svg, type).heavy)
        assertFalse(Fetched(ByteArray(5_000), "text/html").heavy)
        assertTrue(Fetched(png(9_000, 9_000), "image/png").heavy)
        assertTrue(Fetched(join(be(24, 4), "ftypheic".toByteArray(), ByteArray(5_000)), "image/heic").heavy)
        assertFalse(Fetched(ByteArray(5_000), "image/heic").heavy)
    }

    private fun PictureHeader.fields() = PictureHeader::class.java.declaredFields
        .filter { !java.lang.reflect.Modifier.isStatic(it.modifiers) }.map { it.isAccessible = true; it.name to it.get(this) }

    /** Going from marker to marker finds what going from byte to byte does, whatever the file holds. */
    @Test
    fun aJpegsHeaderIsTheSameByMarkersAsByBytes() {
        val r = java.util.Random(7)
        val xml = segment(0xE1, join(xmp, "<a b='c' d='e'/>".repeat(20).toByteArray()))
        val files = listOf(
            jpeg(sof(0xC0, 4_000, 3_000), sos(3), ByteArray(70_000) { r.nextInt().toByte() }),
            jpeg(xml, sof(0xC2, 4_000, 3_000), sos(3), bytes(0xFF, 0xD9, 0xFF, 0xD8), xml, sof(0xC0, 1_000, 750), sos(1)),
            jpeg(mpf(3), extended("<x y='z'>".repeat(9_000).toByteArray()), sof(0xC0, 4_000, 3_000), sos(3)),
            join(bytes(0xFF, 0xD8), ByteArray(140_000) { -1 }),
            join(bytes(0xFF, 0xD8, 0xFF), ByteArray(140_000)),
            bytes(0xFF, 0xD8, 0xFF),
        )
        val disk = File.createTempFile("picture", null)
        try {
            for ((n, file) in files.withIndex()) for (turn in 0..40) {
                val b = file.copyOf()
                if (turn > 0 && b.size > 100) repeat(1 + r.nextInt(8)) {
                    val at = 2 + r.nextInt((if (r.nextBoolean()) minOf(b.size, 1_000) else b.size) - 14)
                    when (r.nextInt(4)) {
                        0 -> b[at] = r.nextInt().toByte()
                        1 -> sof(0xC0 + r.nextInt(16), r.nextInt(9_000), 99).copyInto(b, at, 0, 12)
                        2 -> bytes(0xFF, 0xC0 + r.nextInt(64), 0, r.nextInt(256)).copyInto(b, at)
                        else -> "<!".toByteArray().copyInto(b, at)
                    }
                }
                val whole = PictureBytes.of(b)
                val byBytes = PictureHeader.read(object : PictureBytes by whole {
                    override fun marker(from: Long) = from
                }).fields()
                assertEquals("$n $turn", byBytes, header(b).fields())
                disk.writeBytes(b)
                assertEquals("$n $turn on the disk", byBytes, FileBytes.header(disk.path).fields())
            }
        } finally {
            disk.delete()
        }
    }

    @Test
    fun theNextMarkerIsTheNearest() {
        val window = 65_536
        val b = ByteArray(3 * window + 10).also { for (at in listOf(0, 5, window - 1, window, 3 * window)) it[at] = -1 }
        val disk = File.createTempFile("picture", null).apply { writeBytes(b) }
        try {
            RandomAccessFile(disk, "r").use { f ->
                for (read in listOf(PictureBytes.of(b), FileBytes(f))) {
                    val found = listOf(0, 1, 6, window, window + 1, 3 * window + 1, b.size).map { read.marker(it.toLong()).toInt() }
                    assertEquals(listOf(0, 5, window - 1, window, 3 * window, b.size, b.size), found)
                }
            }
        } finally {
            disk.delete()
        }
    }

    @Test
    fun aFileIsReadAsItsBytesAre() {
        val file = File.createTempFile("picture", null)
        try {
            // The second picture's header across the edge of a window.
            val b = join(jpeg(sof(0xC0, 100, 100), sos(3)), ByteArray(65_530 - 60), sof(0xC2, 10_000, 10_000), sos(1))
            file.writeBytes(b)
            RandomAccessFile(file, "r").use { f ->
                val read = FileBytes(f)
                for (i in listOf(0L, 65_535L, 65_536L, 3L, b.size - 1L)) assertEquals(b[i.toInt()].toInt() and 0xFF, read.at(i))
                assertEquals(-1, read.at(b.size.toLong()))
                assertEquals(-1, read.at(-1))
            }
            val fromFile = FileBytes.header(file.path)
            assertEquals(header(b).held(100, 100), fromFile.held(100, 100))
            // Its coefficients, and the pixels it is written out to.
            assertEquals(300_000_000L + 400_000_000, fromFile.held(100, 100))
        } finally {
            file.delete()
        }
    }
}
