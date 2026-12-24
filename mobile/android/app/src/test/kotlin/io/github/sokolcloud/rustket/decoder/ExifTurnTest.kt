package io.github.sokolcloud.rustket.decoder

import java.io.ByteArrayOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The one entry that turns a photo, in the three formats that carry it: what is read, and how little. */
class ExifTurnTest {
    private fun number(value: Long, n: Int, little: Boolean = false) = ByteArray(n) { (value shr 8 * if (little) it else n - 1 - it).toByte() }

    private fun join(parts: List<ByteArray>) = ByteArrayOutputStream().also { out -> parts.forEach(out::write) }.toByteArray()

    private fun join(vararg parts: ByteArray) = join(parts.toList())

    private fun text(word: String) = word.toByteArray(Charsets.ISO_8859_1)

    private class Entry(val tag: Int, val value: Int, val type: Int = 3, val count: Long = 1)

    /** A block with one directory of [entries], which ends at once with the last one. */
    private fun exif(little: Boolean, vararg entries: Entry, count: Int = entries.size, first: Long = 8) = join(
        text(if (little) "II" else "MM"), number(42, 2, little), number(first, 4, little), number(count.toLong(), 2, little),
        join(entries.map { join(number(it.tag.toLong(), 2, little), number(it.type.toLong(), 2, little), number(it.count, 4, little), number(it.value.toLong(), 2, little), ByteArray(2)) }),
    )

    private fun turn(value: Int, little: Boolean = false) = exif(little, Entry(0x0112, value))

    private fun segment(marker: Int, body: ByteArray, says: Int = body.size + 2) = join(byteArrayOf(-1, marker.toByte()), number(says.toLong(), 2), body)

    private fun app1(exif: ByteArray, says: Int = exif.size + 8) = segment(0xE1, join(text("Exif\u0000\u0000"), exif), says)

    private val scan = join(segment(0xDA, ByteArray(10)), ByteArray(50))

    private fun jpeg(vararg segments: ByteArray) = join(text("\u00FF\u00D8"), segment(0xE0, text("JFIF\u0000")), *segments, scan)

    private fun pngChunk(name: String, body: ByteArray, says: Long = body.size.toLong()) = join(number(says, 4), text(name), body, ByteArray(4))

    private fun png(vararg chunks: ByteArray) =
        join(text("\u0089PNG\r\n\u001A\n"), pngChunk("IHDR", ByteArray(13)), *chunks, pngChunk("IDAT", ByteArray(50)), pngChunk("IEND", ByteArray(0)))

    private fun webpChunk(name: String, body: ByteArray, says: Long = body.size.toLong()) = join(text(name), number(says, 4, true), body, ByteArray(body.size % 2))

    private fun webp(vararg chunks: ByteArray): ByteArray {
        val body = join(text("WEBP"), webpChunk("VP8X", ByteArray(10)), webpChunk("VP8 ", ByteArray(51)), *chunks)
        return join(text("RIFF"), number(body.size.toLong(), 4, true), body)
    }

    private class Counted(private val bytes: ByteArray) : FileView {
        var steps = 0L

        override val size = bytes.size.toLong()

        override fun at(at: Long): Int {
            steps++
            return if (at in 0 until size) bytes[at.toInt()].toInt() and 0xFF else -1
        }
    }

    /** What [file] says, read in no more steps than a few for each of its bytes. */
    private fun read(file: ByteArray, what: String = ""): Int {
        val view = Counted(file)
        val said = ExifTurn.of(view)
        assertTrue("$what: ${view.steps} steps for ${file.size} bytes", view.steps <= 3L * file.size + 100)
        return said
    }

    /** [block] in each format that has a place for it. */
    private fun files(block: ByteArray) = mapOf(
        "JPEG" to jpeg(app1(block)),
        "PNG" to png(pngChunk("eXIf", block)),
        "WebP" to webp(webpChunk("EXIF", block)),
        "WebP with a JPEG's mark" to webp(webpChunk("EXIF", join(text("Exif\u0000\u0000"), block))),
    )

    private fun assertSays(expected: Int, block: ByteArray, what: String) {
        for ((format, file) in files(block)) assertEquals("$format, $what", expected, read(file, "$format, $what"))
    }

    @Test
    fun theEightValuesAreReadInBothByteOrders() {
        for (little in listOf(false, true)) for (value in 1..8) {
            assertSays(value, turn(value, little), "$value, little=$little")
            assertSays(value, exif(little, Entry(0x010F, 7), Entry(0x0100, 9_000, type = 4), Entry(0x0112, value), Entry(0x8769, 8)), "$value among others")
        }
    }

    @Test
    fun aFileCutAnywhereSaysTheTurnOrNothing() {
        for (little in listOf(false, true)) for ((format, file) in files(join(turn(6, little), ByteArray(4)))) {
            var said = false
            for (n in 0..file.size) {
                val value = read(file.copyOf(n), "$format cut at $n")
                assertTrue("$format cut at $n: $value", value == 6 || value == 1 && !said)
                said = value == 6
            }
            assertTrue(format, said)
        }
    }

