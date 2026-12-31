package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.ForwardedMessage
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** The sentences of sending. */
object SendText {
    /** Why the composer is replaced by a line; null when the user may send. */
    fun blocked(send: SendAvailability): LocalizedText? = when (send) {
        SendAvailability.Allowed -> null
        is SendAvailability.EncryptionRequired -> EncryptionRules.blockText(send.block)
        is SendAvailability.AskUnencrypted -> EncryptionRules.questionText(send.why)
        SendAvailability.NotJoined -> text("room_composer.block.not_subscribed")
        SendAvailability.Archived -> text("room_composer.block.archived")
        SendAvailability.Muted -> text("room_composer.block.muted")
        SendAvailability.ReadOnly -> text("room_composer.block.read_only")
        SendAvailability.YouBlocked -> text("room_composer.block.you_blocked")
        SendAvailability.BlockedByPartner -> text("room_composer.block.blocked")
    }

    /**
     * Why a send was refused as `EncryptionRequired`: the header's block when it says one, else
     * that the question in the composer's place comes first, else that encryption is not ready
     * (the keys went while the message was on its way: it was not sent, never as plain text).
     */
    fun encryptionRequired(send: SendAvailability?): LocalizedText = when (send) {
        is SendAvailability.EncryptionRequired -> EncryptionRules.blockText(send.block)
        is SendAvailability.AskUnencrypted -> text("mobile.e2e.answer_first")
        else -> text("e2e.composer_unavailable")
    }

    /**
     * Why `send` or `retry_send` refused (thrown), or why a row failed (`Delivery.Failed`).
     * [send]: the room's header now, whose reason a `RoomNotWritable` refusal says; [quoting]:
     * the send quoted messages, which is what an `InvalidArgument` refuses then (the field is
     * never empty when it sends) and what may make a text too long; [quoteNotLoaded]: a quoted
     * message may be above the pages loaded ([QuoteRules.notLoaded]) rather than gone.
     */
    fun failure(
        error: ErrorInfo,
        send: SendAvailability? = null,
        quoting: Boolean = false,
        quoteNotLoaded: Boolean = false,
    ): LocalizedText =
        when (val kind = error.kind) {
            is ErrorKind.MessageTooLong ->
                text(if (quoting) "mobile.composer.too_long_quotes" else "room_composer.too_long", "count" to kind.max.toLong())
            ErrorKind.EncryptionRequired -> encryptionRequired(send)
            ErrorKind.InvalidArgument -> when {
                !quoting -> ErrorText.room(error)
                quoteNotLoaded -> text("mobile.composer.quote_not_loaded")
                else -> text("mobile.composer.quote_unavailable")
            }
            ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
            // A command is not run with quotes: removing them is what lets it run.
            is ErrorKind.Refused ->
                if (kind.refusal == Refusal.COMMAND_NOT_SENT && quoting) text("mobile.composer.command_with_quotes") else ErrorText.refusal(kind.refusal, send)
            else -> ErrorText.passed(error) ?: ErrorText.room(error)
        }

    /**
     * Why a command that `send` left to `run_command` did not end with `Ok` ([e] its error): the
     * text comes back with this. Nothing sent (not connected, a closed room or a released
     * handle: the call never started) says so; a failure that may have come after the server
     * ran it (also a sign-out or the account's end while it ran) says it may have run.
     */
    fun commandFailure(e: Exception, send: SendAvailability?): LocalizedText = when (e) {
        is FfiException.RateLimited, is FfiException.Network, is FfiException.Timeout, is FfiException.Server,
        is FfiException.Internal, is FfiException.NotSignedIn, is FfiException.AccountStopped,
        -> text("mobile.composer.command_may_have_run")
        is FfiException.NotConnected -> text("mobile.composer.command_not_connected")
        // The text's checks passed at `send`: the server refused the parameters.
        is FfiException.InvalidArgument -> text("mobile.composer.command_bad_params")
        is FfiException.UnknownRoom -> text("room_timeline.not_sent")
        // Commands never run in an end-to-end encrypted room; a header that refuses sending says why.
        is FfiException.EncryptionRequired -> when (send) {
            is SendAvailability.EncryptionRequired, is SendAvailability.AskUnencrypted -> encryptionRequired(send)
            else -> text("mobile.e2e.slash_unavailable")
        }
        is FfiException -> failure(e, send)
        else -> text("room_timeline.not_sent")
    }

