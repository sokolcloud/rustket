package io.github.sokolcloud.rustket.decoder

/** A file's bytes, read where they are asked for. */
internal interface FileView {
    val size: Long

    /** The byte at [at], 0 to 255; -1 where there is none. */
    fun at(at: Long): Int

    companion object {
        fun of(bytes: ByteArray) = object : FileView {
            override val size = bytes.size.toLong()

            override fun at(at: Long): Int = if (at in 0 until size) bytes[at.toInt()].toInt() and 0xFF else -1
        }
    }
}

/**
 * How a JPEG, PNG or WebP says its stored pixels are to be turned: the one entry for it in the first
 * directory of its first EXIF block, and nothing else of the block. Reading only goes forward, over no
 * more than the bytes there are, whatever a length claims; what is broken says nothing.
 */
internal object ExifTurn {
    const val UPRIGHT = 1

    private const val ORIENTATION = 0x0112L
    private const val SHORT = 3L

    /** The entry's value, 1 to 8; [UPRIGHT] for a file without one that can be read. */
    fun of(file: FileView): Int = file.run {
        when {
            says(0, "\u00FF\u00D8") -> jpeg()
            says(0, "\u0089PNG\r\n\u001A\n") -> png()
            says(0, "RIFF") && says(8, "WEBP") -> webp()
            else -> null
        }
    } ?: UPRIGHT

    /** The segments before the first scan. */
    private fun FileView.jpeg(): Int? {
        var at = 2L
        while (at(at) == 0xFF) {
            val marker = at(at + 1)
            when (marker) {
                // A fill byte.
                0xFF -> at += 1
                // These have no length.
                0x01, in 0xD0..0xD7 -> at += 2
                // The end, a scan, or nothing that stands here.
                -1, 0x00, 0xD8, 0xD9, 0xDA -> return null
                else -> {
                    val length = number(at + 2, 2)
                    if (length < 2 || length > size - at - 2) return null
                    if (marker == 0xE1 && length >= 8 && says(at + 4, EXIF)) return directory(at + 10, length - 8)
                    at += 2 + length
                }
            }
        }
        return null
    }

    /** The chunks before the pixels. */
    private fun FileView.png(): Int? {
        var at = 8L
        while (at + 12 <= size) {
            val length = number(at, 4)
            if (length < 0 || length > size - at - 12 || says(at + 4, "IDAT")) return null
            if (says(at + 4, "eXIf")) return directory(at + 8, length)
            at += 12 + length
        }
        return null
    }

    /** The chunks of the whole file: the block stands behind the pixels. */
    private fun FileView.webp(): Int? {
        val end = minOf(size, 8 + number(4, 4, little = true))
        var at = 12L
        while (at + 8 <= end) {
            val exif = says(at, "EXIF")
            val length = number(at + 4, 4, little = true)
            if (length < 0 || length > end - at - 8) return null
            if (exif) {
                // Some write a JPEG's mark before it.
                val mark = if (length >= EXIF.length && says(at + 8, EXIF)) EXIF.length else 0
                return directory(at + 8 + mark, length - mark)
            }
            at += 8 + length + length % 2
        }
        return null
    }

    /** The entry in the first directory of the block of [length] bytes at [start]. */
    private fun FileView.directory(start: Long, length: Long): Int? {
        if (length < 8) return null
        val little = when {
            says(start, "II") -> true
            says(start, "MM") -> false
            else -> return null
        }
        if (number(start + 2, 2, little) != 42L) return null
        val first = number(start + 4, 4, little)
        if (first < 8 || first + 2 > length) return null
        val count = number(start + first, 2, little)
        for (i in 0 until count) {
            val entry = first + 2 + 12 * i
            if (entry + 12 > length) return null
            val at = start + entry
            if (number(at, 2, little) != ORIENTATION) continue
            if (number(at + 2, 2, little) != SHORT || number(at + 4, 4, little) != 1L) return null
            return number(at + 8, 2, little).toInt().takeIf { it in 1..8 }
        }
        return null
    }

    /** The number in [n] bytes at [at]; -1 where they are not all there. */
    private fun FileView.number(at: Long, n: Int, little: Boolean = false): Long {
        var value = 0L
        for (i in 0 until n) {
            val byte = at(at + i)
            if (byte < 0) return -1
            value = value or (byte.toLong() shl 8 * if (little) i else n - 1 - i)
        }
        return value
    }

    private fun FileView.says(at: Long, word: String): Boolean = word.indices.all { at(at + it) == word[it].code }

    private const val EXIF = "Exif\u0000\u0000"
}
