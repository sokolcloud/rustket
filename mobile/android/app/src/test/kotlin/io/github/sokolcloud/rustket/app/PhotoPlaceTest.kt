package io.github.sokolcloud.rustket.app

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.util.zip.CRC32
import kotlin.random.Random
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The place where a photo or video was taken goes, everything else stays. */
class PhotoPlaceTest {
    private val root: File = Files.createTempDirectory("place").toFile()

    @After
    fun clean() {
        root.deleteRecursively()
    }

    private fun text(s: String) = s.toByteArray(Charsets.ISO_8859_1)

    private fun join(vararg parts: ByteArray): ByteArray = ByteArrayOutputStream().apply { parts.forEach(::write) }.toByteArray()

    /** Exif with the camera's name, the list of the place (latitude outside its entry, its letter in it) and a word behind it. */
    private fun exif(order: ByteOrder, gpsAt: Int = 38, latitudeAt: Int = 68, entries: Int = 2): ByteArray {
        val b = ByteBuffer.allocate(108).order(order)
        b.put(text(if (order == ByteOrder.LITTLE_ENDIAN) "II" else "MM")).putShort(42).putInt(8)
        // The first list: the camera's name (8 letters elsewhere), the place's list.
        b.putShort(2)
        b.putShort(0x010f).putShort(2).putInt(8).putInt(92)
        b.putShort(0x8825.toShort()).putShort(4).putInt(1).putInt(gpsAt)
        b.putInt(0)
        b.position(38)
        b.putShort(entries.toShort())
        b.putShort(1).putShort(2).putInt(2).put(text("N\u0000\u0000\u0000"))
        b.putShort(2).putShort(5).putInt(3).putInt(latitudeAt)
        b.putInt(0)
        b.position(68)
        for (n in listOf(13, 1, 45, 1, 22, 1)) b.putInt(n)
        b.put(text("TestCam\u0000")).put(text("the end."))
        return b.array()
    }

    private fun segment(marker: Int, body: ByteArray): ByteArray =
        join(byteArrayOf(0xff.toByte(), marker.toByte(), ((body.size + 2) shr 8).toByte(), (body.size + 2).toByte()), body)

    private val picture = join(byteArrayOf(0xff.toByte(), 0xda.toByte(), 0, 2), text("GPSLatitude=\"13,45N\" is no word of the picture"), byteArrayOf(0xff.toByte(), 0xd9.toByte()))

    private fun jpeg(vararg segments: ByteArray) = join(byteArrayOf(0xff.toByte(), 0xd8.toByte()), segment(0xe0, text("JFIF\u0000")), *segments, picture)

    private fun removed(bytes: ByteArray, gone: Boolean): ByteArray {
        val f = File(root, "photo").apply { writeBytes(bytes) }
        assertEquals(gone, PhotoPlace.remove(f))
        val after = f.readBytes()
        assertEquals(bytes.size, after.size)
        // Nothing is left for a second time.
        assertFalse(PhotoPlace.remove(f))
        return after
    }

    @Test
    fun thePlaceGoesOutOfAPhoto() {
        for (order in listOf(ByteOrder.LITTLE_ENDIAN, ByteOrder.BIG_ENDIAN)) {
            val expected = exif(order).also {
                it.fill(0, 38, 64)
                it.fill(0, 68, 92)
            }
            val head = text("Exif\u0000\u0000")
            assertArrayEquals(jpeg(segment(0xe1, join(head, expected))), removed(jpeg(segment(0xe1, join(head, exif(order)))), gone = true))
        }
    }

    @Test
    fun thePlaceGoesOutOfItsXmp() {
        fun xmp(latitude: String, longitude: String) = segment(
            0xe1,
            text(
                "http://ns.adobe.com/xap/1.0/\u0000<rdf:Description exif:GPSLatitude=\"$latitude\" tiff:Make=\"TestCam\">" +
                    "<exif:GPSLongitude>$longitude</exif:GPSLongitude>\n<dc:title>A trip</dc:title>",
            ),
        )
        assertArrayEquals(jpeg(xmp(" ".repeat(9), " ".repeat(10))), removed(jpeg(xmp("13,45.37N", "100,30.09E")), gone = true))
    }

    private fun box(type: String, vararg holds: ByteArray): ByteArray {
        val body = join(*holds)
        return join(ByteBuffer.allocate(4).putInt(body.size + 8).array(), text(type), body)
    }

