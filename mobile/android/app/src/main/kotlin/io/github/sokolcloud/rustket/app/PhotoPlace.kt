package io.github.sokolcloud.rustket.app

import java.io.EOFException
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.util.zip.CRC32

/**
 * Takes the place where it was taken out of the copy of a photo or video before it is sent, as Android's own photo picker does
 * since Android 10: the older ones and the camera leave it in. Written over in place: the size, the picture and every
 * other word of the camera stay. JPEG with what stands behind its end (a second picture, the film of a moving one), HEIC,
 * AVIF, PNG and WebP: Exif and XMP. GIF: XMP. MP4 and MOV: `©xyz`, `loci` and Apple's word of it. The file is told by its first
 * bytes; any other one, and whatever is not as its format says, stays as it is.
 */
object PhotoPlace {
    /** A film has a few dozen; past these nothing is looked at. */
    private const val MAX_BOXES = 10_000

    /** The most blocks of a photo looked at. */
    private const val MAX_BLOCKS = 64

    /** The most of a block that is read: a segment of a JPEG is no longer. */
    private const val BLOCK = 65_533

    /** The most parts of a PNG or WebP that are looked at: a big PNG has one for every 8 KiB. */
    private const val MAX_PARTS = 200_000

    /** The words of a PNG, WebP or GIF that are read; a longer part goes whole. */
    private const val MAX_WORDS = 1024 * 1024

    private const val GPS_IFD = 0x8825
    private const val MAX_IFDS = 4
    private val EXIF = "Exif\u0000\u0000".toByteArray(Charsets.ISO_8859_1)
    private val XMP = "http://ns.adobe.com/xap/1.0/\u0000".toByteArray(Charsets.ISO_8859_1)
    /** XMP without that name before it, as a HEIC has it. */
    private val WORDS = "<x:xmpmeta".toByteArray(Charsets.ISO_8859_1)
    private const val WORDS_END = "</x:xmpmeta>"
    private val FILM = "ftyp".toByteArray(Charsets.ISO_8859_1)
    private val GIF_XMP = "XMP DataXMP".toByteArray(Charsets.ISO_8859_1)
    private val PNG = "\u0089PNG\r\n\u001a\n".toByteArray(Charsets.ISO_8859_1)
    private const val PNG_XMP = "XML:com.adobe.xmp"

    /** A part that no reader knows and every one passes over. */
    private val NOTHING = "noNe".toByteArray(Charsets.ISO_8859_1)
    private val XMP_PLACE = Regex("""GPS[A-Za-z]{1,40}(?:\s{0,8}=\s{0,8}(?:"([^"]{0,64})"|'([^']{0,64})')|>([^<]{0,64})<)""")

    /** Latitude, longitude, maybe the height and its system (ISO 6709), as Apple's `location.ISO6709` holds them. */
    private val WORD = Regex("""[+-]\d{2}(?:\.\d{1,12})?[+-]\d{3}(?:\.\d{1,12})?(?:[+-]\d{1,6}(?:\.\d{1,12})?)?(?:CRS\w{1,16})?/""")

    private const val FTYP = 0x66747970
    private const val MOOV = 0x6d6f6f76
    private const val META = 0x6d657461
    private const val UDTA = 0x75647461
    private const val XYZ = 0xa978797a.toInt()
    private const val LOCI = 0x6c6f6369
    private const val FREE = 0x66726565
    private val PICTURES = setOf("heic", "heix", "heim", "heis", "mif1", "msf1", "avif", "avis")

    /** Whether [file] had a place, which is gone now. Off the main thread. */
    @Throws(IOException::class)
    fun remove(file: File): Boolean = RandomAccessFile(file, "rw").use { f ->
        val size = f.length()
        if (size < 12) return false
        val head = ByteArray(12).also(f::readFully)
        when {
            head[0] == 0xff.toByte() && head[1] == 0xd8.toByte() -> photo(f, size)
            PNG.indices.all { head[it] == PNG[it] } -> png(f, size)
            head.word(0) == "RIFF" && head.word(8) == "WEBP" -> webp(f, size)
            head.word(0) == "GIF8" -> gif(f, size)
            head.int(4) != FTYP -> false
            head.word(8) in PICTURES -> photo(f, size)
            else -> film(f, 0, size)
        }
    }

    // Photos

