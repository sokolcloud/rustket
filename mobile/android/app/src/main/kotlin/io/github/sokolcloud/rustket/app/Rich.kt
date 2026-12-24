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
    /** What a tap on the mention opens ([MentionRules]); null for `@all`, `@here`, the user's own name and plain text. */
    val target: AppTarget? = null,
    val emoji: Boolean = false,
    /** A timestamp: [text] is only a stand-in, the screen formats this in the device's zone and locale. */
    val timestampMs: Long? = null,
    /**
     * ` (host)`, where the link before it leads, or `(host) `, where the one after it does. The link's
     * label is never drawn without it ([RichRules.bounded]).
     */
    val namesHost: Boolean = false,
) {
    /** It costs the screen more than its characters: a tap of its own (a link, a mention, a spoiler), or a time's text. */
    val extra: Boolean get() = link != null || mention != null || spoiler || timestampMs != null
}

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

    /** The most bars drawn beside a quote, and the most steps a list item is moved in: a deeper one keeps its text's width. */
    const val MAX_INDENT = 8

    /**
     * [rich] as it is drawn, at most what [budget] still allows (each block costs
     * [TextBudget.BLOCK_COST] besides its characters, each line break in a text and each run that is
     * more than text ([RichRun.extra]) as much, any other after a block's first
     * [TextBudget.RUN_COST]): a text past it is cut at a character and ends with a run `…`, as the facade cuts, and the budget
     * says so ([TextBudget.wasCut]). The host named beside a link ([RichRun.namesHost]) is paid for
     * before the link's label, so that a long label does not push it out. Timestamps keep [RichRun.timestampMs] and are
     * formatted where they are drawn, so that this runs off the main thread without the
     * device's formats.
     */
    fun bounded(rich: RichText, myUsername: String?, budget: TextBudget): List<RichBlock> {
        val out = ArrayList<RichBlock>()
        for (b in rich.blocks) {
            if (!budget.take(TextBudget.BLOCK_COST)) {
                budget.noteCut()
                out.lastOrNull()?.let { out[out.lastIndex] = it.copy(runs = it.runs + RichRun(ELLIPSIS)) }
                    ?: out.add(RichBlock(RichKind.Paragraph, 0, listOf(RichRun(ELLIPSIS))))
                break
            }
            val full = block(b, myUsername, null)
            val runs = ArrayList<RichRun>(full.runs.size)
            var cut = false
            // The host named beside the link being drawn, already paid for.
            var host: RichRun? = null
            var kept = false
            for ((i, run) in full.runs.withIndex()) {
                if (run.namesHost && host === run) {
                    if (kept) runs += run
                    host = null
                    continue
                }
                if (run.link != null && run.link != full.runs.getOrNull(i - 1)?.link) {
                    host = hostAfter(full.runs, i)
                    kept = false
                    // Without room for it the text ends before the link.
                    host?.let { budget.take(TextBudget.RUN_COST + it.text.length) }
                }
                if (run.namesHost) {
                    // Before its link: whole, or the text ends here.
                    if (budget.take(TextBudget.RUN_COST + run.text.length)) {
                        runs += run
                        continue
                    }
                    runs += RichRun(ELLIPSIS)
                    budget.noteCut()
                    cut = true
                    break
                }
                val cost = if (run.extra) TextBudget.BLOCK_COST else if (runs.isEmpty()) 0 else TextBudget.RUN_COST
                val room = budget.take(cost)
                val keep = if (room) budget.cut(run.text) else 0
                if (room && keep == run.text.length) {
                    runs += run
                    kept = true
                } else {
                    if (keep > 0) runs += run.copy(text = run.text.substring(0, keep), timestampMs = null)
                    host?.let { if (kept || keep > 0) runs += it }
                    runs += RichRun(ELLIPSIS)
                    budget.noteCut()
                    cut = true
                    break
                }
            }
            out += full.copy(runs = runs)
            if (cut) break
        }
        return out
    }

    /** The run behind the link whose label starts at [from] that names its host. */
    private fun hostAfter(runs: List<RichRun>, from: Int): RichRun? {
        var at = from
        while (at < runs.size && runs[at].link == runs[from].link) at++
        return runs.getOrNull(at)?.takeIf { it.namesHost && it.text.startsWith(" ") }
    }

    const val ELLIPSIS = "…"

    /**
     * [rich] as drawn but with each timestamp still a time ([RichRun.timestampMs]): built off the
     * main thread without the device's formats (not thread-safe), formatted on it ([plain]).
     */
    fun unformatted(rich: RichText, myUsername: String?): List<RichBlock> = rich.blocks.map { block(it, myUsername, null) }

    private fun block(b: TextBlock, me: String?, formatTime: ((Long) -> String)?): RichBlock {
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

    private fun run(s: TextSpan, me: String?, formatTime: ((Long) -> String)?, inCode: Boolean): RichRun {
        val text = formatTime?.let { f -> s.timestampMs?.let(f) } ?: s.text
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
            target = s.mention?.let { MentionRules.target(it, me) },
            emoji = s.emoji != null,
            timestampMs = s.timestampMs.takeIf { formatTime == null },
            namesHost = s.namesHost,
        )
    }

    /**
     * What a block with a hidden spoiler is read out as: its text with each spoiler (adjacent
     * spoiler runs, the styled parts of one spoiler, together) replaced by [label] once;
     * [formatTime] as in [plain].
     */
    fun spokenHidden(runs: List<RichRun>, label: String, formatTime: ((Long) -> String)? = null): String {
        val out = StringBuilder()
        var inSpoiler = false
        for (run in runs) {
            if (run.spoiler) {
                if (!inSpoiler) out.append(' ').append(label).append(' ')
            } else {
                out.append(run.timestampMs?.let { formatTime?.invoke(it) } ?: run.text)
            }
            inSpoiler = run.spoiler
        }
        return out.toString().trim()
    }

    /** What a block is read out as once its spoilers are shown; [formatTime] as in [plain]. */
    fun spokenShown(runs: List<RichRun>, formatTime: ((Long) -> String)? = null): String =
        spokenHidden(runs.map { it.copy(spoiler = false) }, "", formatTime)

    /**
     * The text "copy text" puts on the clipboard: the blocks one per line, as shown;
     * [formatTime] gives a timestamp that is still a time its text.
     */
    fun plain(blocks: List<RichBlock>, formatTime: ((Long) -> String)? = null): String = blocks.joinToString("\n") { b ->
        val body = b.runs.joinToString("") { r -> r.timestampMs?.let { formatTime?.invoke(it) } ?: r.text }
        when (val k = b.kind) {
            is RichKind.Item -> "${k.marker} $body"
            is RichKind.Task -> (if (k.done) "☑ " else "☐ ") + body
            RichKind.Rule -> "———"
            else -> body
        }.let { line -> "> ".repeat(b.quoteDepth) + line }
    }
}

