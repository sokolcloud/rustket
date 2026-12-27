package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.AttachmentContent
import io.github.sokolcloud.rustket.ffi.FileMedia
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.math.RoundingMode
import java.text.NumberFormat
import java.util.Locale
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * The place a picture takes before it arrives (dp), from the pixel size its record claims, as
 * the desktop fits it (`fit_size`): the claimed size shrunk (never grown) into [MAX_W]×[MAX_H],
 * each side at least [MIN]; without a size [DEFAULT_W]×[DEFAULT_H]. A record may claim any size:
 * the result is always within the bounds, so nothing moves when the picture comes.
 */
data class ImageBox(val widthDp: Int, val heightDp: Int) {
    /** The longer side, which the picture is decoded at. */
    val longerDp: Int get() = max(widthDp, heightDp)

    companion object {
        const val MAX_W = 280
        const val MAX_H = 300
        const val MIN = 16
        const val DEFAULT_W = 240
        const val DEFAULT_H = 180

        fun of(width: Long?, height: Long?): ImageBox {
            if (width == null || height == null || width <= 0 || height <= 0) return ImageBox(DEFAULT_W, DEFAULT_H)
            val w = width.toDouble()
            val h = height.toDouble()
            val scale = min(min(MAX_W / w, MAX_H / h), 1.0)
            fun side(v: Double, bound: Int) = (v * scale).roundToInt().coerceIn(MIN, bound)
            return ImageBox(side(w, MAX_W), side(h, MAX_H))
        }
    }
}

/** What kind of file a file card shows (its mark). */
enum class FileKind { AUDIO, VIDEO, OTHER }

/** One attachment as the screen draws it ([AttachmentNode] nests them). */
sealed interface Shown {
    /**
     * An uploaded picture: its thumbnail [url] in a place of [box], its file [name] and [size]
     * above it (the desktop's title line), the [caption] above that (the desktop puts an
     * upload's description above the media). [fullUrl]: the original, for the viewer.
     * [encrypted]: an end-to-end encrypted file (`Attachment.encrypted`), drawn with its mark.
     */
    data class Picture(
        val url: String,
        val box: ImageBox,
        val fullUrl: String?,
        val name: String?,
        val size: Long?,
        val caption: List<RichBlock>?,
        val encrypted: Boolean = false,
    ) : Shown

    /**
     * Any other file: a card with its kind's mark, name (null: "File"), size and extension;
     * [url] is what a tap downloads (null: none). [encrypted]: as [Picture.encrypted].
     */
    data class FileCard(
        val url: String?,
        val name: String?,
        val kind: FileKind,
        val size: Long?,
        val extension: String?,
        val caption: List<RichBlock>?,
        val encrypted: Boolean = false,
    ) : Shown

    /** A quoted message; [messageId] is what a tap goes to, null when none: [linkHost] says then where its link leads. */
    data class Quote(
        val author: String?,
        val avatarUrl: String?,
        val tsMs: Long?,
        val text: List<RichBlock>?,
        val messageId: String?,
        val linkHost: String? = null,
    ) : Shown

    /** An integration's card; [link] only one the app opens. [linkHost]: where it leads, when the title reads as another place. */
    data class Card(
        val title: String?,
        val link: String?,
        val author: String?,
        val text: List<RichBlock>?,
        val linkHost: String? = null,
    ) : Shown

    /** A link preview: [url] only one the app opens. [site]: the host it opens, then the site's name. */
    data class LinkPreview(val url: String?, val title: String?, val description: String?, val site: String?) : Shown

    /** A removed file: one quiet line. */
    data object Removed : Shown
}

/**
 * An attachment with the ones nested in it (a quote's own quote or picture). [shown] is null for
 * a card with nothing in it: only its nested attachments are drawn.
 */
data class AttachmentNode(val shown: Shown?, val children: List<AttachmentNode> = emptyList())

/** Under which text of a row "Show more" stands. */
enum class MorePlace { BODY, ATTACHMENTS }