    /** A text tapped as encrypted ([sealed]) would now go out readable: it is not sent. */
    fun lessSecret(e: FfiException, sealed: Boolean): LocalizedText? =
        text("mobile.composer.less_secret").takeIf { sealed && e is FfiException.Refused && e.refusal == Refusal.ENCRYPTION_CHANGED }

    /**
     * Why a command typed under the closed lock is not run (commands go out readable, so they never run in an
     * encrypted room): that, or that the room is not encrypted any more ([header]).
     */
    fun sealedCommand(header: RoomHeader?): LocalizedText = when {
        EncryptionRules.sealed(header) || header == null -> text("mobile.e2e.slash_unavailable")
        header.send is SendAvailability.EncryptionRequired || header.send is SendAvailability.AskUnencrypted -> encryptionRequired(header.send)
        else -> text("mobile.composer.less_secret")
    }

    /**
     * Why "Retry" of a message was refused: one accepted encrypted never goes out otherwise, also after a yes in the
     * room ([header]). [sealed]: the closed lock was there at the tap.
     */
    fun retryRefused(e: FfiException, header: RoomHeader?, sealed: Boolean = false): LocalizedText {
        lessSecret(e, sealed)?.let { return it }
        val encrypts = header?.encryption?.sending == SendEncryption.ENCRYPTED
        val only = e is FfiException.EncryptionRequired && header?.send == SendAvailability.Allowed && !encrypts
        return if (only) text("mobile.e2e.only_encrypted") else failure(e, header?.send)
    }

    fun failure(
        e: FfiException,
        send: SendAvailability? = null,
        quoting: Boolean = false,
        quoteNotLoaded: Boolean = false,
    ): LocalizedText = failure(ErrorText.info(e), send, quoting, quoteNotLoaded)

    /** Why a quote was not added: one reply quotes at most [Composer.MAX_QUOTES] messages. */
    fun quoteLimit(): LocalizedText = text("mobile.composer.quote_limit", "count" to Composer.MAX_QUOTES)
}

/**
 * A message the composer quotes: its id (what the facade takes), and what the quote bar shows,
 * as the desktop's composer shows it: the author and the start of the text. [tsMs]: when the message
 * was sent; null when it is not known (a state saved by an app that did not keep it). [rid]: the
 * room it is forwarded from ([OpenPick]); null for a message of the composer's own room.
 */
data class QuoteDraft(val id: String, val author: String, val excerpt: String, val tsMs: Long? = null, val rid: String? = null) {
    // The user's data: never in a log line through toString.
    override fun toString(): String = "QuoteDraft(length=${excerpt.length})"
}

/** What a send takes out of the composer. */
data class Outgoing(val text: String, val quotes: List<QuoteDraft>) {
    /** The quoted ids of the room's own messages. */
    val quoting: List<String> = quotes.filter { it.rid == null }.map { it.id }

    /** The messages forwarded from other rooms. */
    val forwarding: List<ForwardedMessage> = quotes.mapNotNull { q -> q.rid?.let { ForwardedMessage(it, q.id) } }

    override fun toString(): String = "Outgoing(length=${text.length}, quotes=${quotes.size})"
}

/**
 * A message being edited in the composer ([Composer.beginEdit]), as the desktop's composer edits
 * one: the field holds the new text, the room's draft and the quotes being composed wait aside
 * ([asideText], [asideQuotes], [asideError]) and come back when the edit ends.
 */