/**
 * How much of a row's texts is still laid out (a row of the facade may carry up to 512 KiB), in
 * characters; a block and a line break count as [BLOCK_COST] of them, for the line they make, and so
 * does a run that is more than text ([RichRun.extra]): what a tap of its own costs grows with their number.
 * Any other run after a block's first counts as [RUN_COST]: the layout's work grows with the square of the runs.
 * Shared by the texts of one row in order, so that a row costs the screen at most this much
 * whatever it holds. Not thread-safe; one per row being built. The table `mobile/rules/row-texts.json`
 * holds the rule.
 */
class TextBudget(private var left: Int) {
    /** Takes [n] characters if they are left. */
    fun take(n: Int): Boolean {
        if (left < n) {
            left = 0
            return false
        }
        left -= n
        return true
    }

    /** How much of [text] fits (never splitting a surrogate pair); that much is taken. */
    fun cut(text: String): Int {
        var keep = 0
        while (keep < text.length) {
            val cost = if (breaksLine(text, keep)) BLOCK_COST else 1
            if (cost > left) {
                left = 0
                if (keep > 0 && Character.isHighSurrogate(text[keep - 1])) keep--
                return keep
            }
            left -= cost
            keep++
        }
        return keep
    }

    /** Something of the row was left out for want of room. */
    var wasCut = false
        private set

    fun noteCut() {
        wasCut = true
    }

    companion object {
        /** Whether a line ends at [at] of [text]: Unicode's mandatory breaks, CR LF once. */
        private fun breaksLine(text: String, at: Int): Boolean = when (text[at]) {
            '\n', '\u000B', '\u000C', '\u0085', '\u2028', '\u2029' -> true
            '\r' -> at + 1 == text.length || text[at + 1] != '\n'
            else -> false
        }

        /** What a block costs besides its characters (a line of its own on screen). */
        const val BLOCK_COST = 40

        /** What a run costs besides its characters: 300 styled parts in a text of 5000 characters still fit [BODY]. */
        const val RUN_COST = 8

        /** A message's own text: the server's default limit is 5000 characters. */
        const val BODY = 12_000

        /** The texts of a message's attachments together (captions, quotes, cards, previews). */
        const val ATTACHMENTS = 8_000

        /** [BODY] once the user asked for more of the message ("Show more"). */
        const val BODY_OPENED = 48_000

        /** [ATTACHMENTS] once the user asked for more of the message. */
        const val ATTACHMENTS_OPENED = 32_000
    }
}