/** What a message row draws besides its record's plain fields, built off the main thread. */
data class MessageModel(
    /** The body's blocks (a bounded prefix), null when it is not text. */
    val body: List<RichBlock>?,
    val attachments: List<AttachmentNode>,
    /** The body, or a text of the attachments, was cut by the app's own bounds ([TextBudget]). */
    val bodyCut: Boolean = false,
    val attachmentsCut: Boolean = false,
    /** Built with the larger bounds, after "Show more". */
    val opened: Boolean = false,
) {
    /** Where "Show more" stands: under the text that was cut first; null when there is nothing more to show. */
    val more: MorePlace?
        get() = when {
            opened -> null
            bodyCut -> MorePlace.BODY
            attachmentsCut -> MorePlace.ATTACHMENTS
            else -> null
        }

    /** Even the larger bounds left something of [place] out: it says there that only the beginning is shown. */
    fun endsShort(place: MorePlace): Boolean = opened && if (place == MorePlace.BODY) bodyCut else attachmentsCut

    companion object {
        val EMPTY = MessageModel(null, emptyList())
    }
}

object MessageModels {
    /**
     * The model of [row] ([me]: the signed-in user's name, whose mentions stand out): its body and
     * attachments as drawn, each text bounded ([TextBudget]), so that a row of any size costs the
     * screen a bounded layout. [opened]: the user asked for more of it, the bounds are larger.
     */
    fun of(row: MessageRow, me: String?, opened: Boolean = false): MessageModel {
        val text = TextBudget(if (opened) TextBudget.BODY_OPENED else TextBudget.BODY)
        val body = (row.body as? MessageBody.Rich)?.let { RichRules.bounded(it.text, me, text) }
        val budget = TextBudget(if (opened) TextBudget.ATTACHMENTS_OPENED else TextBudget.ATTACHMENTS)
        val attachments = AttachmentRules.tree(row.attachments) { AttachmentRules.shown(it, me, budget) }
        return MessageModel(body, attachments, text.wasCut, budget.wasCut, opened)
    }

    /** The note under [place] of a row when only its beginning is shown: the core cut the body, or it is too long even after "Show more". */
    fun cutNote(row: MessageRow, model: MessageModel, place: MorePlace): LocalizedText? =
        RowTexts.textCut(row.body).takeIf { place == MorePlace.BODY }
            ?: if (model.endsShort(place)) text("room_render.text_cut") else null
}

object AttachmentRules {
    /** [a] as drawn ([budget]: what its texts may still take); null for a card with nothing in it. */
    fun shown(a: AttachmentContent, me: String?, budget: TextBudget): Shown? {
        fun rich(t: RichText?): List<RichBlock>? =
            t?.let { RichRules.bounded(it, me, budget) }?.takeIf { blocks -> blocks.any { it.runs.isNotEmpty() } }
        return when (a) {
            is AttachmentContent.Image ->
                if (a.url.isBlank()) {
                    Shown.FileCard(address(a.fullUrl), name(a.name), FileKind.OTHER, size(a.size), extension(a.name), rich(a.caption))
                } else {
                    Shown.Picture(
                        a.url,
                        ImageBox.of(a.width?.toLong(), a.height?.toLong()),
                        address(a.fullUrl) ?: a.url,
                        name(a.name),
                        size(a.size),
                        rich(a.caption),
                    )
                }
            is AttachmentContent.File -> Shown.FileCard(
                address(a.url),
                name(a.name),
                when (a.media) {
                    FileMedia.AUDIO -> FileKind.AUDIO
                    FileMedia.VIDEO -> FileKind.VIDEO
                    FileMedia.OTHER -> FileKind.OTHER
                },
                size(a.size),
                extension(a.name),
                rich(a.caption),
            )
            is AttachmentContent.Quote -> Shown.Quote(
                a.author.takeIf { it.isNotBlank() },
                a.avatarUrl?.takeIf { it.isNotEmpty() },
                a.tsMs,
                rich(a.text),
                a.messageId?.takeIf { it.isNotEmpty() },
                name(a.linkHost),
            )
            is AttachmentContent.Card -> {
                val card = Shown.Card(name(a.title), a.link?.takeIf(LinkRules::opens), name(a.author), rich(a.text), name(a.linkHost))
                if (card.title == null && card.author == null && card.text == null) null else card
            }
            is AttachmentContent.LinkPreview -> Shown.LinkPreview(
                a.url.takeIf(LinkRules::opens),
                name(a.title),
                a.description?.takeIf { it.isNotBlank() }?.let { d -> cut(d, budget) },
                name(a.site),
            )
            AttachmentContent.Removed -> Shown.Removed
        }
    }