    /** Every block of words in the photo, wherever it stands: by its first bytes, which no compressed picture has by chance. */
    private fun photo(f: RandomAccessFile, size: Long): Boolean {
        var gone = false
        for ((at, kind) in blocks(f, size)) {
            if (kind === FILM) {
                if (at >= 4 && film(f, at - 4, size)) gone = true
                continue
            }
            // Never past the segment of a JPEG: behind it the picture begins.
            val body = ByteArray(minOf(size - at, segment(f, at) ?: BLOCK.toLong()).toInt())
            f.seek(at)
            f.readFully(body)
            if (if (kind === EXIF) exif(body) else xmp(body)) {
                f.seek(at)
                f.write(body)
                gone = true
            }
        }
        return gone
    }

    /** How long the segment is whose words begin [at]; null outside a JPEG's. */
    private fun segment(f: RandomAccessFile, at: Long): Long? {
        if (at < 4) return null
        f.seek(at - 4)
        return if (f.readUnsignedShort() == 0xffe1) maxOf(f.readUnsignedShort() - 2L, 0) else null
    }

    /** Every part of a PNG, those behind its pixels too; the sum over a changed one is made again. */
    private fun png(f: RandomAccessFile, size: Long): Boolean {
        var gone = false
        var at = PNG.size.toLong()
        val head = ByteArray(8)
        repeat(MAX_PARTS) {
            if (at + 12 > size) return gone
            f.seek(at)
            f.readFully(head)
            val length = head.int(0).toLong() and 0xffffffffL
            if (at + 12 + length > size) return gone
            val changed = when (val type = head.word(4)) {
                "eXIf" -> part(f, at + 8, length, ::bareExif)
                "iTXt", "tEXt", "zTXt" -> part(f, at + 8, length) { pngWords(type, it) }
                else -> Part.SAME
            }
            if (changed != Part.SAME) {
                if (changed == Part.GOES) empty(f, at + 4, at + 8, length)
                sum(f, at + 4, length + 4)
                gone = true
            }
            at += 12 + length
        }
        return gone
    }

    /** A word of a PNG: XMP; what ImageMagick keeps there of a photo it made the PNG of (Exif as a row of digits, one word for each entry). */
    private fun pngWords(type: String, body: ByteArray): Part {
        val end = body.indexOf(0)
        if (end !in 1..79) return Part.SAME
        val key = body.copyOf(end).toString(Charsets.ISO_8859_1)
        return when {
            key.startsWith("Raw profile type ") && key.substringAfterLast(' ').lowercase() in setOf("exif", "app1", "xmp") -> Part.GOES
            "GPS" in key -> Part.GOES
            key != PNG_XMP -> Part.SAME
            // Packed words are not unpacked for it.
            type == "zTXt" || type == "iTXt" && body.getOrNull(end + 1) != 0.toByte() -> Part.GOES
            else -> if (xmp(body)) Part.CHANGED else Part.SAME
        }
    }

    private fun webp(f: RandomAccessFile, size: Long): Boolean {
        var gone = false
        var at = 12L
        val head = ByteArray(8)
        repeat(MAX_PARTS) {
            if (at + 8 > size) return gone
            f.seek(at)
            f.readFully(head)
            val length = Integer.reverseBytes(head.int(4)).toLong() and 0xffffffffL
            if (at + 8 + length > size) return gone
            val changed = when (head.word(0)) {
                "EXIF" -> part(f, at + 8, length, ::bareExif)
                "XMP " -> part(f, at + 8, length) { if (xmp(it)) Part.CHANGED else Part.SAME }
                else -> Part.SAME
            }
            if (changed == Part.GOES) empty(f, at, at + 8, length)
            if (changed != Part.SAME) gone = true
            at += 8 + length + length % 2
        }
        return gone
    }

    /** Its words stand in it as they are, no byte of them 0: blanks keep the way of a reader through them. */
    private fun gif(f: RandomAccessFile, size: Long): Boolean {
        var gone = false
        for ((at, _) in blocks(f, size, listOf(GIF_XMP))) {
            val changed = part(f, at, minOf(size - at, MAX_WORDS.toLong())) { if (xmp(it)) Part.CHANGED else Part.SAME }
            if (changed != Part.SAME) gone = true
        }
        return gone
    }

    private enum class Part { SAME, CHANGED, GOES }

