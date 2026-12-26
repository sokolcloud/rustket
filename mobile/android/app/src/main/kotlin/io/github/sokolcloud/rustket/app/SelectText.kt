package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.text.BreakIterator
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * The text of message [id] (sent at [tsMs]) on a page of its own ([Screen.SelectText]), over
 * [room] or its [thread]: what "Copy text" copies ([CopyRules.text]) as it was when the page
 * opened, whatever versions come after. [cut]: only the text's beginning, since the core kept no
 * more or the page takes no more ([SelectRules.end]).
 * [extras]: the marks of a copy ([EncryptionRules.copyExtras]). Each is a page of its own (no
 * equality by content). In memory only: never saved, never logged.
 */
class OpenText(
    val room: OpenRoom,
    val thread: OpenThread?,
    val id: String,
    val tsMs: Long,
    val author: String,
    val text: String,
    val cut: Boolean,
    val extras: Map<String, Boolean>,
) {
    override fun toString(): String = "OpenText"

    companion object {
        /** The page of [row], shown in [room] or its [thread], with [text] as "Copy text" gives it; null without a text. */
        fun of(room: OpenRoom, thread: OpenThread?, row: MessageRow, text: String): OpenText? {
            if (text.isEmpty()) return null
            val author = row.author.name.ifBlank { row.author.username.orEmpty() }
            val end = SelectRules.end(text)
            val cut = end < text.length || ClipboardRules.cut(row.body)
            return OpenText(room, thread, row.id, row.tsMs, author, text.substring(0, end), cut, EncryptionRules.copyExtras(row))
        }
    }
}

/**
 * How much of a text the page takes. The platform lays a text out and draws it on the main thread:
 * its cost grows with the lines' number, with the square of a run without a space, and with the
 * characters it has to shape (emoji, symbols, the scripts the app's own letters do not cover), most
 * of all with the square of the places where the font or the direction may change or a tab stands
 * ([CHANGE]). Measured up to these bounds: about half a second for usual long texts, up to about
 * 1.5 s for the longest of only different words, longer on Android 8. No message a person types
 * comes near the bounds.
 */
object SelectRules {
    const val MAX_LINES = 10_000
    const val MAX_RUN = 20_000
    const val MAX_SHAPED = 30_000

    /**
     * What a character costs where the font changes, as each smiley among words does, in characters
     * to shape; a tab and a direction mark ([SPLITS]) cost the same.
     */
    private const val CHANGE = 3

    /**
     * Where the text shown ends: before its line [MAX_LINES] + 1, where runs without a space cost
     * more than one of [MAX_RUN], or after [MAX_SHAPED] characters to shape (an ideograph counts
     * only where the font changes).
     */
    fun end(text: String): Int {
        var lines = 1
        var run = 0L
        var spent = 0L
        var shaped = 0
        var font = OWN
        for (i in text.indices) {
            val c = text[i]
            if (c == '\n' && ++lines > MAX_LINES) return i
            if (c in SPLITS) {
                shaped += CHANGE
                font = OWN
            } else if (font != OWN && joins(c)) {
                shaped++
            } else {
                val next = font(c)
                if (next != OWN) shaped += if (next != font || next == SYMBOL) CHANGE else if (next == IDEOGRAPH) 0 else 1
                font = next
            }
            if (shaped > MAX_SHAPED) return whole(text, i)
            if (parts(c)) {
                spent += run * run
                run = 0
            } else {
                run++
                if (spent + run * run > MAX_RUN.toLong() * MAX_RUN) return whole(text, i)
            }
        }
        return text.length
    }

    /**
     * [at], or a little before it where a cut there would part what is drawn as one. Asked both
     * ways, since each misses some: the iterator of the tests' Java parts emoji and flags, `\X`
     * the joined letters of Devanagari. Never between the halves of a pair.
     */
    private fun whole(text: String, at: Int): Int {
        var from = maxOf(0, at - MAX_BACK)
        // Flags are pairs of letters, counted from where their row begins.
        while (from > 0 && (text[from] == '\uD83C' || text[from] in '\uDDE6'..'\uDDFF')) from--
        val near = text.substring(from, minOf(at + 2, text.length))
        val starts = CHARACTER.findAll(near).mapTo(HashSet()) { it.range.first }
        val breaks = BreakIterator.getCharacterInstance().apply { setText(near) }
        for (i in at downTo maxOf(from, at - MAX_BACK) + 1) if (i - from in starts && breaks.isBoundary(i - from) && !inPair(text, i)) return i
        return if (inPair(text, at)) at - 1 else at
    }