    private fun name(n: String?): String? = n?.takeIf { it.isNotBlank() }

    /** A file's address as the facade gives it (this server's, bounded); null when there is none. */
    private fun address(url: String?): String? = url?.takeIf { it.isNotBlank() }

    /** A size the screen can count with; none above [Long.MAX_VALUE] (a hostile `u64`). */
    fun size(bytes: ULong?): Long? = bytes?.takeIf { it <= Long.MAX_VALUE.toULong() }?.toLong()

    /**
     * What of a preview's description [text] the [budget] still allows, ending in `…` when cut;
     * null when nothing is left. Only that counts as cut: a few lines of it are drawn in any case.
     */
    private fun cut(text: String, budget: TextBudget): String? {
        val keep = budget.cut(text)
        if (keep == 0) {
            budget.noteCut()
            return null
        }
        return if (keep < text.length) text.substring(0, keep) + RichRules.ELLIPSIS else text
    }

    /** A file name's extension in capitals ("PDF"), as the desktop's card shows it; null without a short one. */
    fun extension(name: String?): String? {
        val dot = name?.lastIndexOf('.') ?: return null
        if (dot <= 0 || dot == name.length - 1) return null
        val ext = name.substring(dot + 1)
        return ext.takeIf { e -> e.length <= 8 && e.all { it.isLetterOrDigit() } }?.uppercase(Locale.ROOT)
    }

    /** [shown] marked as an end-to-end encrypted file when the facade says so ([encrypted]); only a picture or a file carries the mark. */
    fun encrypted(shown: Shown?, encrypted: Boolean): Shown? = when {
        !encrypted -> shown
        shown is Shown.Picture -> shown.copy(encrypted = true)
        shown is Shown.FileCard -> shown.copy(encrypted = true)
        else -> shown
    }

    /** The description of an attachment's lock mark (the desktop's "Encrypted file"); null without one. */
    fun encryptedMark(shown: Shown?): LocalizedText? = when {
        shown is Shown.Picture && shown.encrypted || shown is Shown.FileCard && shown.encrypted -> text("e2e.encrypted_file")
        else -> null
    }

    /**
     * The attachments in the facade's order as a tree: each one after a quote or card one level
     * deeper goes into it. A depth that skips a level goes into the nearest shallower one; a card
     * with nothing in it and nothing nested is left out.
     */
    fun tree(list: List<Attachment>, shown: (AttachmentContent) -> Shown?): List<AttachmentNode> {
        class Building(val depth: Int, val shown: Shown?, val children: MutableList<Building> = ArrayList())
        val roots = ArrayList<Building>()
        val stack = ArrayList<Building>()
        for (a in list) {
            val depth = a.depth.toInt()
            while (stack.isNotEmpty() && stack.last().depth >= depth) stack.removeAt(stack.lastIndex)
            val node = Building(depth, encrypted(shown(a.content), a.encrypted))
            (stack.lastOrNull()?.children ?: roots) += node
            stack += node
        }
        fun done(b: Building): AttachmentNode? {
            val children = b.children.mapNotNull(::done)
            if (b.shown == null && children.isEmpty()) return null
            return AttachmentNode(b.shown, children)
        }
        return roots.mapNotNull(::done)
    }
}

