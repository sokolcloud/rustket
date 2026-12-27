package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Collapsed
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.UserCard
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

// Reports: docs/mobile.md, "Reports and blocks".

/** What a report is about. A person's name is shown in the sheet only: never written out. */
sealed interface ReportTarget {
    /**
     * Message [messageId] of [room] (the menu's "Report": `Room.report_message`), on the handle of
     * the room's timeline or of thread [thread] where the row was shown.
     */
    data class Message(val room: OpenRoom, val thread: OpenThread?, val messageId: String) : ReportTarget {
        override fun toString(): String = "Message"
    }

    /** The author ([name] as the row shows them) of message [messageId] of [room] (the menu's "Report user": `Room.report_author`). */
    data class Author(val room: OpenRoom, val thread: OpenThread?, val messageId: String, val name: String) : ReportTarget {
        override fun toString(): String = "Author"
    }

    /** User [userId] ([name] as their card shows them), from their card (`Account.report_user`). */
    data class User(val userId: String, val name: String) : ReportTarget {
        override fun toString(): String = "User"
    }
}

/** The facade's report calls of one account; tests answer them. */
fun interface ReportCalls {
    /** Files the report of [target] with [description] (`Ok`: filed). */
    suspend fun report(target: ReportTarget, description: String)
}

/** A sentence the sheet says about the last send: always in the error colour; [unsure]: the report may have been filed. */
data class ReportSaid(val text: LocalizedText, val unsure: Boolean = false)

/** How a send ended: [Sent] closes the sheet with its [notice]; [Kept] keeps the sheet and the text and says [said] in it. */
sealed interface ReportEnd {
    data class Sent(val notice: LocalizedText) : ReportEnd

    data class Kept(val said: ReportSaid) : ReportEnd
}

object ReportRules {
    /** From how many characters left the field says how many are left. */
    const val LEFT_FROM = 100

    /** Whether [c] is white space as Rust's `str::trim` counts it (the Unicode `White_Space` property): the facade trims so. */
    fun space(c: Int): Boolean =
        c in 0x09..0x0D || c == 0x20 || c == 0x85 || c == 0xA0 || c == 0x1680 || c in 0x2000..0x200A ||
            c == 0x2028 || c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000

    /** [text] without the white space at its ends, as the facade trims a description. */
    fun trimmed(text: String): String {
        var start = 0
        while (start < text.length) {
            val c = text.codePointAt(start)
            if (!space(c)) break
            start += Character.charCount(c)
        }
        var end = text.length
        while (end > start) {
            val c = text.codePointBefore(end)
            if (!space(c)) break
            end -= Character.charCount(c)
        }
        return text.substring(start, end)
    }

    /** The characters of [text] as the facade counts them: Unicode code points (an emoji of two UTF-16 units is one). */
    fun count(text: String): Int = text.codePointCount(0, text.length)

    /** Whether the facade takes [text] as a description: something is left after trimming, within [max] characters. */
    fun sendable(text: String, max: Int): Boolean {
        val t = trimmed(text)
        return t.isNotEmpty() && count(t) <= max
    }

    /** How many characters are left in a field holding [text], when that is [LEFT_FROM] or fewer; null otherwise. */
    fun left(text: String, max: Int): Int? = (max - count(text)).coerceAtLeast(0).takeIf { it <= LEFT_FROM }

    /**
     * [new] as an edit of [old] within [max] characters (code points, as the facade counts): what
     * the edit put in is cut so that the whole fits, never inside a surrogate pair. Counting the
     * text before it is trimmed, the field never holds what the facade would refuse as too long.
     */
    fun fit(old: String, new: String, max: Int): String = fitted(old, new, max).first