    @Test
    fun aLengthThatIsNotTrueSaysNothing() {
        for (says in listOf(0, 1, 2, 7, 0xFFFF)) assertEquals("$says", 1, read(jpeg(app1(turn(6), says))))
        // Before the block: nothing behind it is taken for what it is not.
        for (says in listOf(0, 1, 0xFFFF)) assertEquals("$says", 1, read(jpeg(segment(0xE2, ByteArray(20), says), app1(turn(6)))))
        for (says in listOf(0L, 7L, 0x7FFF_FFFFL, 0xFFFF_FFFFL)) {
            assertEquals("$says", 1, read(png(pngChunk("eXIf", turn(6), says))))
            assertEquals("$says", 1, read(webp(webpChunk("EXIF", turn(6), says))))
        }
        for (says in listOf(0x7FFF_FFFFL, 0xFFFF_FFFFL)) {
            assertEquals("$says", 1, read(png(pngChunk("tEXt", ByteArray(20), says), pngChunk("eXIf", turn(6)))))
            assertEquals("$says", 1, read(webp(webpChunk("XMP ", ByteArray(20), says), webpChunk("EXIF", turn(6)))))
        }
        // The length of the whole WebP.
        val file = webp(webpChunk("EXIF", turn(6)))
        for ((says, expected) in listOf(0L to 1, 4L to 1, 0xFFFF_FFFFL to 6)) assertEquals("$says", expected, read(join(file.copyOf(4), number(says, 4, true), file.copyOfRange(8, file.size))))
        for (first in listOf(0L, 7L, 9L, 21L, 0x7FFF_FFFFL, 0xFFFF_FFFFL)) assertSays(1, exif(false, Entry(0x0112, 6), first = first), "a directory at $first")
        assertSays(6, exif(false, Entry(0x0112, 6), count = 0xFFFF), "more entries than there are")
        assertSays(1, exif(false, Entry(0x010F, 6), count = 0xFFFF), "more entries than there are, none of them the turn")
        assertSays(1, exif(false, Entry(0x0112, 6), count = 0), "no entries")
        for (n in 0 until turn(6).size) assertSays(1, turn(6).copyOf(n), "a block of $n bytes")
    }

    @Test
    fun onlyAValueOfItsKindCounts() {
        for (value in listOf(0, 9, 255, 256, 0x0600, 65_535)) for (little in listOf(false, true)) assertSays(1, turn(value, little), "$value")
        for (type in listOf(0, 1, 2, 4, 8, 65_535)) assertSays(1, exif(false, Entry(0x0112, 6, type = type)), "type $type")
        for (count in listOf(0L, 2L, 0xFFFF_FFFFL)) assertSays(1, exif(false, Entry(0x0112, 6, count = count)), "count $count")
        assertSays(1, join(text("IM"), turn(6).drop(2).toByteArray()), "no byte order")
        assertSays(1, join(text("MM"), number(43, 2), turn(6).drop(4).toByteArray()), "another number")
        for (head in listOf("GIF89a", "BM", "", "\u0000\u0000\u0000\u0018ftypheic")) assertEquals(head, 1, read(join(text(head), app1(turn(6)))))
    }

    @Test
    fun theFirstOfSeveralCounts() {
        assertSays(6, exif(false, Entry(0x0112, 6), Entry(0x0112, 8)), "two entries")
        assertSays(1, exif(false, Entry(0x0112, 9), Entry(0x0112, 8)), "two entries, the first no turn")
        assertEquals(6, read(jpeg(app1(turn(6)), app1(turn(8)))))
        assertEquals(1, read(jpeg(app1(exif(false)), app1(turn(8)))))
        assertEquals(6, read(png(pngChunk("eXIf", turn(6)), pngChunk("eXIf", turn(8)))))
        assertEquals(6, read(webp(webpChunk("EXIF", turn(6)), webpChunk("EXIF", turn(8)))))
        // An APP1 of another kind is not the block, fill bytes and markers without a length are no end.
        assertEquals(6, read(jpeg(segment(0xE1, text("http://ns.adobe.com/xap/1.0/\u0000")), byteArrayOf(-1, -1, -1), byteArrayOf(-1, 1, -1, 0xD0.toByte()), app1(turn(6)))))
    }

    /** The preview's own tag, in the second directory, says nothing of the picture. */
    @Test
    fun theThumbnailsTagDoesNotCount() {
        val first = exif(false, Entry(0x0100, 128))
        assertSays(1, join(first, number(first.size + 4L, 4), number(1, 2), turn(6).drop(10).toByteArray()), "in the second directory")
    }

    @Test
    fun whatStandsBehindThePixelsIsNotLookedFor() {
        assertEquals(1, read(join(jpeg(), app1(turn(6)))))
        assertEquals(1, read(join(text("\u00FF\u00D8\u00FF\u00D9"), app1(turn(6)))))
        assertEquals(1, read(png(pngChunk("IDAT", ByteArray(5)), pngChunk("eXIf", turn(6)))))
    }

    /** The work grows with the file, whatever it is made of, and ends with the first block. */
    @Test
    fun aMillionEmptyPiecesAreReadOnce() {
        val n = 1_000_000
        fun many(piece: ByteArray) = ByteArray(n * piece.size) { piece[it % piece.size] }
        for ((what, file) in listOf(
            "PNG chunks" to png(many(pngChunk("tEXt", ByteArray(0))), pngChunk("eXIf", turn(6))),
            "WebP chunks" to webp(many(webpChunk("XMP ", ByteArray(0))), webpChunk("EXIF", turn(6))),
            "JPEG segments" to jpeg(many(segment(0xE2, ByteArray(0))), app1(turn(6))),
            "markers" to jpeg(many(byteArrayOf(-1, 1)), app1(turn(6))),
            "fill bytes" to jpeg(many(byteArrayOf(-1)), app1(turn(6))),
        )) assertEquals(what, 6, read(file, what))
        // Of blocks full of directories only the first is read, and it once.
        val full = app1(exif(false, *Array(5_400) { Entry(0x8769, 8) }))
        val file = Counted(jpeg(*Array(16) { full }))
        assertEquals(1, ExifTurn.of(file))
        assertTrue("${file.steps}", file.steps < 2L * full.size)
    }
}