    @Test
    fun thePlaceGoesOutOfAVideo() {
        fun video(place: ByteArray) = join(
            box("ftyp", text("mp42\u0000\u0000\u0000\u0000mp42")),
            box("mdat", text("\u00a9xyz is no word of the film")),
            box("moov", box("mvhd", ByteArray(20)), box("udta", box("name", text("A trip")), place), box("trak", ByteArray(12))),
        )
        val before = text("\u0000\u0012\u0015\u00c7+13.7563+100.5018/")
        assertArrayEquals(video(box("free", ByteArray(before.size))), removed(video(box("\u00a9xyz", before)), gone = true))
    }

    /** A second picture behind the first one's end, and the film of a moving photo. */
    @Test
    fun thePlaceGoesOutOfWhatStandsBehindAPhoto() {
        val head = text("Exif\u0000\u0000")
        val order = ByteOrder.BIG_ENDIAN
        val clean = exif(order).also {
            it.fill(0, 38, 64)
            it.fill(0, 68, 92)
        }
        fun moving(exif: ByteArray, place: ByteArray) = join(
            jpeg(),
            // Across the end of what is read at once.
            ByteArray(256 * 1024 - 300),
            jpeg(segment(0xe1, join(head, exif))),
            box("ftyp", text("mp42")),
            box("moov", box("udta", place)),
        )
        assertArrayEquals(moving(clean, box("free", ByteArray(20))), removed(moving(exif(order), box("\u00a9xyz", ByteArray(20) { 1 })), gone = true))
    }

    @Test
    fun aBlockIsFoundWhereverTheReadingIsCut() {
        val head = text("Exif\u0000\u0000")
        for (shift in 0..40) {
            val bytes = join(jpeg(), ByteArray(256 * 1024 - 20 - jpeg().size - shift), jpeg(segment(0xe1, join(head, exif(ByteOrder.LITTLE_ENDIAN)))))
            removed(bytes, gone = true)
        }
    }

    @Test
    fun thePlaceGoesOutOfAHeic() {
        val order = ByteOrder.BIG_ENDIAN
        val clean = exif(order).also {
            it.fill(0, 38, 64)
            it.fill(0, 68, 92)
        }
        for (brand in listOf("heic", "mif1", "avif")) {
            fun heic(exif: ByteArray, latitude: String) = join(
                box("ftyp", text(brand)),
                box("meta", ByteArray(40)),
                box(
                    "mdat",
                    byteArrayOf(0, 0, 0, 6),
                    text("Exif\u0000\u0000"),
                    exif,
                    text("<x:xmpmeta><exif:GPSLatitude>$latitude</exif:GPSLatitude></x:xmpmeta>GPSLatitude=\"1\" is no word of the picture"),
                ),
            )
            assertArrayEquals(heic(clean, "      "), removed(heic(exif(order), "13,45N"), gone = true))
        }
    }

    private fun part(type: String, body: ByteArray): ByteArray {
        val named = join(text(type), body)
        val sum = CRC32().apply { update(named) }.value.toInt()
        return join(ByteBuffer.allocate(4).putInt(body.size).array(), named, ByteBuffer.allocate(4).putInt(sum).array())
    }

    private fun png(vararg parts: ByteArray) =
        join(text("\u0089PNG\r\n\u001a\n"), part("IHDR", ByteArray(13)), *parts, part("IEND", ByteArray(0)))

    private fun clean(order: ByteOrder) = exif(order).also {
        it.fill(0, 38, 64)
        it.fill(0, 68, 92)
    }

    /** Exif before the pixels and behind them (a second reading by the system sees only the one before), bare and with its name. */
    @Test
    fun thePlaceGoesOutOfAPng() {
        val pixels = part("IDAT", text("eXIf and GPSLatitude=\"13,45N\" are no words of the picture"))
        val name = text("Exif\u0000\u0000")
        for (order in listOf(ByteOrder.LITTLE_ENDIAN, ByteOrder.BIG_ENDIAN)) {
            for (head in listOf(ByteArray(0), name)) {
                fun before(exif: ByteArray) = png(part("eXIf", join(head, exif)), pixels)
                assertArrayEquals(before(clean(order)), removed(before(exif(order)), gone = true))
                fun behind(exif: ByteArray) = png(pixels, part("eXIf", join(head, exif)), part("tEXt", text("Title\u0000A trip")))
                assertArrayEquals(behind(clean(order)), removed(behind(exif(order)), gone = true))
            }
        }
        fun xmp(latitude: String) = png(
            pixels,
            part("iTXt", text("XML:com.adobe.xmp\u0000\u0000\u0000\u0000\u0000<x:xmpmeta><exif:GPSLatitude>$latitude</exif:GPSLatitude></x:xmpmeta>")),
        )
        assertArrayEquals(xmp("      "), removed(xmp("13,45N"), gone = true))
    }