    /**
     * [fit], with where the cursor goes when the edit was cut: right after what was kept of the
     * insertion (null: nothing was cut, the field keeps its own selection).
     */
    fun fitted(old: String, new: String, max: Int): Pair<String, Int?> {
        if (new.length <= max || count(new) <= max) return new to null
        var p = 0
        while (p < old.length && p < new.length && old[p] == new[p]) p++
        var s = 0
        while (s < old.length - p && s < new.length - p && old[old.length - 1 - s] == new[new.length - 1 - s]) s++
        if (p > 0 && Character.isHighSurrogate(new[p - 1])) p--
        if (s > 0 && Character.isLowSurrogate(new[new.length - s])) s--
        val end = new.length - s
        val room = max - count(new.substring(0, p)) - count(new.substring(end))
        if (room < 0) return cut(new, max).let { it to it.length }
        val kept = cut(new.substring(p, end), room)
        return (new.substring(0, p) + kept + new.substring(end)) to p + kept.length
    }

    /** The first [max] characters (code points) of [text]. */
    fun cut(text: String, max: Int): String {
        val n = max.coerceAtLeast(0)
        if (count(text) <= n) return text
        return text.substring(0, text.offsetByCodePoints(0, n))
    }

    /** The target of menu entry [item] for [row] of [room] (thread [thread]); null for the other entries. */
    fun ofMenu(item: MenuItem, room: OpenRoom, thread: OpenThread?, row: MessageRow): ReportTarget? = when (item) {
        MenuItem.REPORT -> ReportTarget.Message(room, thread, row.id)
        // The account reported, as the desktop names it: its user name (an alias or a display name can be anyone's).
        MenuItem.REPORT_USER -> ReportTarget.Author(room, thread, row.id, row.author.username?.takeIf { it.isNotBlank() } ?: row.author.name)
        else -> null
    }

    /** "Report user" on [card]: its account, named by its user name as on the desktop (else its name). */
    fun ofCard(card: UserCard): ReportTarget.User =
        ReportTarget.User(card.userId, card.username.takeIf { it.isNotBlank() } ?: card.name)

    /** The sheet's title: the desktop's "Report message", or "Report Bob". */
    fun title(target: ReportTarget): LocalizedText = when (target) {
        is ReportTarget.Message -> text("room_timeline.report_title")
        is ReportTarget.Author -> userTitle(target.name)
        is ReportTarget.User -> userTitle(target.name)
    }

    /** "Report Bob"; "Report user" for a person known by no name. */
    private fun userTitle(name: String): LocalizedText =
        if (name.isBlank()) text("moderation.act_report_user") else text("moderation.report_user_title", "user" to name)

    /** The desktop's explanation under the title. */
    fun body(target: ReportTarget): LocalizedText =
        if (target is ReportTarget.Message) text("room_timeline.report_body") else text("moderation.report_user_body")

    /** The desktop's sentence of a report filed. */
    fun done(target: ReportTarget): LocalizedText =
        if (target is ReportTarget.Message) text("room_timeline.reported") else text("moderation.user_reported")

    /** The desktop's sentence of a report not filed. */
    fun failed(target: ReportTarget): LocalizedText =
        if (target is ReportTarget.Message) text("room_timeline.report_failed") else text("moderation.report_user_failed")

    /**
     * The notice of [end] (with [error]) when the sheet was closed while its report ran: the text
     * went with the sheet, so "not connected" says only that nothing was sent; a `NotSignedIn`
     * there is the facade's answer at a sign-out, when the request may still reach the server.
     */
    fun notice(end: ReportEnd.Kept, error: Throwable?): LocalizedText = when {
        error is FfiException.NotConnected -> text("mobile.report.not_sent_offline")
        error is FfiException.NotSignedIn -> text("mobile.report.maybe_sent")
        else -> end.said.text
    }

