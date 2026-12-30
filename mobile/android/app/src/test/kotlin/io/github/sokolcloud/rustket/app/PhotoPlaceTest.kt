package io.github.sokolcloud.rustket.app

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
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
        val random = Random(1)
        repeat(3_000) { n ->
            val bytes = (if (n % 2 == 0) photo else video).copyOf()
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