data class Editing(
    val id: String,
    /** The start of the text being replaced (the bar above the field says what is edited). */
    val excerpt: String,
    /** The field differs from the text being replaced: leaving the room asks first. */
    val changed: Boolean = false,
    /** A save has not answered yet: the field is read-only and no second save starts. */
    val saving: Boolean = false,
    /** The save under way ([EditOut.save]): only its answer acts on this edit. */
    val save: Long = 0,
    /** Grows with each "Edit" taken, of the same message too (the field is asked for again); 0: a restored edit. */
    val begun: Long = 0,
    val asideText: String = "",
    val asideQuotes: List<QuoteDraft> = emptyList(),
    val asideError: LocalizedText? = null,
) {
    // The user's data: never in a log line through toString.
    override fun toString(): String = "Editing(changed=$changed, saving=$saving, aside=${asideText.length})"
}

/**
 * The composer of one room as the screen shows it. [version] grows whenever the core replaces
 * the text (a send takes it, a refusal puts it back, a restore, an edit begins or ends): the
 * field is rebuilt from it then.
 */
data class ComposerState(
    val text: String = "",
    val version: Long = 0,
    /** A send of ours has not answered yet: the button is off (the field stays editable). */
    val sending: Boolean = false,
    /** Why the last send (or save) was refused (its text is back in the field). */
    val error: LocalizedText? = null,
    /** The cursor (or the selection) in [text]; -1: at its end. */
    val selectionStart: Int = -1,
    val selectionEnd: Int = -1,
    /** The messages the next send quotes, in the order they were chosen. */
    val quotes: List<QuoteDraft> = emptyList(),
    /** A message being edited: [text] is its new text then. */
    val editing: Editing? = null,
    /** A send waits for older pages that hold a quoted message ([RoomSession.send]). */
    val lookingUp: Boolean = false,
    /** How many failures the field has shown ([ButtonDrawn]). */
    val failures: Long = 0,
) {
    /** What the button beside the field stands for: a press hands over the one it was drawn for. */
    val button: ButtonDrawn get() = ButtonDrawn(editing?.id, failures)

    /**
     * The button sends (something besides white space or a forwarded message, no send under way), or saves an edit
     * (no save under way; an emptied text asks to delete the message, as on the desktop).
     */
    val canSend: Boolean get() = editing?.let { !it.saving } ?: (!sending && (text.isNotBlank() || quotes.any { it.rid != null }))

    /** The room's draft: the field, or what waits aside while a message is edited. */
    val draftText: String get() = editing?.asideText ?: text

    /** The quotes of the draft (aside while a message is edited). */
    val draftQuotes: List<QuoteDraft> get() = editing?.asideQuotes ?: quotes

    /** The selection within [text] (the end of the text when unknown or out of range). */
    fun selection(): Pair<Int, Int> {
        val n = text.length
        if (selectionStart !in 0..n || selectionEnd !in 0..n) return n to n
        return selectionStart to selectionEnd
    }

    // A draft is the user's text: never in a log line through toString.
    override fun toString(): String =
        "ComposerState(version=$version, sending=$sending, length=${text.length}, quotes=${quotes.size}, editing=$editing)"
}

/** What a save takes out of the composer: the message, its new text and what it replaces ([base]; null: whatever is there). */
data class EditOut(val id: String, val text: String, val save: Long = 0, val base: String? = null) {
    override fun toString(): String = "EditOut(length=${text.length})"
}

/** An edit kept in the activity's saved state ([Composer.savedEdit]). [base]: what its save replaces; null: not known. */
data class SavedEdit(val id: String, val text: String, val changed: Boolean, val excerpt: String, val base: String? = null) {
    override fun toString(): String = "SavedEdit(changed=$changed, length=${text.length})"
}