    /** What [change] makes of the [length] bytes [at], written back; a part too long to be read goes. */
    private fun part(f: RandomAccessFile, at: Long, length: Long, change: (ByteArray) -> Part): Part {
        if (length > MAX_WORDS) return Part.GOES
        val body = ByteArray(length.toInt())
        f.seek(at)
        f.readFully(body)
        return change(body).also {
            if (it != Part.CHANGED) return@also
            f.seek(at)
            f.write(body)
        }
    }

    /** The part whose type stands at [type] is none any more, its [length] bytes [at] are 0. */
    private fun empty(f: RandomAccessFile, type: Long, at: Long, length: Long) {
        f.seek(type)
        f.write(NOTHING)
        f.seek(at)
        val zeros = ByteArray(minOf(length, 64L * 1024).toInt())
        var left = length
        while (left > 0) {
            val n = minOf(left, zeros.size.toLong()).toInt()
            f.write(zeros, 0, n)
            left -= n
        }
    }

    /** Writes the sum over the [length] bytes from [at] behind them. */
    private fun sum(f: RandomAccessFile, at: Long, length: Long) {
        val crc = CRC32()
        val buf = ByteArray(minOf(length, 64L * 1024).toInt())
        f.seek(at)
        var left = length
        while (left > 0) {
            val n = minOf(left, buf.size.toLong()).toInt()
            f.readFully(buf, 0, n)
            crc.update(buf, 0, n)
            left -= n
        }
        f.writeInt(crc.value.toInt())
    }

    /** Exif without its name before it, as a PNG and a WebP have it; some write the name all the same. */
    private fun bareExif(body: ByteArray): Part {
        if (EXIF.size <= body.size && EXIF.indices.all { body[it] == EXIF[it] }) return if (exif(body)) Part.CHANGED else Part.SAME
        val named = EXIF + body
        if (!exif(named)) return Part.SAME
        named.copyInto(body, 0, EXIF.size)
        return Part.CHANGED
    }

    /** Where the blocks begin, and what they are. */
    private fun blocks(f: RandomAccessFile, size: Long, kinds: List<ByteArray> = listOf(EXIF, XMP, WORDS, FILM)): List<Pair<Long, ByteArray>> {
        val firsts = ByteArray(kinds.size) { kinds[it][0] }
        val over = kinds.maxOf { it.size } - 1
        val found = ArrayList<Pair<Long, ByteArray>>()
        val buf = ByteArray(256 * 1024)
        var at = 0L
        var kept = 0
        f.seek(0)
        while (at + kept < size) {
            val n = f.read(buf, kept, buf.size - kept)
            if (n < 0) break
            val end = kept + n
            val last = at + end >= size
            // One that is cut here is found with the next bytes.
            val stop = if (last) end else maxOf(end - over, 0)
            for (i in 0 until stop) {
                val b = buf[i]
                if (b !in firsts) continue
                val kind = kinds.firstOrNull { k -> i + k.size <= end && k.indices.all { buf[i + it] == k[it] } } ?: continue
                found += at + i to kind
                if (found.size == MAX_BLOCKS) return found
            }
            buf.copyInto(buf, 0, stop, end)
            at += stop
            kept = end - stop
        }
        return found
    }

    /** The numbers of a TIFF block, which begins [at] in [b]; -1 where it has none. */
    private class Tiff(val b: ByteArray, val at: Int) {
        private val little = b[at] == 'I'.code.toByte()
        val size = b.size - at

        fun short(o: Long): Int {
            if (o < 0 || o + 2 > size) return -1
            val x = b[at + o.toInt()].toInt() and 0xff
            val y = b[at + o.toInt() + 1].toInt() and 0xff
            return if (little) y shl 8 or x else x shl 8 or y
        }

        fun int(o: Long): Long {
            val x = short(o)
            val y = short(o + 2)
            if (x < 0 || y < 0) return -1
            return if (little) y.toLong() shl 16 or x.toLong() else x.toLong() shl 16 or y.toLong()
        }

        fun clear(o: Long, length: Long) {
            if (o >= 0 && length >= 0 && o + length <= size) b.fill(0, at + o.toInt(), at + (o + length).toInt())
        }
    }

