package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.SendAvailability
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** The sentences of sending. */
object SendText {
    /** Why the composer is replaced by a line; null when the user may send. */
    fun blocked(send: SendAvailability): LocalizedText? = when (send) {
        SendAvailability.ALLOWED -> null
        SendAvailability.ENCRYPTION_REQUIRED -> text("mobile.composer.encrypted")
        SendAvailability.NOT_JOINED -> text("room_composer.block.not_subscribed")
        SendAvailability.ARCHIVED -> text("room_composer.block.archived")
        SendAvailability.MUTED -> text("room_composer.block.muted")
        SendAvailability.READ_ONLY -> text("room_composer.block.read_only")
        SendAvailability.YOU_BLOCKED -> text("room_composer.block.you_blocked")
        SendAvailability.BLOCKED_BY_PARTNER -> text("room_composer.block.blocked")
    }

    /**
     * Why `send` or `retry_send` refused (thrown), or why a row failed (`Delivery.Failed`).
     * [send]: the room's header now, whose reason a `RoomNotWritable` refusal says; [quoting]:
     * the send quoted messages, which is what an `InvalidArgument` refuses then (the field is
     * never empty when it sends); [quoteNotLoaded]: a quoted message may be above the pages
     * loaded ([QuoteRules.notLoaded]) rather than gone.
     */
    fun failure(
        error: ErrorInfo,
        send: SendAvailability? = null,
        quoting: Boolean = false,
        quoteNotLoaded: Boolean = false,
    ): LocalizedText =
        when (val kind = error.kind) {
            is ErrorKind.MessageTooLong -> text("room_composer.too_long", "count" to kind.max.toLong())
            ErrorKind.EncryptionRequired -> text("mobile.composer.encrypted")
            ErrorKind.InvalidArgument -> when {
                !quoting -> ErrorText.room(error)
                quoteNotLoaded -> text("mobile.composer.quote_not_loaded")
                else -> text("mobile.composer.quote_unavailable")
            }
            ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
            is ErrorKind.Refused -> ErrorText.refusal(kind.refusal, send)
            else -> ErrorText.room(error)
        }

    fun failure(
        e: FfiException,
        send: SendAvailability? = null,
        quoting: Boolean = false,
        quoteNotLoaded: Boolean = false,
    ): LocalizedText = failure(ErrorText.info(e), send, quoting, quoteNotLoaded)

    /** Why a quote was not added: one reply quotes at most [Composer.MAX_QUOTES] messages. */
    fun quoteLimit(): LocalizedText = text("mobile.composer.quote_limit", "max" to Composer.MAX_QUOTES.toString())
}

/**
 * A message the composer quotes: its id (what the facade takes), and what the quote bar shows,
 * as the desktop's composer shows it: the author and the start of the text.
 */
data class QuoteDraft(val id: String, val author: String, val excerpt: String) {
    // The user's data: never in a log line through toString.
    override fun toString(): String = "QuoteDraft(length=${excerpt.length})"
}

/** What a send takes out of the composer. */
data class Outgoing(val text: String, val quoting: List<String>) {
    override fun toString(): String = "Outgoing(length=${text.length}, quotes=${quoting.size})"
}

/**
 * The composer of one room as the screen shows it. [version] grows whenever the core replaces
 * the text (a send takes it, a refusal puts it back, a restore): the field is rebuilt from it then.
 */
data class ComposerState(
    val text: String = "",
    val version: Long = 0,
    /** A send of ours has not answered yet: the button is off (the field stays editable). */
    val sending: Boolean = false,
    /** Why the last send was refused (its text is back in the field). */
    val error: LocalizedText? = null,
    /** The cursor (or the selection) in [text]; -1: at its end. */
    val selectionStart: Int = -1,
    val selectionEnd: Int = -1,
    /** The messages the next send quotes, in the order they were chosen. */
    val quotes: List<QuoteDraft> = emptyList(),
) {
    /** The button sends: something besides white space, no send under way. */
    val canSend: Boolean get() = !sending && text.isNotBlank()

    /** The selection within [text] (the end of the text when unknown or out of range). */
    fun selection(): Pair<Int, Int> {
        val n = text.length
        if (selectionStart !in 0..n || selectionEnd !in 0..n) return n to n
        return selectionStart to selectionEnd
    }

    // A draft is the user's text: never in a log line through toString.
    override fun toString(): String =
        "ComposerState(version=$version, sending=$sending, length=${text.length}, quotes=${quotes.size})"
}

/**
 * The text typed in one room and the messages it quotes, kept while the process lives (and, for
 * the room on screen, in the activity's saved state). A send takes the text and the quotes out
 * of the composer at once (the user may type on, as on the desktop) and keeps them until the
 * facade answers; a refused send puts the text back in front of what was typed since and the
 * quotes before those chosen since, with the reason. One send at a time: a second tap while one
 * is under way does nothing. Thread-safe.
 *
 * Every edit says which [ComposerState.version] of the text it was made on: an edit the field
 * made on the text the core just replaced (a key typed between the tap on send and the next
 * frame) brings only what it added, never the replaced text back.
 */