    /** Packed XMP, and what ImageMagick writes of a photo's Exif, are not read: the whole word goes, its neighbours stay. */
    @Test
    fun aWordOfAPngThatHidesThePlaceGoes() {
        val title = part("tEXt", text("Title\u0000A trip"))
        for (
            (type, word) in listOf(
                "iTXt" to "XML:com.adobe.xmp\u0000\u0001\u0000\u0000\u0000packed",
                "zTXt" to "XML:com.adobe.xmp\u0000\u0000packed",
                "zTXt" to "Raw profile type exif\u0000\u0000packed",
                "tEXt" to "Raw profile type APP1\u0000\nexif\n 114\n457869660000",
                "tEXt" to "exif:GPSLatitude\u000013/1, 45/1, 22/1",
                "iTXt" to "XML:com.adobe.xmp\u0000\u0000\u0000\u0000\u0000" + "x".repeat(1024 * 1024),
            )
        ) {
            val before = png(title, part(type, text(word)), title)
            assertArrayEquals(word.take(30), png(title, part("noNe", ByteArray(word.length)), title), removed(before, gone = true))
        }
        // The camera's other words, and a profile of colours.
        for ((type, word) in listOf("tEXt" to "exif:Make\u0000TestCam", "zTXt" to "Raw profile type icc\u0000\u0000packed", "tEXt" to "no key at all")) {
            val same = png(part(type, text(word)))
            assertArrayEquals(word, same, removed(same, gone = false))
        }
    }

    @Test
    fun thePlaceGoesOutOfAWebp() {
        fun part(type: String, body: ByteArray) =
            join(text(type), ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(body.size).array(), body, ByteArray(body.size % 2))
        fun webp(vararg parts: ByteArray): ByteArray = join(*parts).let {
            join(text("RIFF"), ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(it.size + 4).array(), text("WEBP"), it)
        }
        // An odd length: the next part begins behind a filling byte.
        val pixels = part("VP8 ", text("EXIF and GPSLatitude=\"13,45N\" are no words"))
        for (head in listOf("", "Exif\u0000\u0000")) {
            fun photo(exif: ByteArray, latitude: String) = webp(
                pixels,
                part("EXIF", join(text(head), exif)),
                part("XMP ", text("<x:xmpmeta><exif:GPSLatitude>$latitude</exif:GPSLatitude></x:xmpmeta>")),
            )
            val order = ByteOrder.LITTLE_ENDIAN
            assertArrayEquals(photo(clean(order), "      "), removed(photo(exif(order), "13,45N"), gone = true))
        }
        fun long(type: String, body: ByteArray) = webp(pixels, part(type, body), pixels)
        val size = 1024 * 1024 + 1
        assertArrayEquals(long("noNe", ByteArray(size)), removed(long("XMP ", ByteArray(size) { 'x'.code.toByte() }), gone = true))
    }

    @Test
    fun thePlaceGoesOutOfAGif() {
        val trailer = ByteArray(257) { (255 - it).toByte() }
        fun gif(latitude: String) = join(
            text("GIF89a"),
            ByteArray(7),
            byteArrayOf(0x21, 0xff.toByte(), 11),
            text("XMP DataXMP<?xpacket begin=\"\"?><x:xmpmeta><rdf:Description exif:GPSLatitude=\"$latitude\"/></x:xmpmeta>"),
            byteArrayOf(1),
            trailer,
            text(",GPSLatitude=\"13,45N\" is no word of the picture;"),
        )
        for (version in listOf("GIF87a", "GIF89a")) {
            fun of(latitude: String) = gif(latitude).also { text(version).copyInto(it) }
            assertArrayEquals(of("      "), removed(of("13,45N"), gone = true))
        }
        assertArrayEquals(gif("      "), removed(gif("      "), gone = false))
    }

