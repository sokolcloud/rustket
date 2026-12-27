package io.github.sokolcloud.rustket.decoder

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What the app takes from the picture process, before anything is made of it. */
class WireTest {
    private val fit = Wire.Plan(1, Wire.FIT, 300, small = false)
    private val small = Wire.Plan(1, Wire.FIT, 300, small = true)
    private val cover = Wire.Plan(1, Wire.COVER, 120, small = false)

    private val view = Wire.Plan(1, Wire.VIEW, 300, small = false)

    private fun reply(vararg ints: Int) = ints

    @Test
    fun anHonestAnswerIsTaken() {
        assertEquals(Wire.Answer.Said(Wire.Shape(300, 200, small = false, opaque = true)), Wire.picture(reply(1, 300, 200, 1, 1), fit))
        assertEquals(Wire.Answer.Said(Wire.Shape(1, 300, small = true, opaque = true)), Wire.picture(reply(1, 1, 300, 2, 1), small))
        assertEquals(Wire.Answer.Said(Wire.Shape(120, 120, small = false, opaque = false)), Wire.picture(reply(1, 120, 120, 1, 0), cover))
        assertEquals(Wire.Answer.Said(Wire.Shape(300, 200, small = false, opaque = true)), Wire.picture(reply(1, 300, 200, 1, 1), view))
        assertEquals(Wire.Answer.Said(Wire.Shape(300, 200, small = false, opaque = true, p3 = true)), Wire.picture(reply(1, 300, 200, 3, 1), view))
        assertEquals(Wire.Answer.Cannot, Wire.picture(reply(2), fit))
        assertEquals(Wire.Answer.Said(Wire.Size(9000, 7000)), Wire.open(reply(1, 9000, 7000)))
        assertEquals(Wire.Answer.Cannot, Wire.open(reply(2)))
        assertEquals(77, Wire.hello(reply(Wire.VERSION, 77)))
    }

    @Test
    fun anyOtherAnswerIsALie() {
        for (bad in listOf(
            // Too short, too long, an unknown status.
            reply(), reply(1), reply(1, 300, 200, 1), reply(1, 300, 200, 1, 1, 0), reply(2, 0), reply(0), reply(3, 300, 200, 1, 1),
            // A side of nothing, below it, over the side asked, a product over an Int.
            reply(1, 0, 200, 1, 1), reply(1, 300, 0, 1, 1), reply(1, -1, 200, 1, 1), reply(1, 300, Int.MIN_VALUE, 1, 1),
            reply(1, 301, 200, 1, 1), reply(1, 300, 301, 1, 1), reply(1, 65_536, 65_536, 1, 1), reply(1, Int.MAX_VALUE, Int.MAX_VALUE, 1, 1),
            // An unknown config or word for opaque; half the bytes where they were not allowed.
            reply(1, 300, 200, 0, 1), reply(1, 300, 200, 3, 1), reply(1, 300, 200, 1, 2), reply(1, 300, 200, 1, -1), reply(1, 300, 200, 2, 1),
        )) assertEquals(bad.toList().toString(), Wire.Answer.Lie, Wire.picture(bad, fit))
        // Display P3 is the viewer's alone, and it takes no other word either.
        assertEquals(Wire.Answer.Lie, Wire.picture(reply(1, 120, 120, 3, 1), cover))
        assertEquals(Wire.Answer.Lie, Wire.picture(reply(1, 300, 200, 3, 1), small))
        for (config in listOf(0, 2, 4)) assertEquals(Wire.Answer.Lie, Wire.picture(reply(1, 300, 200, config, 1), view))
        // An avatar is a square.
        assertEquals(Wire.Answer.Lie, Wire.picture(reply(1, 120, 60, 1, 1), cover))
        // A row longer than the buffer.
        assertEquals(Wire.Answer.Lie, Wire.picture(reply(1, 1_000_000, 1, 1, 1), Wire.Plan(1, Wire.FIT, 1_000_000, small = false)))
        for (bad in listOf(reply(), reply(1), reply(1, 5), reply(1, 0, 5), reply(1, 5, -5), reply(1, 5, 5, 5), reply(4, 5, 5), reply(2, 5, 5))) {
            assertEquals(bad.toList().toString(), Wire.Answer.Lie, Wire.open(bad))
        }
        for (bad in listOf(reply(), reply(Wire.VERSION), reply(Wire.VERSION + 1, 7), reply(Wire.VERSION, 0), reply(Wire.VERSION, 7, 7))) {
            assertNull(Wire.hello(bad))
        }
    }

    @Test
    fun aPicturesTimeGrowsWithItsSize() {
        for (rule in listOf(Wire.FIT, Wire.COVER, Wire.VIEW)) {
            assertEquals(3_000L, Wire.decodeMs(100, 100, rule))
            assertEquals(5_000L, Wire.decodeMs(4_000, 3_000, rule))
            assertEquals(if (rule == Wire.VIEW) 30_000L else 10_000L, Wire.decodeMs(Int.MAX_VALUE, Int.MAX_VALUE, rule))
        }
    }