class Composer {
    private val flow = MutableStateFlow(ComposerState())

    /** The texts a field built from an older version may still edit (version to its last text). */
    private val stale = LinkedHashMap<Long, String>()

    /** The text taken by the send under way. */
    private var inFlight: String? = null

    /** The quotes taken by the send under way. */
    private var inFlightQuotes: List<QuoteDraft> = emptyList()

    val state: StateFlow<ComposerState> = flow.asStateFlow()

    /** The user typed [text] in the field built from version [base], the cursor at [selStart]..[selEnd]. */
    fun edit(text: String, base: Long, selStart: Int = -1, selEnd: Int = -1) = synchronized(this) {
        val s = flow.value
        when {
            // The reason of a refusal stays until the text really changes: the keyboard edits
            // the rebuilt field by itself (its composing region, the cursor) with the same text.
            base == s.version -> flow.value = s.copy(
                text = text,
                error = s.error.takeIf { text == s.text },
                selectionStart = selStart,
                selectionEnd = selEnd,
            )
            stale[base]?.let { text.startsWith(it) } == true -> {
                // Typed on a replaced text: only what was added counts.
                val added = text.substring(stale.getValue(base).length)
                stale[base] = text
                if (added.isNotEmpty()) replace(s.text + added, s.copy(error = null))
            }
            // Any other edit of a replaced text (a deletion in it, an older field): dropped.
            else -> Unit
        }
    }

    /** [edit] on the text as it is now (tests, a restore). */
    fun type(text: String) = edit(text, flow.value.version)

    /** The text after a restore (the process was killed with the room open). */
    fun restore(text: String) = synchronized(this) {
        val s = flow.value
        if (s.text.isEmpty() && !s.sending) replace(text, s)
    }

    /** The quotes after a restore, unless the user chose some meanwhile. */
    fun restoreQuotes(quotes: List<QuoteDraft>) = synchronized(this) {
        val s = flow.value
        if (s.quotes.isEmpty() && !s.sending && quotes.isNotEmpty()) flow.value = s.copy(quotes = quotes.distinctBy { it.id })
    }

    /**
     * The next send quotes [quote] too (once: a message chosen again stays where it was). False
     * when it already quotes [MAX_QUOTES] others (what the saved state keeps, so that a restart
     * never drops a quote): the caller says so.
     */
    fun addQuote(quote: QuoteDraft): Boolean = synchronized(this) {
        val s = flow.value
        if (s.quotes.any { it.id == quote.id }) return true
        // With the quotes of a send in flight: a refusal puts them back next to these.
        if ((inFlightQuotes + s.quotes).distinctBy { it.id }.size >= MAX_QUOTES) return false
        flow.value = s.copy(quotes = s.quotes + quote)
        true
    }

    /** The user cancelled the quote of message [id]. */
    fun removeQuote(id: String) = synchronized(this) {
        flow.update { s -> s.copy(quotes = s.quotes.filterNot { it.id == id }) }
    }

    /**
     * Starts a send in a room that allows it ([send]): the trimmed text and the quoted ids to
     * send, or null when there is nothing to send, a send is under way or the room does not take
     * messages. The field and the quotes empty at once.
     */
    fun begin(send: SendAvailability): Outgoing? = synchronized(this) {
        val s = flow.value
        if (send != SendAvailability.ALLOWED || !s.canSend) return null
        inFlight = s.text
        inFlightQuotes = s.quotes
        replace("", s.copy(sending = true, error = null, quotes = emptyList()))
        Outgoing(s.text.trim(), s.quotes.map { it.id })
    }

    /** The facade took the message (its row is in the timeline): its quotes are gone with it. */
    fun sent() = synchronized(this) {
        inFlight = null
        inFlightQuotes = emptyList()
        flow.update { it.copy(sending = false) }
    }

    /**
     * The send was refused: its text comes back, in front of what was typed since, with why.
     * The reason stays until the user changes the text or sends again.
     */
    fun refused(reason: LocalizedText) = synchronized(this) {
        val taken = inFlight
        inFlight = null
        val now = flow.value
        val quotes = (inFlightQuotes + now.quotes).distinctBy { it.id }
        inFlightQuotes = emptyList()
        val s = now.copy(sending = false, error = reason, quotes = quotes)
        if (taken == null) {
            flow.value = s
        } else {
            replace(if (s.text.isEmpty()) taken else taken + "\n" + s.text, s)
        }
    }

    fun dismissError() = flow.update { it.copy(error = null) }

    /** Under the lock: [text] replaces the field's text (a new version). */
    private fun replace(text: String, from: ComposerState) {
        stale[from.version] = flow.value.text
        while (stale.size > STALE_KEPT) stale.remove(stale.keys.first())
        flow.value = from.copy(text = text, version = from.version + 1, selectionStart = -1, selectionEnd = -1)
    }

