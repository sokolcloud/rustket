package io.github.sokolcloud.rustket.app

/** How a block of the third-party notices follows the one before it. */
enum class NoticeJoint(val separator: String) {
    /** A new paragraph: a blank line (runs of blank lines count as one). */
    PARAGRAPH("\n\n"),

    /** The same paragraph, cut at a line end. */
    LINE("\n"),

    /** The same line, cut because it alone is longer than the limit. */
    NONE(""),
}

data class NoticeBlock(val text: String, val joint: NoticeJoint)

/**
 * The third-party notices (the asset THIRD-PARTY-NOTICES.txt, about half a megabyte) cut into
 * blocks a lazy list can show one by one: at blank lines, and a block longer than [MAX_BLOCK]
 * characters at line ends (a single longer line within the line).
 */
object NoticeBlocks {
    const val ASSET = "THIRD-PARTY-NOTICES.txt"
    const val MAX_BLOCK = 4_000

    fun split(text: String, max: Int = MAX_BLOCK): List<NoticeBlock> {
        require(max >= 2)
        val blocks = ArrayList<NoticeBlock>()
        val current = StringBuilder()
        var joint = NoticeJoint.PARAGRAPH
        var blank = false

        fun flush(next: NoticeJoint) {
            if (current.isNotEmpty()) {
                blocks += NoticeBlock(current.toString(), joint)
                current.setLength(0)
                joint = next
            }
        }

        for (line in text.lineSequence()) {
            if (line.isEmpty()) {
                blank = true
                continue
            }
            if (blank) {
                flush(NoticeJoint.PARAGRAPH)
                blank = false
            }
            val need = if (current.isEmpty()) line.length else current.length + 1 + line.length
            if (need > max) flush(NoticeJoint.LINE)
            var rest = line
            while (rest.length > max) {
                // Never between the two halves of a surrogate pair.
                var cut = max
                if (rest[cut - 1].isHighSurrogate()) cut--
                current.append(rest, 0, cut)
                flush(NoticeJoint.NONE)
                rest = rest.substring(cut)
            }
            if (current.isNotEmpty()) current.append('\n')
            current.append(rest)
        }
        flush(NoticeJoint.PARAGRAPH)
        return blocks
    }

    /** [blocks] joined again: the text with its runs of blank lines as one, no blank line at either end. */
    fun join(blocks: List<NoticeBlock>): String = buildString {
        blocks.forEachIndexed { i, block ->
            if (i > 0) append(block.joint.separator)
            append(block.text)
        }
    }
}