/**
 * The text typed in one room and the messages it quotes, kept while the process lives (and, for
 * the room on screen, in the activity's saved state). A send takes the text and the quotes out
 * of the composer at once (the user may type on, as on the desktop) and keeps them until the
 * facade answers; a refused send puts the text back in front of what was typed since and the
 * quotes before those chosen since, with the reason. One send at a time: a second tap while one
 * is under way does nothing. Thread-safe.
 *
 * A message being edited ([beginEdit]) takes the field until it is saved ([editSaved]) or
 * cancelled ([cancelEdit]); the draft and the quotes wait aside meanwhile, and a send refused
 * then puts its text back there.
 *
 * Every edit says which [ComposerState.version] of the text it was made on: an edit the field
 * made on the text the core just replaced (a key typed between the tap on send and the next
 * frame) brings only what it added, never the replaced text back.
 *
 * Whether a press of the button beside the field counts is decided here alone ([ButtonRules]), for a
 * tap, the keyboard and a screen reader: [begin] and [beginSave] take what the button was drawn for.
 * [clock]: monotonic milliseconds.
 */
class Composer(private val clock: () -> Long = { System.nanoTime() / 1_000_000 }) {
    private val flow = MutableStateFlow(ComposerState())

    /** The texts a field built from an older version may still edit (version to its last text). */
    private val stale = LinkedHashMap<Long, String>()

    /** The text taken by the send under way. */
    private var inFlight: String? = null

    /** The quotes taken by the send under way. */
    private var inFlightQuotes: List<QuoteDraft> = emptyList()

    /** The text the edit replaces (null: not known after a restore, the edit counts as changed). */
    private var editSource: String? = null

    /**
     * The text a save may replace (`edit_source` as the edit began). Null: whatever is there, after a save was
     * refused because of a change made elsewhere, or when it is not known after a restore.
     */
    private var editBase: String? = null

    /** The text a saved state put here that the core had been told of ([restore]). */
    private var restored: String? = null

    /** The words [add] put into an empty field, until the core's draft was read. */
    private var added: String? = null

    /** The draft the core was told last, or gave ([told]). */
    private var told: String? = null

    /** Saves begun ([beginSave]), so that an answer finds its own save. */
    private var saves = 0L

    /** Edits begun ([Editing.begun]). */
    private var begins = 0L

    /** When ([clock]) the field last changed its owner or showed a failure: the button rests from then on. */
    private var changedAt: Long? = null

    val state: StateFlow<ComposerState> = flow.asStateFlow()