object QuoteRules {
    /**
     * Whether a send quoting [quotes] waits for an older page of [snapshot] first: the facade quotes
     * only rows of the loaded timeline, and a quote kept across leaving the room or a restart may
     * be of a message above the first page. Not while a page loads or after a failed one, nor for
     * a message that is gone ([mayBeAbove]).
     */
    fun needsOlder(snapshot: TimelineSnapshot?, quotes: List<QuoteDraft>): Boolean =
        snapshot != null &&
            snapshot.firstPageLoaded &&
            !snapshot.loadingBefore &&
            snapshot.historyError == null &&
            snapshot.hasMoreBefore &&
            mayBeAbove(snapshot, quotes)

    /** Whether one of [quotes] the facade refused may be of a message not loaded yet (older pages remain). */
    fun notLoaded(snapshot: TimelineSnapshot?, quotes: List<QuoteDraft>): Boolean =
        snapshot != null && snapshot.hasMoreBefore && mayBeAbove(snapshot, quotes)

    /**
     * Whether one of [quotes] is no loaded row and may be above them: one later than the time from
     * which on everything is loaded (`loadedFromMs`, a room's or a thread's) is gone. At the same
     * time it may be above.
     */
    private fun mayBeAbove(snapshot: TimelineSnapshot, all: List<QuoteDraft>): Boolean {
        // A forwarded message is another room's: no page of this one brings it.
        val quotes = all.filter { it.rid == null }
        val rows = snapshot.rows.mapTo(HashSet(snapshot.rows.size + 1)) { it.id }
        snapshot.thread?.let { t ->
            // A thread's parent is loaded with it, never a row of its pages.
            t.parent?.let { rows += it.id }
            // A parent that failed to load is never on a page either: paging cannot bring it.
            if (t.parentError != null) rows += t.tmid
        }
        val from = snapshot.loadedFromMs
        return quotes.any { it.id !in rows && (it.tsMs == null || from == null || it.tsMs <= from) }
    }
}

/** What a reaction's emoji shows. */
enum class ReactionGlyph {
    /** The custom emoji's picture. */
    PICTURE,

    /** An empty place of the picture's size while it loads, so that the chips do not move when it comes. */
    BLANK,

    /** The emoji's text (a Unicode emoji, or `:code:` of a custom one that cannot be shown). */
    TEXT,
}

object ReactionRules {
    /**
     * [hasPicture]: a custom emoji with a picture address; [loaded]: its picture is here;
     * [failed]: it will not come (a failure, or no picture Android decodes).
     */
    fun glyph(hasPicture: Boolean, loaded: Boolean, failed: Boolean): ReactionGlyph = when {
        !hasPicture -> ReactionGlyph.TEXT
        loaded -> ReactionGlyph.PICTURE
        failed -> ReactionGlyph.TEXT
        else -> ReactionGlyph.BLANK
    }
}

/** A file size in the user's units, as the desktop counts them (1024, one decimal under 10). */
object FileSizes {
    enum class Unit(val key: String) {
        B("room_panel.size_b"),
        KB("room_panel.size_kb"),
        MB("room_panel.size_mb"),
        GB("room_panel.size_gb"),
    }

    /** [bytes] as a number and its unit. */
    fun parts(bytes: Long): Pair<Double, Unit> {
        var v = bytes.coerceAtLeast(0).toDouble()
        var u = 0
        val units = Unit.entries
        while (v >= 1024.0 && u < units.lastIndex) {
            v /= 1024.0
            u++
        }
        return v to units[u]
    }

    /** "1,5 МБ": the number in [locale], then the unit's name ([unitName] resolves its key). */
    fun format(bytes: Long, locale: Locale, unitName: (LocalizedText) -> String): String {
        val (value, unit) = parts(bytes)
        val number = NumberFormat.getNumberInstance(locale).apply {
            maximumFractionDigits = if (unit != Unit.B && value < 10.0) 1 else 0
            minimumFractionDigits = maximumFractionDigits
            roundingMode = RoundingMode.HALF_EVEN
            // "1023 B", as the desktop: no group separators.
            isGroupingUsed = false
        }
        return number.format(value) + " " + unitName(text(unit.key))
    }
}