    @Test
    fun aMovingPicturesAnswersAreChecked() {
        assertEquals(Wire.Answer.Said(Unit), Wire.playing(intArrayOf(Wire.OK)))
        assertEquals(Wire.Answer.Cannot, Wire.playing(intArrayOf(Wire.CANNOT)))
        for (lie in listOf(intArrayOf(), intArrayOf(0), intArrayOf(Wire.OK, 1), intArrayOf(Wire.CANNOT, 0))) assertEquals(Wire.Answer.Lie, Wire.playing(lie))
        assertEquals(Wire.Answer.Said(Wire.Frame(70, last = false)), Wire.frame(intArrayOf(Wire.OK, 70, 0)))
        assertEquals(Wire.Answer.Said(Wire.Frame(0, last = true)), Wire.frame(intArrayOf(Wire.OK, 0, 1)))
        assertEquals(Wire.Answer.Cannot, Wire.frame(intArrayOf(Wire.CANNOT)))
        for (lie in listOf(intArrayOf(), intArrayOf(Wire.OK), intArrayOf(Wire.OK, 70), intArrayOf(Wire.OK, -1, 0), intArrayOf(Wire.OK, 70, 2), intArrayOf(Wire.OK, 70, 0, 0), intArrayOf(3, 70, 0))) {
            assertEquals(lie.toList().toString(), Wire.Answer.Lie, Wire.frame(lie))
        }
    }

    @Test
    fun aMovingPictureIsPlayedAt1280AtMost() {
        fun played(w: Int, h: Int) = Wire.played(Wire.Size(w, h), Wire.PLAYED).let { it.width to it.height }
        assertEquals(1280 to 720, played(1920, 1080))
        assertEquals(720 to 1280, played(1080, 1920))
        // Not halved for a little too much, never made larger.
        assertEquals(1280 to 1280, played(1300, 1300))
        assertEquals(1280 to 40, played(1280, 40))
        assertEquals(1 to 1, played(1, 1))
        assertEquals(1280 to 1, played(65_535, 1))
        assertEquals(1280 to 1280, played(Int.MAX_VALUE, Int.MAX_VALUE))
    }

    @Test
    fun heicAndAvifNeverGoToThePictureProcess() {
        for (brand in listOf("heic", "mif1", "msf1", "hevc", "avif", "avis")) assertTrue(brand, Wire.isHeif(box(brand)))
        // By any of its brands, as the platform.
        assertTrue(Wire.isHeif(box("heix", "mif1", "heic")))
        assertTrue(Wire.isHeif(box("MiHB", "MiHE", "MiPr", "heic")))
        assertTrue("the last brand the platform reads", Wire.isHeif(box("miaf", "miaf", "MA1A", "miaf", "avif")))
        assertFalse(Wire.isHeif(box("heic").copyOf(15)))
        assertFalse(Wire.isHeif(ByteArray(7)))
        assertFalse(Wire.isHeif(ByteArray(0)))
    }

    /** A first box as a HEIF has it, then [ByteArray]s of anything. */
    private fun box(brand: String, vararg others: String) =
        byteArrayOf(0, 0, 0, (16 + 4 * others.size).toByte()) + "ftyp$brand".toByteArray() + ByteArray(4) + others.joinToString("").toByteArray() + ByteArray(20)

    /** Which process decodes a file is not its sender's to say: the platform goes by the first bytes, and asks for a HEIF last. */
    @Test
    fun noOtherFormatPassesForAHeif() {
        val rest = "ftypheic".toByteArray() + ByteArray(4) + "mif1heic".toByteArray() + ByteArray(20)
        fun head(vararg four: Int) = ByteArray(4) { four[it].toByte() } + rest
        for ((name, file) in listOf(
            "a JPEG whose first segment is so long" to head(0xFF, 0xD8, 0xFF, 0xFE),
            "a BMP of such a size" to head('B'.code, 'M'.code, 0, 0),
            "a WebP of such a size" to head('R'.code, 'I'.code, 'F'.code, 'F'.code),
            "a GIF" to head('G'.code, 'I'.code, 'F'.code, '8'.code),
            "an icon" to head(0, 0, 1, 0),
            "a cursor" to head(0, 0, 2, 0),
            "a WBMP" to head(0, 0, 24, 24),
            "a raw photo by its byte order" to head('I'.code, 'I'.code, 42, 0),
            // Without the other brands the platform's decoder for raw photos opens the JPEG inside;
            // such a file is refused with them too.
            "a raw photo in the same box" to box("crx ", "mif1", "heic"),
            "a film" to box("isom", "mp42"),
            "a brand where the version stands" to byteArrayOf(0, 0, 0, 16) + "ftypisomheic".toByteArray() + ByteArray(20),
            "a brand behind the box" to byteArrayOf(0, 0, 0, 16) + "ftypisom".toByteArray() + ByteArray(4) + "heic".toByteArray() + ByteArray(20),
            "a brand further than the platform looks" to box("isom", "mp41", "mp42", "iso2", "iso3", "heic"),
            "a box shorter than its head" to byteArrayOf(0, 0, 0, 8) + rest,
        )) assertFalse(name, Wire.isHeif(file))
    }

    @Test
    fun aFileIsKnownByAllItsBytes() {
        val file = ByteArray(200_000) { it.toByte() }
        assertEquals(FileId.of(file), FileId.of(file.copyOf()))
        // The same length, head and tail.
        assertNotEquals(FileId.of(file), FileId.of(file.copyOf().also { it[100_000]++ }))
    }

    /** One file is one file, in memory (a message's) and on the disk (the viewer's). */
    @Test
    fun aFileOnTheDiskIsTheSameFile() {
        val disk = File.createTempFile("picture", null)
        try {
            for (bytes in listOf(ByteArray(200_000) { it.toByte() }, box("mif1", "heic"), ByteArray(7), ByteArray(0))) {
                disk.writeBytes(bytes)
                val here = PictureSource.Bytes(bytes)
                val there = PictureSource.OnDisk(disk)
                assertEquals(here.id(), there.id())
                assertEquals(here.head().toList(), there.head().toList())
                assertEquals(Wire.isHeif(bytes), Wire.isHeif(there.head()))
                assertEquals(here.held, there.held)
            }
        } finally {
            disk.delete()
        }
    }
}