    private fun inPair(text: String, i: Int): Boolean = text[i].isLowSurrogate() && text[i - 1].isHighSurrogate()

    /** Whether [c] belongs to the character before it: a combining mark, a joiner, a variation selector. */
    private fun joins(c: Char): Boolean = c in '\u200c'..'\u200d' || c.category in MARKS

    private const val MAX_BACK = 64
    private val CHARACTER = Regex("\\X")

    /** What splits a line into more runs: a tab, the direction marks the core keeps (`is_direction_mark`). */
    private const val SPLITS = "\t\u200e\u200f\u061c"
    private val MARKS = setOf(CharCategory.NON_SPACING_MARK, CharCategory.COMBINING_SPACING_MARK, CharCategory.ENCLOSING_MARK)

    /**
     * What [c] is drawn with: the app's own letters ([OWN]: Latin, Greek, Cyrillic, their marks and
     * the common punctuation), or a font for its script. Symbols may each have another ([SYMBOL]).
     */
    private fun font(c: Char): Int = when {
        c < '\u0530' || c in '\u1e00'..'\u206f' || c in '\u20a0'..'\u20cf' -> OWN
        c.isSurrogate() -> PAIR
        c in '\u2070'..'\u2bff' || joins(c) -> SYMBOL
        c in '\u2e80'..'\u312f' || c in '\u3190'..'\u9fff' || c in '\uf900'..'\ufaff' || c in '\uff00'..'\uffef' -> IDEOGRAPH
        else -> SCRIPTS + Character.UnicodeScript.of(c.code).ordinal
    }

    private const val OWN = 0
    private const val PAIR = 1
    private const val SYMBOL = 2
    private const val IDEOGRAPH = 3
    private const val SCRIPTS = 4

    /** What the platform measures the text apart at: a space, a line's end, an ideograph. */
    private fun parts(c: Char): Boolean = c == ' ' || c == '\n' || c in '\u2000'..'\u200a' || c == '\u3000' || c in '\u3400'..'\u9fff'
}

object CopyRules {
    /**
     * The text of a message: what "Copy text" copies and "Select text" shows. The whole text, not
     * the prefix drawn: built off the main thread, its times formatted by [stamp] back on the
     * caller's (the formats are not thread-safe). Empty for a body without a text. [me]: the
     * user's own name.
     */
    suspend fun text(body: MessageBody, me: String?, stamp: (Long) -> String, resolve: (LocalizedText) -> String): String = when (body) {
        is MessageBody.Rich -> {
            val blocks = withContext(Dispatchers.Default) { RichRules.unformatted(body.text, me) }
            RichRules.plain(blocks, stamp)
        }
        is MessageBody.System -> resolve(body.text)
        is MessageBody.Encrypted, MessageBody.Removed -> ""
    }
}

/**
 * Whether message [id] (sent at [tsMs]) is gone from its timeline, asked with each snapshot: it is
 * no longer among rows it was among, or it is a removed message. A timeline's first page puts out what
 * stood there before it (saved rows, an older message that changed meanwhile), and one loaded anew may
 * hold fewer pages: there the message is gone only where the loaded rows reach back past it.
 */
class TextWatch(private val id: String, private val tsMs: Long) {
    /** The rows it was last seen among: the timeline's epoch, whether they were saved ones, and whether its first page was in. */
    private var among: Triple<ULong, Boolean, Boolean>? = null

    fun gone(s: TimelineSnapshot): Boolean {
        val rows = Triple(s.epoch, s.savedRows, s.firstPageLoaded)
        val row = s.rows.firstOrNull { it.id == id } ?: s.thread?.parent?.takeIf { it.id == id }
        if (row != null) {
            among = rows
            return row.body == MessageBody.Removed
        }
        return when {
            among == rows -> true
            s.savedRows || !s.firstPageLoaded -> false
            // A thread's first message comes apart from the replies.
            id == s.thread?.tmid -> false
            !s.hasMoreBefore -> true
            // The user's own unsent message stands among the rows whatever is loaded.
            else -> s.rows.firstOrNull { it.delivery == Delivery.Sent }?.let { it.tsMs <= tsMs } == true
        }
    }
}
