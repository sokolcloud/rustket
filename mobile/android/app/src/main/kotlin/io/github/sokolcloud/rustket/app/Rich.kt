package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.TextBlock
import io.github.sokolcloud.rustket.ffi.TextSpan

/** How a mention stands out. */
enum class MentionLook {
    /** The signed-in user is mentioned: the loudest. */
    ME,

    /** `@all` or `@here`. */
    EVERYONE,

    /** Another user. */
    USER,

    /** A room (`#name`). */
    ROOM,
}

/** One run of text as it is drawn. */
data class RichRun(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val strike: Boolean = false,
    val code: Boolean = false,
    val spoiler: Boolean = false,
    /** The address to open on a tap: only one of [LinkRules.opens]. */
    val link: String? = null,
    val mention: MentionLook? = null,
    val emoji: Boolean = false,
)

/** What a block is drawn as. */
sealed interface RichKind {
    data object Paragraph : RichKind

    /** [level] 1 (largest) to 4. */
    data class Heading(val level: Int) : RichKind

    /** Monospace, not wrapped (scrolls sideways); [language] as a label when given. */
    data class Code(val language: String?) : RichKind

    /** A list item: [marker] ("3." or a bullet) before the text, indented by [level]. */
    data class Item(val marker: String, val level: Int) : RichKind

    /** A task: a read-only checkbox. */
    data class Task(val done: Boolean) : RichKind

    /** Only emoji: drawn large. */
    data object BigEmoji : RichKind

    data object Rule : RichKind
}

/** One block: one bar per [quoteDepth] level on its side. */
data class RichBlock(val kind: RichKind, val quoteDepth: Int, val runs: List<RichRun>)

object LinkRules {
    private val SCHEMES = listOf("http://", "https://", "mailto:")

    /**
     * Whether a link opens in the browser: only the schemes the facade lets through (`http`,
     * `https`, `mailto`), checked again here; the address is the facade's, never the shown text.
     */
    fun opens(url: String?): Boolean {
        if (url.isNullOrEmpty() || url.any { it.isWhitespace() || it.isISOControl() }) return false
        val lower = url.lowercase()
        return SCHEMES.any { lower.startsWith(it) && lower.length > it.length }
    }
}

object RichRules {
    const val BULLET = "•"

    /**
     * [rich] as it is drawn. [myUsername]: the signed-in user's name, whose mentions stand out;
     * [formatTime] gives a timestamp span's text in the device's zone and locale.
     */
    fun blocks(rich: RichText, myUsername: String?, formatTime: (Long) -> String): List<RichBlock> =
        rich.blocks.map { block(it, myUsername, formatTime) }

    private fun block(b: TextBlock, me: String?, formatTime: (Long) -> String): RichBlock {
        val kind = when (val k = b.kind) {
            BlockKind.Paragraph -> RichKind.Paragraph
            is BlockKind.Heading -> RichKind.Heading(k.level.toInt().coerceIn(1, 4))
            is BlockKind.Code -> RichKind.Code(k.language?.takeIf { it.isNotBlank() })
            is BlockKind.ListItem -> RichKind.Item(
                if (k.ordered) "${k.number ?: 1u}." else BULLET,
                k.level.toInt(),
            )
            is BlockKind.Task -> RichKind.Task(k.done)
            BlockKind.BigEmoji -> RichKind.BigEmoji
            BlockKind.Rule -> RichKind.Rule
        }
        val code = kind is RichKind.Code
        return RichBlock(kind, b.quoteDepth.toInt(), b.spans.map { run(it, me, formatTime, code) })
    }

    private fun run(s: TextSpan, me: String?, formatTime: (Long) -> String, inCode: Boolean): RichRun {
        val text = s.timestampMs?.let(formatTime) ?: s.text
        return RichRun(
            text = text,
            bold = s.bold,
            italic = s.italic,
            strike = s.strike,
            code = s.code || inCode,
            spoiler = s.spoiler,
            link = s.link?.takeIf(LinkRules::opens),
            mention = s.mention?.let { m ->
                when (m.kind) {
                    MentionKind.USER -> if (me != null && m.target.equals(me, ignoreCase = true)) MentionLook.ME else MentionLook.USER
                    MentionKind.ALL, MentionKind.HERE -> MentionLook.EVERYONE
                    MentionKind.ROOM -> MentionLook.ROOM
                }
            },
            emoji = s.emoji != null,
        )
    }

    /**
     * What a block with a hidden spoiler is read out as: its text with each spoiler (adjacent
     * spoiler runs, the styled parts of one spoiler, together) replaced by [label] once.
     */
    fun spokenHidden(runs: List<RichRun>, label: String): String {
        val out = StringBuilder()
        var inSpoiler = false
        for (run in runs) {
            if (run.spoiler) {
                if (!inSpoiler) out.append(' ').append(label).append(' ')
            } else {
                out.append(run.text)
            }
            inSpoiler = run.spoiler
        }
        return out.toString().trim()
    }

    /** The text "copy text" puts on the clipboard: the blocks one per line, as shown. */
    fun plain(blocks: List<RichBlock>): String = blocks.joinToString("\n") { b ->
        val body = b.runs.joinToString("") { it.text }
        when (val k = b.kind) {
            is RichKind.Item -> "${k.marker} $body"
            is RichKind.Task -> (if (k.done) "☑ " else "☐ ") + body
            RichKind.Rule -> "———"
            else -> body
        }.let { line -> "> ".repeat(b.quoteDepth) + line }
    }
}
