package io.github.sokolcloud.rustket.app

/**
 * Rocket.Chat's picture of a user or room without one: a square of one colour with a letter,
 * served as a small SVG (it ignores `format=png`), which Android cannot decode. Drawn by the
 * app with the colours and the letter read from it.
 */
data class LetterAvatar(
    /** ARGB. */
    val background: Long,
    /** ARGB. */
    val foreground: Long,
    /** One to three characters. */
    val text: String,
)

object LetterAvatars {
    /** Larger than any letter avatar the server makes (about 400 bytes). */
    private const val MAX_BYTES = 2_048

    private val ELEMENT = Regex("""<\s*([A-Za-z][A-Za-z0-9:_-]*)""")
    private val RECT_FILL = Regex("""<rect\b[^>]*?\bfill\s*=\s*"(#[0-9A-Fa-f]{6})"""")
    private val TEXT = Regex("""<text\b([^>]*)>([^<]*)</text>""")
    private val FILL = Regex("""\bfill\s*=\s*"(#[0-9A-Fa-f]{6})"""")
    private val ALLOWED = setOf("svg", "rect", "text")

    /**
     * The letter avatar in [bytes], or null for anything else (a picture, another SVG): only a
     * small SVG of one `rect` and one `text` qualifies, and nothing in it is taken but two
     * `#rrggbb` colours and up to three characters that are letters or digits.
     */
    fun parse(bytes: ByteArray): LetterAvatar? {
        if (bytes.isEmpty() || bytes.size > MAX_BYTES) return null
        val s = bytes.toString(Charsets.UTF_8)
        if (!s.trimStart().startsWith("<svg")) return null
        val elements = ELEMENT.findAll(s).map { it.groupValues[1].lowercase() }.toList()
        if (elements.isEmpty() || elements.any { it !in ALLOWED } || elements.count { it == "rect" } != 1 ||
            elements.count { it == "text" } != 1
        ) {
            return null
        }
        val background = RECT_FILL.find(s)?.groupValues?.get(1) ?: return null
        val text = TEXT.find(s) ?: return null
        val foreground = FILL.find(text.groupValues[1])?.groupValues?.get(1) ?: "#FFFFFF"
        val letters = text.groupValues[2].trim()
        val count = letters.codePointCount(0, letters.length)
        if (count !in 1..3 || !letters.codePoints().allMatch(Character::isLetterOrDigit)) return null
        return LetterAvatar(argb(background), argb(foreground), letters)
    }

    private fun argb(hex: String): Long = 0xFF000000L or hex.substring(1).toLong(16)
}