    @Test
    fun appleSWordOfThePlaceGoesOutOfAVideo() {
        fun video(place: String) = join(
            box("ftyp", text("qt  ")),
            box("moov", box("meta", box("keys", text("com.apple.quicktime.location.ISO6709")), box("ilst", text(place + "2026-12-30T12:00:00+0700")))),
            box("mdat", text("+13.7563+100.5018/")),
        )
        for (place in listOf("+13.7563+100.5018+003.250/", "-13.7563-100.5018/")) {
            assertArrayEquals(video(" ".repeat(place.length)), removed(video(place), gone = true))
        }
    }

    @Test
    fun whatHasNoneOrIsBrokenStaysAsItIs() {
        val head = text("Exif\u0000\u0000")
        val order = ByteOrder.LITTLE_ENDIAN
        val whole = jpeg(segment(0xe1, join(head, exif(order))))
        val same = listOf(
            ByteArray(0),
            text("a text file with Exif\u0000\u0000 and http://ns.adobe.com/xap/1.0/\u0000 GPSLatitude=\"13,45N\""),
            jpeg(),
            // The place's list beyond the end, at the header, longer than the block; a segment that claims more than the file has.
            jpeg(segment(0xe1, join(head, exif(order, gpsAt = 100_000)))),
            jpeg(segment(0xe1, join(head, exif(order, gpsAt = 0)))),
            jpeg(segment(0xe1, join(head, exif(order, entries = 0xffff)))),
            whole.copyOf(60),
            // The last part claims more than the file has.
            png(part("eXIf", exif(order))).copyOf(100),
            join(png().copyOf(33), byteArrayOf(-1, -1, -1, -1), text("eXIf"), exif(order)),
            join(text("RIFF"), ByteArray(4), text("WEBPEXIF"), byteArrayOf(-1, -1, -1, -1), exif(order)),
            join(box("ftyp", ByteArray(8)), ByteBuffer.allocate(16).putInt(1).put(text("moov")).putLong(Long.MAX_VALUE).array()),
        )
        for ((i, bytes) in same.withIndex()) assertArrayEquals("$i", bytes, removed(bytes, gone = false))
        // A latitude beyond the end: the list goes, nothing else is touched.
        val far = exif(order, latitudeAt = Int.MAX_VALUE)
        assertArrayEquals(
            jpeg(segment(0xe1, join(head, far.copyOf().also { it.fill(0, 38, 64) }))),
            removed(jpeg(segment(0xe1, join(head, far))), gone = true),
        )
    }

    @Test
    fun noFileMakesItFail() {
        val video = join(box("ftyp", ByteArray(8)), box("moov", box("udta", box("\u00a9xyz", ByteArray(20)), box("loci", ByteArray(20)))))
        val photo = jpeg(segment(0xe1, join(text("Exif\u0000\u0000"), exif(ByteOrder.BIG_ENDIAN))))
        val drawn = png(part("eXIf", exif(ByteOrder.BIG_ENDIAN)), part("tEXt", text("exif:GPSLatitude\u000013/1")))
        val webp = join(text("RIFF"), ByteArray(4), text("WEBPEXIF"), byteArrayOf(108, 0, 0, 0), exif(ByteOrder.LITTLE_ENDIAN), text("XMP "), byteArrayOf(20, 0, 0, 0), text("GPSLatitude=\"13,45N\""))
        val all = listOf(photo, video, drawn, webp)
        val random = Random(1)
        repeat(6_000) { n ->
            val bytes = all[n % all.size].copyOf()
            repeat(1 + n % 4) { bytes[random.nextInt(bytes.size)] = random.nextInt().toByte() }
            val f = File(root, "photo").apply { writeBytes(bytes) }
            PhotoPlace.remove(f)
            assertEquals(bytes.size.toLong(), f.length())
        }
    }

    /** A photo that was picked goes without its place, a file that was chosen as it is. */
    @Test
    fun aPhotoIsStagedWithoutItsPlace() {
        val photo = jpeg(segment(0xe1, join(text("Exif\u0000\u0000"), exif(ByteOrder.BIG_ENDIAN))))
        fun staged(file: Boolean): ByteArray = Staging.stage(
            root,
            object : PickedItem {
                override fun describe() = PickedMeta("a.jpg", "image/jpeg", null)

                override fun open(): InputStream = photo.inputStream()

                override val asIs get() = file
            },
            null,
            { null },
            { true },
        ).file.readBytes()
        assertArrayEquals(photo, staged(file = true))
        assertTrue(!photo.contentEquals(staged(file = false)))
        assertFalse(PhotoPlace.remove(File(root, "sent").apply { writeBytes(staged(file = false)) }))
    }
}
