package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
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

    /** Why `send_text` or `retry_send` refused (thrown), or why a row failed (`Delivery.Failed`). */
    fun failure(error: ErrorInfo): LocalizedText = when (val kind = error.kind) {
        is ErrorKind.MessageTooLong -> text("room_composer.too_long", "max" to kind.max.toString())
        ErrorKind.EncryptionRequired -> text("mobile.composer.encrypted")
        // Refused by the room checks (the header says why) or an empty text.
        ErrorKind.InvalidArgument -> text("mobile.composer.refused")
        ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
        else -> ErrorText.of(error)
    }

    fun failure(e: FfiException): LocalizedText = failure(ErrorText.info(e))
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
    override fun toString(): String = "ComposerState(version=$version, sending=$sending, length=${text.length})"
}

/**
 * The text typed in one room, kept while the process lives (and, for the room on screen, in
 * the activity's saved state). A send takes the text out of the field at once (the user may
 * type on, as on the desktop) and keeps it until the facade answers; a refused send puts it
 * back in front of what was typed since, with the reason. One send at a time: a second tap
 * while one is under way does nothing. Thread-safe.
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

    /**
     * Starts a send in a room that allows it ([send]): the trimmed text to send, or null when
     * there is nothing to send, a send is under way or the room does not take messages. The
     * field empties at once.
     */
    fun begin(send: SendAvailability): String? = synchronized(this) {
        val s = flow.value
        if (send != SendAvailability.ALLOWED || !s.canSend) return null
        inFlight = s.text
        replace("", s.copy(sending = true, error = null))
        s.text.trim()
    }

    /** The facade took the message (its row is in the timeline). */
    fun sent() = synchronized(this) {
        inFlight = null
        flow.update { it.copy(sending = false) }
    }

    /**
     * The send was refused: its text comes back, in front of what was typed since, with why.
     * The reason stays until the user changes the text or sends again.
     */
    fun refused(reason: LocalizedText) = synchronized(this) {
        val taken = inFlight
        inFlight = null
        val s = flow.value.copy(sending = false, error = reason)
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

    private companion object {
        const val STALE_KEPT = 8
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
}