    /**
     * How the report of [target] ended with [error] (null: filed). Only a refusal, a rate limit,
     * `NotConnected`, `NotSignedIn`, a stopped account, the cleartext rule, a room gone and an
     * argument refused mean nothing was sent; `Network`, `Timeout`, `Server`, `Internal` and
     * anything else mean it may have been filed ([ReportSaid.unsure]): the sheet says so and the
     * person decides whether to send again. [sendable]: the text was one the facade takes (an
     * argument refused then means a report of the same target is still being sent).
     */
    fun end(target: ReportTarget, error: Throwable?, sendable: Boolean): ReportEnd {
        if (error == null) return ReportEnd.Sent(done(target))
        val kind = (error as? FfiException)?.let { ErrorText.info(it).kind }
        fun failed(why: LocalizedText) = ReportEnd.Kept(ReportSaid(text("mobile.report.failed_why", "failed" to failed(target), "why" to why)))
        return when {
            kind is ErrorKind.Refused -> failed(ErrorText.refusal(kind.refusal, null))
            kind is ErrorKind.RateLimited -> failed(ErrorText.rateLimited(kind.retryAfterMs))
            kind == ErrorKind.NotConnected -> ReportEnd.Kept(ReportSaid(text("mobile.report.not_connected")))
            kind == ErrorKind.NotSignedIn -> failed(text("mobile.error.not_signed_in"))
            kind == ErrorKind.AccountStopped -> failed(text("mobile.error.account_stopped"))
            kind == ErrorKind.CleartextNotAllowed -> failed(text("mobile.add_server.https_only"))
            kind == ErrorKind.UnknownRoom -> failed(text("mobile.room.closed_gone"))
            kind == ErrorKind.InvalidArgument ->
                ReportEnd.Kept(ReportSaid(if (sendable) text("mobile.report.in_flight") else text("mobile.report.write_first")))
            kind == ErrorKind.Unsupported -> failed(text("mobile.error.internal"))
            else -> ReportEnd.Kept(ReportSaid(text("mobile.report.maybe_sent"), unsure = true))
        }
    }
}

/**
 * The report sheet's state: [target] (null: closed), [text] the description as typed, [busy]
 * while its report is sent, [said] how the last send ended. [over]: the navigation the sheet was
 * opened over (any change closes it).
 */
data class ReportState(
    val target: ReportTarget? = null,
    val text: String = "",
    val busy: Boolean = false,
    val said: ReportSaid? = null,
    val over: NavState? = null,
    val seq: Long = 0,
) {
    val open: Boolean get() = target != null

    // The description is what a person writes about another person: never written out.
    override fun toString(): String = "ReportState(target=$target, length=${text.length}, busy=$busy, said=${said != null}, seq=$seq)"
}

/**
 * The report sheet of one account ("Report" and "Report user" of a message's menu, "Report user"
 * on a card): one at a time, its description typed into the model (a rotation keeps it), sent
 * once per tap in [actionScope] (the app's): closing the sheet does not stop it. Sent: the sheet
 * closes and [post] says so. Refused or not sent: the sheet keeps the text and says why. Not
 * known: the sheet stays with the "may have been sent" line and the person decides.
 *
 * The description lives in memory only, in this model's state while the sheet is open, and in
 * the call while it runs: never logged, saved, or put into a notice or an error text; it goes
 * when the sheet closes. Never sent again by the app.
 */