    companion object {
        private const val STALE_KEPT = 8

        /** The most messages one reply quotes. */
        const val MAX_QUOTES = DraftRules.MAX_SAVED_QUOTES
    }
}

/**
 * Whose drafts each workspace keeps: they stay through a session the server ended (expiry, a
 * forced logout) and a sign-in again of the same user, and go when another user signs in there.
 */
class DraftOwners {
    private val owners = HashMap<String, String>()

    /** [userId] is signed in at [serverId]: true when the drafts kept there are someone else's. */
    fun signedIn(serverId: String, userId: String): Boolean {
        val before = owners.put(serverId, userId)
        return before != null && before != userId
    }

    fun forget(serverId: String) {
        owners.remove(serverId)
    }
}

object ReplyRules {
    /** How much of a message's text the quote bar shows (the desktop's 80 characters of its first line). */
    const val EXCERPT = 80

    /**
     * Whether [row] may be quoted from a room whose composer is [send]: a sent message with text
     * of the server (not one on its way, failed, only on this device, encrypted, removed or a
     * system message), in a room that takes the user's messages.
     */
    fun canQuote(row: MessageRow, send: SendAvailability?): Boolean =
        send == SendAvailability.ALLOWED &&
            row.delivery == Delivery.Sent &&
            !row.ephemeral &&
            row.body is MessageBody.Rich

    /**
     * The quote of [row] as the composer's bar shows it: the author's user name (else the shown
     * name), and the first line of the text as drawn ([model]), at most [EXCERPT] characters;
     * a message with only a file shows the file's name.
     */
    fun draft(row: MessageRow, model: MessageModel): QuoteDraft {
        val author = row.author.username?.takeIf { it.isNotBlank() } ?: row.author.name
        val line = model.body.orEmpty().firstOrNull { b -> b.runs.any { it.text.isNotBlank() } }
            ?.runs?.joinToString("") { it.text }?.lineSequence()?.firstOrNull { it.isNotBlank() }
            ?: firstName(model.attachments).orEmpty()
        return QuoteDraft(row.id, author, cut(line.trim(), EXCERPT))
    }

    /**
     * The label TalkBack reads for a row's long-press: the one action of its menu, or "More"
     * when the menu holds both ([quotable]: "Quote"; [hasText]: "Copy text").
     */
    fun menuLabel(quotable: Boolean, hasText: Boolean): String = when {
        quotable && hasText -> "room_timeline.more"
        quotable -> "room_timeline.act_quote"
        else -> "room_timeline.act_copy_text"
    }

    private fun firstName(nodes: List<AttachmentNode>): String? = nodes.firstNotNullOfOrNull { node ->
        when (val s = node.shown) {
            is Shown.Picture -> s.name
            is Shown.FileCard -> s.name
            else -> null
        }
    }

    private fun cut(s: String, n: Int): String {
        if (s.length <= n) return s
        val end = if (Character.isHighSurrogate(s[n - 1])) n - 1 else n
        return s.substring(0, end) + "…"
    }
}

/** How much of the room the quote bars above the field may take. */
object QuoteBars {
    /** About one bar's height. */
    const val BAR_DP = 56

    /**
     * The upper bound of the bars' height for a window [windowHeightDp] tall: three bars, one
     * in a low window (landscape). The composer gives them less when the field and the send
     * button need the room (the keyboard up).
     */
    fun maxHeightDp(windowHeightDp: Int): Int = if (windowHeightDp < LOW_WINDOW_DP) BAR_DP else 3 * BAR_DP

    const val LOW_WINDOW_DP = 500
}

object DraftRules {
    /**
     * What of [text] goes into the activity's saved state: at most [MAX_SAVED] characters (the
     * saved state crosses a binder transaction of about 1 MB, which a pasted log could exceed);
     * the whole text stays in memory while the process lives.
     */
    fun forSavedState(text: String?): String? {
        if (text.isNullOrEmpty()) return null
        if (text.length <= MAX_SAVED) return text
        val end = if (Character.isHighSurrogate(text[MAX_SAVED - 1])) MAX_SAVED - 1 else MAX_SAVED
        return text.substring(0, end)
    }

    const val MAX_SAVED = 32_000

    /** The quotes that go into the saved state with the draft: at most [MAX_SAVED_QUOTES]. */
    fun quotesForSavedState(quotes: List<QuoteDraft>): List<QuoteDraft> = quotes.take(MAX_SAVED_QUOTES)

    /** The quotes of a saved state; none when its lists do not match (an older or damaged state). */
    fun quotesFromSavedState(ids: Array<String>?, authors: Array<String>?, excerpts: Array<String>?): List<QuoteDraft> {
        if (ids == null || authors == null || excerpts == null) return emptyList()
        if (ids.size != authors.size || ids.size != excerpts.size) return emptyList()
        return ids.indices.take(MAX_SAVED_QUOTES).map { QuoteDraft(ids[it], authors[it], excerpts[it]) }
    }

    const val MAX_SAVED_QUOTES = 20
}