    private fun exif(body: ByteArray): Boolean {
        if (body.size < EXIF.size + 8) return false
        val t = Tiff(body, EXIF.size)
        if (t.short(2) != 42) return false
        var gone = false
        var ifd = t.int(4)
        repeat(MAX_IFDS) {
            val count = t.short(ifd)
            if (ifd <= 0 || count <= 0) return gone
            for (i in 0 until count) {
                val entry = ifd + 2 + 12L * i
                if (t.short(entry) == GPS_IFD && place(t, t.int(entry + 8))) gone = true
            }
            ifd = t.int(ifd + 2 + 12L * count)
        }
        return gone
    }

    /** Empties the list of the place's entries at [ifd], with the values that stand elsewhere. */
    private fun place(t: Tiff, ifd: Long): Boolean {
        val count = t.short(ifd)
        // The header is no list.
        if (ifd < 8 || count <= 0 || ifd + 2 + 12L * count > t.size) return false
        for (i in 0 until count) {
            val entry = ifd + 2 + 12L * i
            val length = width(t.short(entry + 2)) * t.int(entry + 4)
            val value = t.int(entry + 8)
            if (length > 4 && value >= 8) t.clear(value, length)
        }
        t.clear(ifd, 2 + 12L * count)
        return true
    }

    /** The bytes of one value of Exif's type [type]. */
    private fun width(type: Int): Long = when (type) {
        3, 8 -> 2
        4, 9, 11 -> 4
        5, 10, 12 -> 8
        else -> 1
    }

    private fun xmp(body: ByteArray): Boolean {
        var gone = false
        // One byte is one character here: the places are the bytes'.
        for (m in XMP_PLACE.findAll(String(body, Charsets.ISO_8859_1).substringBefore(WORDS_END))) {
            val value = m.groups.drop(1).firstNotNullOfOrNull { it } ?: continue
            if (value.value.isNotBlank() && body.blank(value.range)) gone = true
        }
        return gone
    }

    private fun ByteArray.blank(range: IntRange): Boolean {
        fill(' '.code.toByte(), range.first, range.last + 1)
        return true
    }

    // Films

    private fun ByteArray.word(at: Int): String = String(this, at, 4, Charsets.ISO_8859_1)

    private fun ByteArray.int(at: Int): Int = (0 until 4).fold(0) { n, i -> n shl 8 or (this[at + i].toInt() and 0xff) }

    /** Between [from] and [to]: what the film says of itself, never its pictures. */
    private fun film(f: RandomAccessFile, from: Long, to: Long): Boolean {
        var gone = false
        each(f, from, to) { kind, _, at, end ->
            if (kind != MOOV) return@each
            each(f, at, end) { inner, _, a, e ->
                if (inner == UDTA && places(f, a, e) || inner == META && word(f, a, e)) gone = true
            }
        }
        return gone
    }

    /** Apple's list of words: the keys, then their values; the place's is known by its form. */
    private fun word(f: RandomAccessFile, from: Long, to: Long): Boolean {
        if (to - from > BLOCK) return false
        val body = ByteArray((to - from).toInt())
        f.seek(from)
        f.readFully(body)
        val found = WORD.findAll(String(body, Charsets.ISO_8859_1)).toList()
        for (m in found) body.blank(m.range)
        if (found.isEmpty()) return false
        f.seek(from)
        f.write(body)
        return true
    }

    private fun places(f: RandomAccessFile, from: Long, to: Long): Boolean {
        var gone = false
        each(f, from, to) { kind, start, at, end ->
            // A sentence at most; a box that claims more is none.
            if ((kind == XYZ || kind == LOCI) && end - at <= 4_096) {
                f.seek(at)
                f.write(ByteArray((end - at).toInt()))
                f.seek(start + 4)
                f.writeInt(FREE)
                gone = true
            }
        }
        return gone
    }

    /** The boxes between [from] and [to]: their type, where each starts and where what it holds begins and ends. */
    private fun each(f: RandomAccessFile, from: Long, to: Long, box: (Int, Long, Long, Long) -> Unit) {
        var at = from
        repeat(MAX_BOXES) {
            if (at + 8 > to) return
            f.seek(at)
            try {
                var size = f.readInt().toLong() and 0xffffffffL
                val type = f.readInt()
                var head = 8
                if (size == 1L) {
                    size = f.readLong()
                    head = 16
                }
                val end = if (size == 0L) to else at + size
                if (end < at + head || end > to) return
                box(type, at, at + head, end)
                at = end
            } catch (_: EOFException) {
                return
            }
        }
    }
}