class ReportModel(
    private val calls: ReportCalls,
    private val actionScope: CoroutineScope,
    /** The facade's bound (`report_max_chars`), in characters. */
    private val max: () -> Int,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var seq = 0L
    private val stateFlow = MutableStateFlow(ReportState())

    val state: StateFlow<ReportState> = stateFlow.asStateFlow()

    /** The bound of the field. */
    fun maxChars(): Int = max()

    /** Opens the sheet for [target] over [over], with an empty text; nothing while a report of the open sheet is being sent. */
    fun open(target: ReportTarget, over: NavState?) = synchronized(lock) {
        if (stateFlow.value.busy) return
        stateFlow.value = ReportState(target = target, over = over, seq = ++seq)
    }

    /** The field's text as the user edits it (fitted to the bound); false when refused (closed, or sending). */
    fun type(text: String): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (!s.open || s.busy) return false
        stateFlow.value = s.copy(text = ReportRules.fit(s.text, text, max()))
        true
    }

    /** Whether "Report" takes a tap now. */
    fun canSend(s: ReportState = stateFlow.value): Boolean = s.open && !s.busy && ReportRules.sendable(s.text, max())

    /** "Report": the text is sent once; the sheet is busy until the answer. */
    fun send() {
        val target: ReportTarget
        val description: String
        val mine: Long
        synchronized(lock) {
            val s = stateFlow.value
            if (!canSend(s)) return
            target = s.target ?: return
            description = s.text
            mine = s.seq
            stateFlow.value = s.copy(busy = true, said = null)
        }
        actionScope.launch {
            val error = try {
                calls.report(target, description)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            // Only the kinds: never the text, never who.
            if (error != null) log("report $target failed: ${error.javaClass.simpleName}")
            val end = ReportRules.end(target, error, ReportRules.sendable(description, max()))
            val shown = synchronized(lock) {
                val s = stateFlow.value
                if (s.seq != mine || !s.open) return@synchronized false
                stateFlow.value = when (end) {
                    is ReportEnd.Sent -> ReportState(seq = s.seq)
                    is ReportEnd.Kept -> s.copy(busy = false, said = end.said)
                }
                true
            }
            when {
                end is ReportEnd.Sent -> post(end.notice)
                !shown && end is ReportEnd.Kept -> post(ReportRules.notice(end, error))
            }
        }
    }

    /** The user dismisses the sheet (Cancel, Back, a tap outside): not while its report is being sent. */
    fun dismiss() = synchronized(lock) {
        if (stateFlow.value.busy) return
        drop()
    }

    /** Closes the sheet whatever it does (its report goes on; how it ends is then said by a notice). */
    fun close() = synchronized(lock) { drop() }

    /**
     * The navigation's collector: closes the sheet unless [stays] says the navigation it was
     * opened over is still the one on screen (read under the lock, against the navigation now).
     */
    fun closeUnless(stays: (NavState?) -> Boolean) = synchronized(lock) {
        val s = stateFlow.value
        if (s.open && !stays(s.over)) drop()
    }

    /** Under [lock]: the text goes with the sheet. */
    private fun drop() {
        if (!stateFlow.value.open) return
        stateFlow.value = ReportState(seq = ++seq)
    }

    override fun toString(): String = "ReportModel(${stateFlow.value})"
}

// Rows of ignored and blocked authors

/** A part of a message's row, as [CollapseRules.parts] decides what is drawn. */
enum class RowPart { HEADER, IN_THREAD, BODY, COLLAPSED_LINE, NOTES, ATTACHMENTS, REACTIONS, THREAD, FAILED }

object CollapseRules {
    /** The desktop's line of a collapsed row. */
    fun line(c: Collapsed): LocalizedText = when (c) {
        Collapsed.IGNORED_AUTHOR -> text("room_timeline.message_ignored")
        Collapsed.BLOCKED_AUTHOR -> text("moderation.message_blocked")
    }

    /** What a tap on the line does, as TalkBack says it. */
    fun action(): LocalizedText = text("mobile.room.show_message")

    /** Why [row] is collapsed now: the facade's mark, unless the user showed it ([shown]). A system message never is. */
    fun collapsed(row: MessageRow, shown: Boolean): Collapsed? =
        row.collapsed?.takeIf { !shown && row.body !is MessageBody.System }

    /**
     * The parts of a (non-system) row drawn: a collapsed one, as on the desktop, keeps its author
     * (avatar, name, time: [RowPart.HEADER] unless [grouped]) and shows the line in place of
     * everything of the message (its text, notes, attachments and their pictures, reactions, the
     * thread's bar and the line of a reply in a thread); a failed send's line stays (the
     * user's own rows are collapsed only if they ignore themselves; the line is their way to retry). [inRoom]: the room's timeline, not a
     * thread's.
     */
    fun parts(row: MessageRow, shown: Boolean, grouped: Boolean, inRoom: Boolean): Set<RowPart> {
        val out = LinkedHashSet<RowPart>()
        val collapsed = collapsed(row, shown) != null
        if (!collapsed && inRoom && row.inThread != null) out += RowPart.IN_THREAD
        if (!grouped) out += RowPart.HEADER
        if (collapsed) {
            out += RowPart.COLLAPSED_LINE
        } else {
            out += RowPart.BODY
            out += RowPart.NOTES
            if (row.attachments.isNotEmpty()) out += RowPart.ATTACHMENTS
            if (row.reactions.isNotEmpty() || row.moreReactions > 0u) out += RowPart.REACTIONS
            if (inRoom && row.thread != null) out += RowPart.THREAD
        }
        if (row.delivery is Delivery.Failed || row.delivery is Delivery.Waiting) out += RowPart.FAILED
        return out
    }
}