    /** The user typed [text] in the field built from version [base], the cursor at [selStart]..[selEnd]. */
    fun edit(text: String, base: Long, selStart: Int = -1, selEnd: Int = -1) = synchronized(this) {
        val s = flow.value
        when {
            // The reason of a refusal stays until the text really changes: the keyboard edits
            // the rebuilt field by itself (its composing region, the cursor) with the same text.
            base == s.version -> if (s.editing?.saving == true) {
                // A save under way: its text stays as it went (the field is read-only then).
                Unit
            } else {
                flow.value = changed(
                    s.copy(
                        text = text,
                        error = s.error.takeIf { text == s.text },
                        selectionStart = selStart,
                        selectionEnd = selEnd,
                    ),
                )
            }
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

    /**
     * The text after a restore (the process was killed with the room open); aside while a message is
     * edited. [told]: the core had this text as the draft when it was saved ([isTold]), so that a
     * longer draft it gives now may be newer ([kept]).
     */
    fun restore(text: String, told: Boolean = false) = synchronized(this) {
        val s = flow.value
        when {
            s.sending -> Unit
            s.draftText.isNotEmpty() -> Unit
            else -> {
                restored = text.takeIf { told }
                putDraft(text, s)
            }
        }
    }

    /**
     * [words] that were meant for this room and did not get there: behind the draft, on a new line
     * (aside while a message is edited). The draft the core keeps goes before them ([kept]).
     */
    fun add(words: String) = synchronized(this) {
        val s = flow.value
        val now = s.draftText
        if (now.isEmpty()) added = words
        putDraft(if (now.isEmpty()) words else "$now\n$words", s)
    }

    /**
     * The draft the core keeps, read as the room opens. It comes into an empty field, before the
     * words that [add] put into an empty one and nobody changed, and in place
     * of a text that a saved state put there ([restore]), nobody changed and the draft holds whole
     * (the saved text was cut, a refused send came back beside it). Over anything else it does
     * nothing: that the core was told of the saved text does not say that the disk has it.
     */
    fun kept(text: String) = synchronized(this) {
        val s = flow.value
        val now = s.draftText
        val late = added
        added = null
        if (s.sending || text.isEmpty() || text == now) return@synchronized
        if (now.isNotEmpty() && now == late) return@synchronized putDraft("$text\n$now", s)
        if (now.isEmpty() || now == restored && now in text) putDraft(text, s)
    }

    /**
     * What another app shared, behind the draft, after the core's was read ([kept]). An edit without a change
     * ends for it; a changed one stays, and the text waits aside with the draft: true then.
     */
    fun share(text: String): Boolean = synchronized(this) {
        flow.value.editing?.let { if (!it.changed && !it.saving) leaveEdit() }
        val s = flow.value
        putDraft(ShareRules.behind(s.draftText, text), s)
        s.editing != null
    }

    /**
     * [text], which the core put behind its draft (a reply typed in a notification), behind the draft here exactly as the core
     * did, a command too: the person typed it and sees it in the field. A send under way keeps its own.
     */
    fun append(text: String) = synchronized(this) {
        val s = flow.value
        val now = s.draftText
        putDraft(if (now.isBlank()) text else "$now\n$text", s)
    }

    /**
     * [text], which the core put in front of its draft (what was written in a thread that is gone), in front of the draft
     * here (aside while a message is edited). A send under way keeps its own, which comes before it when it is refused.
     */
    fun putInFront(text: String) = synchronized(this) {
        val s = flow.value
        val now = s.draftText
        putDraft(if (now.isBlank()) text else "$text\n$now", s)
    }

    /** Whether [text] is what a saved state put here ([restore]) and the core had been told of. */
    fun isRestored(text: String): Boolean = synchronized(this) { restored == text }

    /**
     * [text], the draft here a moment ago, stands in another field now: this one empties. What was typed behind it since
     * is returned, to follow it there. A draft changed otherwise, or a send under way, stays; nothing is returned then.
     */
    fun moved(text: String): String = synchronized(this) {
        val now = flow.value.draftText
        if (flow.value.sending || !now.startsWith(text)) return ""
        clear()
        val more = now.substring(text.trimEnd().length).trimEnd()
        if (text.isBlank() && more.isNotEmpty()) "\n" + more.trimStart() else more
    }

    /** The core has [text] as the draft. */
    fun told(text: String) = synchronized(this) { told = text }

    /** Whether the core has the draft as it is here, for the activity's saved state. */
    val isTold: Boolean get() = synchronized(this) { told == flow.value.draftText }

    /** Under the lock: [text] is the draft: the field, or what waits aside while a message is edited. */
    private fun putDraft(text: String, s: ComposerState) {
        val e = s.editing
        if (e != null) flow.value = s.copy(editing = e.copy(asideText = text)) else replace(text, s)
    }

    /** What was typed here is another user's: all of it goes, also for a screen that holds this composer. */
    fun clear() = synchronized(this) {
        inFlight = null
        inFlightQuotes = emptyList()
        editSource = null
        editBase = null
        restored = null
        added = null
        told = null
        replace("", ComposerState(version = flow.value.version, failures = flow.value.failures))
        stale.clear()
    }

    /** The quotes after a restore, unless the user chose some meanwhile; aside while a message is edited. */
    fun restoreQuotes(quotes: List<QuoteDraft>) = synchronized(this) {
        val s = flow.value
        val e = s.editing
        if (s.sending || quotes.isEmpty()) return@synchronized
        when {
            e != null -> if (e.asideQuotes.isEmpty()) flow.value = s.copy(editing = e.copy(asideQuotes = quotes.distinctBy { it.id }))
            s.quotes.isEmpty() -> flow.value = s.copy(quotes = quotes.distinctBy { it.id })
        }
    }

    /**
     * The next send quotes [quote] too (once: a message chosen again stays where it was). False
     * when it already quotes [MAX_QUOTES] others (what the saved state keeps, so that a restart
     * never drops a quote): the caller says so.
     */
    fun addQuote(quote: QuoteDraft): Boolean = synchronized(this) {
        val s = flow.value
        val quotes = s.draftQuotes
        if (quotes.any { it.id == quote.id }) return true
        // With the quotes of a send in flight: a refusal puts them back next to these.
        if ((inFlightQuotes + quotes).distinctBy { it.id }.size >= MAX_QUOTES) return false
        // While a message is edited the reply waits aside, and so does what it quotes.
        val e = s.editing
        flow.value = if (e != null) s.copy(editing = e.copy(asideQuotes = quotes + quote)) else s.copy(quotes = quotes + quote)
        true
    }

    /** The user cancelled the quote of message [id]. */
    fun removeQuote(id: String) = synchronized(this) {
        flow.update { s -> s.copy(quotes = s.quotes.filterNot { it.id == id }) }
    }

    /**
     * The account's session ended, and with it the core forgot which messages were chosen to be
     * forwarded ([QuoteDraft.rid]): they go, also those waiting aside or in a send under way, since no
     * later send could take them. The text and the room's own quotes stay.
     */
    fun dropForwarded() = synchronized(this) {
        fun own(quotes: List<QuoteDraft>) = quotes.filter { it.rid == null }
        inFlightQuotes = own(inFlightQuotes)
        flow.update { s -> s.copy(quotes = own(s.quotes), editing = s.editing?.let { it.copy(asideQuotes = own(it.asideQuotes)) }) }
    }

    /** Whether a send waits for the pages that hold a quoted message (the composer says so). */
    fun lookingUp(on: Boolean) = synchronized(this) { flow.update { it.copy(lookingUp = on) } }

    /**
     * Message [id] is edited from now on: the field holds [source] (`edit_source`), the draft
     * and the quotes go aside. Editing another message replaces that edit (its changes go, as on
     * the desktop); the same message again changes only [Editing.begun]. False while a save is under way.
     */
    fun beginEdit(id: String, source: String, excerpt: String): Boolean = synchronized(this) {
        val s = flow.value
        val e = s.editing
        if (e?.saving == true) return false
        val begun = ++begins
        if (e?.id == id) {
            flow.value = s.copy(editing = e.copy(begun = begun))
            return true
        }
        val editing = e?.copy(id = id, excerpt = excerpt, changed = false, begun = begun)
            ?: Editing(id, excerpt, begun = begun, asideText = s.text, asideQuotes = s.quotes, asideError = s.error)
        editSource = source
        editBase = source
        replace(source, s.copy(error = null, quotes = emptyList(), editing = editing))
        true
    }

    /** Under the lock: a press of the button [drawn] for that counts ([ButtonRules]). */
    private fun counts(drawn: ButtonDrawn): Boolean = ButtonRules.counts(flow.value.button, drawn, changedAt?.let { clock() - it })

    /**
     * The text to save, or null when no edit is open, a save is under way or the press does not count ([drawn]);
     * the field is read-only until it answers.
     */
    fun beginSave(drawn: ButtonDrawn = state.value.button): EditOut? = synchronized(this) {
        val s = flow.value
        val e = s.editing ?: return null
        if (e.saving || !counts(drawn)) return null
        val n = ++saves
        flow.value = s.copy(editing = e.copy(saving = true, save = n), error = null)
        EditOut(e.id, s.text, n, editBase)
    }

    /** Under the lock: [out] is the save the open edit waits for (a later edit of the same message is not). */
    private fun waitsFor(out: EditOut): Boolean = flow.value.editing?.let { it.saving && it.id == out.id && it.save == out.save } == true

    /** The save [out] went through (or was unchanged): the draft comes back. */
    fun editSaved(out: EditOut) = synchronized(this) {
        if (waitsFor(out)) leaveEdit()
    }

    /**
     * The save [out] did not go through: the text stays, with why ([reason]; null: nothing to say).
     * [changedElsewhere]: the message has another text by now; [reason] says it, and every later save replaces it.
     */
    fun editRefused(out: EditOut, reason: LocalizedText?, changedElsewhere: Boolean = false) = synchronized(this) {
        if (!waitsFor(out)) return@synchronized
        if (changedElsewhere) editBase = null
        val s = flow.value
        val e = s.editing ?: return@synchronized
        flow.value = failed(s.copy(editing = e.copy(saving = false), error = reason))
    }

    /** Under the lock: [s], whose field shows a failure from now on when it has one. */
    private fun failed(s: ComposerState): ComposerState {
        if (s.error == null) return s
        changedAt = clock()
        return s.copy(failures = s.failures + 1)
    }

    /** The user cancelled the edit (or left the room): its text goes, the draft comes back. */
    fun cancelEdit() = synchronized(this) {
        if (flow.value.editing != null) leaveEdit()
    }

    /** Message [id] was deleted from here: an edit of it ends. */
    fun messageDeleted(id: String) = synchronized(this) {
        if (flow.value.editing?.id == id) leaveEdit()
    }

    /**
     * The edit for the activity's saved state: kept only when its text fits whole (a cut text
     * saved would cut the message), with its base where both fit together; null otherwise.
     */
    fun savedEdit(): SavedEdit? = synchronized(this) {
        val s = flow.value
        val e = s.editing ?: return null
        if (s.text.length > DraftRules.MAX_SAVED) return null
        val base = editBase?.takeIf { it.length <= DraftRules.MAX_SAVED - s.text.length }
        SavedEdit(e.id, s.text, e.changed, e.excerpt, base)
    }

    /**
     * An edit after a restore (the process was killed while it was open), unless the user began
     * something meanwhile; the draft and quotes restored before it go aside. Without a base an
     * unchanged text is the source itself; the source of a changed one is not known: its save
     * replaces whatever is there, and the field says so as after a save refused for that.
     */
    fun restoreEdit(saved: SavedEdit) = synchronized(this) {
        val s = flow.value
        if (s.editing != null || s.sending) return@synchronized
        val source = saved.base ?: if (saved.changed) null else saved.text
        editSource = source
        editBase = source
        val editing = Editing(saved.id, saved.excerpt, changed = saved.changed, asideText = s.text, asideQuotes = s.quotes, asideError = s.error)
        val unknown = if (source == null) ErrorText.refusal(Refusal.CHANGED_MEANWHILE, null) else null
        replace(saved.text, s.copy(error = unknown, quotes = emptyList(), editing = editing))
    }

    /** Under the lock: the edit ends, the draft and its quotes come back. */
    private fun leaveEdit() {
        val s = flow.value
        val e = s.editing ?: return
        editSource = null
        editBase = null
        replace(e.asideText, s.copy(quotes = e.asideQuotes, error = e.asideError, editing = null))
    }

    /** Under the lock: [s] with its edit's [Editing.changed] as its text is. */
    private fun changed(s: ComposerState): ComposerState {
        val e = s.editing ?: return s
        val changed = editSource?.let { s.text != it } ?: true
        return if (changed == e.changed) s else s.copy(editing = e.copy(changed = changed))
    }

    /**
     * Starts a send in a room that allows it ([send]): the trimmed text and the quotes to
     * send, or null when there is nothing to send, a send is under way or the room does not take
     * messages, or when the press does not count ([drawn]). The field and the quotes empty at once.
     */
    fun begin(send: SendAvailability, drawn: ButtonDrawn = state.value.button): Outgoing? = synchronized(this) {
        val s = flow.value
        if (send != SendAvailability.Allowed || s.editing != null || !s.canSend || !counts(drawn)) return null
        inFlight = s.text
        inFlightQuotes = s.quotes
        replace("", s.copy(sending = true, error = null, quotes = emptyList()))
        Outgoing(s.text.trim(), s.quotes)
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
        val e = now.editing
        if (e != null) {
            // A message is edited meanwhile: the refused text and quotes go back to the draft aside.
            val quotes = (inFlightQuotes + e.asideQuotes).distinctBy { it.id }
            inFlightQuotes = emptyList()
            val text = when {
                taken == null -> e.asideText
                e.asideText.isEmpty() -> taken
                else -> taken + "\n" + e.asideText
            }
            flow.value = now.copy(sending = false, editing = e.copy(asideText = text, asideQuotes = quotes, asideError = reason))
            return@synchronized
        }
        val quotes = (inFlightQuotes + now.quotes).distinctBy { it.id }
        inFlightQuotes = emptyList()
        val s = failed(now.copy(sending = false, error = reason, quotes = quotes))
        if (taken == null) {
            flow.value = s
        } else {
            replace(if (s.text.isEmpty()) taken else taken + "\n" + s.text, s)
        }
    }

    fun dismissError() = synchronized(this) { flow.update { it.copy(error = null) } }

    /** Under the lock: [text] replaces the field's text (a new version). */
    private fun replace(text: String, from: ComposerState) {
        stale[from.version] = flow.value.text
        while (stale.size > STALE_KEPT) stale.remove(stale.keys.first())
        if (from.editing?.id != flow.value.editing?.id) changedAt = clock()
        flow.value = changed(from.copy(text = text, version = from.version + 1, selectionStart = -1, selectionEnd = -1))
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

    /** Whose drafts are kept at [serverId]; null when nobody signed in there yet. */
    fun of(serverId: String): String? = owners[serverId]

    /**
     * A saved state holds drafts of [userId] at [serverId]: whether they may come back. Not when it
     * does not say whose they are, nor when another user is signed in there by now; one who signs
     * in later ends them as any other's ([signedIn]).
     */
    fun restores(serverId: String, userId: String?): Boolean =
        userId != null && owners.getOrPut(serverId) { userId } == userId

    fun forget(serverId: String) {
        owners.remove(serverId)
    }
}

object ReplyRules {
    /** How much of a message's text the quote bar shows (the desktop's 80 characters of its first line). */
    const val EXCERPT = 80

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
        return QuoteDraft(row.id, author, cut(line.trim(), EXCERPT), row.tsMs)
    }

    /** The label TalkBack reads for a row's long-press, which opens its menu: "More". */
    const val MENU_LABEL = "room_timeline.more"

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

    /**
     * Worst case in the saved state: four texts of this size (the room's draft and edit, the
     * thread's draft and edit, an edit with its base), about 256 KB as UTF-16, besides the quotes' excerpts.
     */
    const val MAX_SAVED = 32_000

    /**
     * The quotes that go into the saved state with the draft: at most [MAX_SAVED_QUOTES], none of a
     * forwarded message (the core forgets with the process what was chosen).
     */
    fun quotesForSavedState(quotes: List<QuoteDraft>): List<QuoteDraft> = quotes.filter { it.rid == null }.take(MAX_SAVED_QUOTES)

    /** The times of [quotes] for the saved state, [NO_TIME] where it is not known. */
    fun quoteTimesForSavedState(quotes: List<QuoteDraft>): LongArray = LongArray(quotes.size) { quotes[it].tsMs ?: NO_TIME }

    /**
     * The quotes of a saved state; none when its lists do not match (an older or damaged state).
     * Without [times], or with another number of them, the quotes come back with no time known.
     */
    fun quotesFromSavedState(
        ids: Array<String>?,
        authors: Array<String>?,
        excerpts: Array<String>?,
        times: LongArray?,
    ): List<QuoteDraft> {
        if (ids == null || authors == null || excerpts == null) return emptyList()
        if (ids.size != authors.size || ids.size != excerpts.size) return emptyList()
        return ids.indices.take(MAX_SAVED_QUOTES).map { i ->
            val time = times?.takeIf { it.size == ids.size }?.get(i)
            QuoteDraft(ids[i], authors[i], excerpts[i], time.takeIf { it != NO_TIME })
        }
    }

    private const val NO_TIME = Long.MIN_VALUE

    const val MAX_SAVED_QUOTES = 20
}
