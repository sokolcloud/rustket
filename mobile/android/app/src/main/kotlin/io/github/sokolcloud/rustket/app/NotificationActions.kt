package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.QuickNote
import io.github.sokolcloud.rustket.ffi.QuickRead
import io.github.sokolcloud.rustket.ffi.QuickReply
import io.github.sokolcloud.rustket.ffi.RoomKind
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.withTimeoutOrNull

// "Reply" and "Mark as read" in a notification (docs/mobile.md, Push notifications). Android only.
// What a person types there, and what the ids and names say, reach no log line and no toString().

/**
 * What a notification's buttons act on: it belongs to the whole notification and stands in its
 * extras, so that it outlives the process.
 */
class PushAct(
    val accountId: String,
    /** Whose notification it is: another user who signs in there later neither replies nor marks. */
    val userId: String,
    val roomId: String,
    val threadId: String?,
    /** The last message a push showed, with its sender, its room's kind and name, as the push said them. */
    val messageId: String,
    val sender: String?,
    val roomKind: RoomKind?,
    val roomName: String?,
    /** When it was sent (as its line's [PushLine.at]). */
    val at: Long,
    /** The person's own reply, once one was sent from here. */
    val ownId: String? = null,
    /** "Reply" is offered. */
    val reply: Boolean,
) {
    fun with(reply: Boolean = this.reply, ownId: String? = this.ownId) =
        PushAct(accountId, userId, roomId, threadId, messageId, sender, roomKind, roomName, at, ownId, reply)

    /** What a reply answers. */
    fun toAnswer() = QuickNote(userId, roomId, threadId, messageId, sender, roomKind, roomName)

    /** The last message shown, one of the person's own included. */
    fun toRead() = QuickNote(userId, roomId, threadId, ownId ?: messageId)

    override fun toString(): String = "PushAct(thread=${threadId != null}, reply=$reply)"

    companion object {
        /** The buttons [note] can have, before the account is asked; null: none. */
        fun of(note: PushNote, at: Long): PushAct? {
            if (note.kind == PushNoteKind.PLAIN || note.call) return null
            // A reply whose thread the push did not name: neither place is known.
            if (note.inThread && note.threadId == null) return null
            val reply = note.kind == PushNoteKind.MESSAGE && !note.encrypted && note.roomKind != RoomKind.Omnichannel
            return PushAct(
                accountId = note.accountId ?: return null,
                userId = note.userId ?: return null,
                roomId = note.roomId ?: return null,
                threadId = note.threadId,
                messageId = note.messageId ?: return null,
                sender = note.senderUsername,
                roomKind = note.roomKind,
                roomName = note.roomName,
                at = at,
                reply = reply,
            )
        }

        /**
         * The buttons of a notification that had [before] once [new] joins it: a line without any (a call) changes
         * nothing, one that cannot be replied to takes "Reply" away for as long as the
         * notification stays, and the newest message is the one acted on, whatever comes last.
         */
        fun joined(before: PushAct?, new: PushAct?): PushAct? {
            if (new == null) return before
            if (before == null || before.userId != new.userId) return new
            val newest = if (new.at >= before.at) new else before
            return newest.with(reply = before.reply && new.reply)
        }
    }
}

/** How an action ended, for its notification. */
sealed interface ActionResult {
    /** One line says it; [key] is the app's text, null for the person's own words [own], sent as [id]. */
    class Line(val key: String?, val own: String? = null, val id: String? = null) : ActionResult {
        override fun toString(): String = "Line(${key ?: "sent"})"
    }

    /** The notification goes. */
    data object Goes : ActionResult
}

/** The facade's calls behind the buttons (tests answer them). */
interface QuickCalls {
    suspend fun reply(account: Account, note: QuickNote, text: String, withinMs: Long): QuickReply

    suspend fun read(account: Account, note: QuickNote, withinMs: Long): QuickRead

    suspend fun offered(account: Account, roomId: String, withinMs: Long): Boolean

    companion object {
        val FFI: QuickCalls = object : QuickCalls {
            override suspend fun reply(account: Account, note: QuickNote, text: String, withinMs: Long) =
                account.quickReply(note, text, withinMs.toUInt())

            override suspend fun read(account: Account, note: QuickNote, withinMs: Long) = account.quickRead(note, withinMs.toUInt())

            override suspend fun offered(account: Account, roomId: String, withinMs: Long) = account.replyOffered(roomId, withinMs.toUInt())
        }
    }
}

object ActionRules {
    /** The system gives a broadcast 10 s, the start of a process that it started for it included. */
    const val HOLD_MS = 10_000L

    /** What is left of them for the last post and the system's own way. */
    const val MARGIN_MS = 1_000L

    /** A facade that does not answer in its bound is not waited for longer than this. */
    const val GRACE_MS = 1_000L

    /**
     * The least bound a call is given; below it none is made and a reply's text goes into the message
     * field. A second more than the facade's own least (2 s, `LEAST` in `quick.rs`): the core's start and
     * the account's are waited for within the bound too.
     */
    const val ENOUGH_MS = 3_000L

    /** A broadcast that comes later than this after the app was made did not start the process. */
    const val FRESH_MS = 2_000L

    /** How long a push waits to hear whether its room takes a reply. */
    const val OFFER_MS = 1_000L

    /**
     * What of the system's 10 s was over when a broadcast came: the process's age, [sinceStartMs], when it was
     * started for this very broadcast, else nothing. [ranBefore]: something of the app ran in it before;
     * [sinceMadeMs]: since the app was made.
     */
    fun age(ranBefore: Boolean, sinceStartMs: Long, sinceMadeMs: Long): Long = if (ranBefore || sinceMadeMs > FRESH_MS) 0 else sinceStartMs

    /** The bound of a call when [ageMs] of the 10 s are over; 0: no call is made. */
    fun bound(ageMs: Long): Long = (HOLD_MS - MARGIN_MS - GRACE_MS - ageMs).let { if (it >= ENOUGH_MS) it else 0 }

    /** How long the broadcast is held from now on. */
    fun hold(ageMs: Long): Long {
        val bound = bound(ageMs)
        return if (bound > 0) bound + GRACE_MS else minOf(GRACE_MS, (HOLD_MS - ageMs) / 2).coerceAtLeast(100)
    }

    fun of(reply: QuickReply, text: String): ActionResult = when (reply) {
        is QuickReply.Sent -> ActionResult.Line(null, text, reply.id)
        is QuickReply.Kept -> ActionResult.Line("mobile.push.reply_kept")
        is QuickReply.Unsure -> ActionResult.Line("mobile.push.reply_maybe")
        is QuickReply.Refused -> ActionResult.Line("mobile.push.reply_refused")
        QuickReply.InField -> IN_FIELD
        is QuickReply.NotSent -> NOT_SENT
    }

    fun of(read: QuickRead): ActionResult = when (read) {
        QuickRead.Read, QuickRead.LeftUnread -> ActionResult.Goes
        is QuickRead.Failed -> READ_FAILED
    }

    /** The account is not that user's any more: the notification says so once and goes with it. */
    fun signedOut(error: ErrorInfo): Boolean = error.kind == ErrorKind.NotSignedIn

    val IN_FIELD = ActionResult.Line("mobile.push.reply_in_field")
    val NOT_SENT = ActionResult.Line("mobile.push.reply_not_sent")
    val MAYBE = ActionResult.Line("mobile.push.reply_maybe")
    val LOCKED = ActionResult.Line("mobile.push.reply_locked")
    val READ_FAILED = ActionResult.Line("mobile.push.read_failed")
}

/**
 * Runs what a button asks and ends each press once: with one line in the notification, or with its end.
 * A reply that is running is noted on the device ([PushPrefs.replying]), so that a process that
 * ends meanwhile leaves no notification that waits for ever ([recover]).
 */
class NotificationActions(
    private val calls: QuickCalls,
    private val cancels: PushCancels,
    private val push: PushPlatform,
    /** Whether actions are taken at all (the terms, the age check): [AppCore.fromOutside]. */
    private val open: (String) -> Boolean,
    /** The app is closed by the age check: no notification stays. */
    private val closed: () -> Boolean,
    /** The account once the core has started; null: there is none. */
    private val account: suspend (String) -> Account?,
    /** The text of a reply came into the core's message field of the room or thread. */
    private val inField: (PushAct, String) -> Unit,
    /** Runs what is left of a press once its broadcast has ended, for as long as the process lives. */
    private val later: (suspend () -> Unit) -> Unit,
    private val log: (String) -> Unit,
) {
    /** At the process's start, before anything else is shown: the replies an earlier one left. */
    fun recover() {
        val left = push.prefs.replying()
        if (left.isEmpty()) return
        for (tag in push.shelf.activeTags()) if (PushTap.dataFor(tag) in left) push.answer(tag, null, ActionRules.MAYBE)
        push.prefs.setReplying(emptySet())
    }

    /**
     * Whether the notification of [act] offers a reply; asked before it is shown. Only a "no" takes it away, and
     * then for the notification's whole life: too slow an answer is none (a reply is checked anyway).
     */
    suspend fun offered(act: PushAct): Boolean {
        // The device's token may still bring pushes of a server that was signed out of.
        if (!act.reply || push.prefs.renewPending()) return false
        return try {
            withTimeoutOrNull(ActionRules.OFFER_MS * 2) {
                val a = account(act.accountId) ?: return@withTimeoutOrNull false
                calls.offered(a, act.roomId, ActionRules.OFFER_MS)
            } ?: true
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("push reply: ${e.javaClass.simpleName}")
            true
        }
    }

    /**
     * "Reply" with [text]. Never while the phone is [locked]: who holds a locked phone is not known,
     * and the text goes nowhere.
     */
    suspend fun reply(act: PushAct, text: String, locked: Boolean, boundMs: Long) = run("reply", act, ActionRules.NOT_SENT) { press ->
        val until = System.nanoTime() + boundMs * 1_000_000
        when {
            locked -> ActionRules.LOCKED
            !open("notification reply") || !act.reply || push.prefs.renewPending() -> ActionRules.NOT_SENT
            else -> {
                val hash = PushTap.dataFor(tag(act))
                note(hash, true)
                try {
                    val found = accountWithin(act, left(until))
                    val a = found?.account
                    when {
                        // No time: nothing leaves any more, and the text goes into the field.
                        found == null -> {
                            press.after = { toField(act, text) }
                            ActionRules.IN_FIELD
                        }
                        a == null -> ActionRules.NOT_SENT
                        else -> {
                            // From here on nobody but the facade can say that nothing left.
                            press.late = ActionRules.MAYBE
                            val r = calls.reply(a, act.toAnswer(), text, left(until))
                            if (r == QuickReply.InField) inField(act, text)
                            if (r is QuickReply.NotSent && ActionRules.signedOut(r.error)) cancels.gone(tag(act))
                            ActionRules.of(r, text)
                        }
                    }
                } finally {
                    if (press.after == null) note(hash, false)
                }
            }
        }
    }

    /**
     * Puts [text] into the message field once the account is there: a call without time sends nothing. The
     * reply stays noted until then; the notification says it when the account does not take the text.
     */
    private suspend fun toField(act: PushAct, text: String) {
        val tag = tag(act)
        try {
            if (closed()) return
            val r = try {
                account(act.accountId)?.let { calls.reply(it, act.toAnswer(), text, 0) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("push reply: ${e.javaClass.simpleName}")
                null
            }
            if (r == QuickReply.InField) return inField(act, text)
            cancels.acting(tag)
            cancels.acted(tag, if (r == null) ActionRules.NOT_SENT else ActionRules.of(r, text)) { push.answer(tag, act, it) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("push reply: ${e.javaClass.simpleName}")
        } finally {
            note(PushTap.dataFor(tag), false)
        }
    }

    private class Found(val account: Account?)

    /** The account of [act], or that there is none; null: not known within [ms]. */
    private suspend fun accountWithin(act: PushAct, ms: Long): Found? = withTimeoutOrNull(ms) { Found(account(act.accountId)) }

    /** "Mark as read"; also on a locked phone: it shows nothing. */
    suspend fun read(act: PushAct, boundMs: Long) = run("mark", act, ActionRules.READ_FAILED) {
        val until = System.nanoTime() + boundMs * 1_000_000
        if (!open("notification mark")) {
            ActionRules.READ_FAILED
        } else {
            val found = accountWithin(act, left(until))
            val a = found?.account
            when {
                found == null -> ActionRules.READ_FAILED
                a == null -> ActionResult.Goes
                else -> ActionRules.of(calls.read(a, act.toRead(), left(until)))
            }
        }
    }

    private fun left(until: Long): Long = ((until - System.nanoTime()) / 1_000_000).coerceAtLeast(0)

    /** One press: [late] is what an end from outside or a failure leaves, when nobody hears of the call any more. */
    private class Press(@Volatile var late: ActionResult) {
        /** Runs after the press's own line. */
        @Volatile var after: (suspend () -> Unit)? = null
    }

    private suspend fun run(what: String, act: PushAct, late: ActionResult, body: suspend (Press) -> ActionResult) {
        val tag = tag(act)
        val press = Press(late)
        var result: ActionResult? = null
        cancels.acting(tag)
        try {
            result = body(press)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("push $what: ${e.javaClass.simpleName}")
        } finally {
            val end = if (closed()) ActionResult.Goes else result ?: press.late
            log("push $what ended: ${if (end is ActionResult.Line) (end.key ?: "sent").substringAfterLast('.') else "goes"}")
            cancels.acted(tag, end) { push.answer(tag, act, it) }
            press.after?.let(later)
        }
    }

    private fun note(hash: String, on: Boolean) = synchronized(this) {
        val now = push.prefs.replying()
        push.prefs.setReplying(if (on) now + hash else now - hash)
    }

    private fun tag(act: PushAct) = PushRules.tag(act.accountId, act.roomId, act.threadId)
}

/** The extras of a button's intent, all of them in each: a mutable intent takes no missing one from outside. */
object ActionExtras {
    const val REPLY = "io.github.sokolcloud.rustket.action.PUSH_REPLY"
    const val READ = "io.github.sokolcloud.rustket.action.PUSH_READ"

    /** The typed text ([android.app.RemoteInput]'s key). */
    const val TEXT = "text"

    val KEYS = listOf("account", "user", "room", "thread", "message", "sender", "kind", "name", "at", "own", "reply")
        .map { "io.github.sokolcloud.rustket.extra.ACT_$it" }

    fun of(act: PushAct): Map<String, String> = KEYS.zip(
        listOf(
            act.accountId, act.userId, act.roomId, act.threadId.orEmpty(), act.messageId, act.sender.orEmpty(),
            kinds.entries.firstOrNull { it.value == act.roomKind }?.key.orEmpty(), act.roomName.orEmpty(), act.at.toString(),
            act.ownId.orEmpty(), if (act.reply) "1" else "",
        ),
    ).toMap()

    /** Null for what [of] did not write. */
    fun read(get: (String) -> String?): PushAct? {
        val v = KEYS.map { get(it) ?: return null }
        fun optional(i: Int): String? = v[i].ifEmpty { null }
        for (i in listOf(3, 9)) if (v[i].isNotEmpty() && PushTap.id(v[i]) == null) return null
        return PushAct(
            accountId = PushTap.id(v[0]) ?: return null,
            userId = PushTap.id(v[1]) ?: return null,
            roomId = PushTap.id(v[2]) ?: return null,
            threadId = optional(3),
            messageId = PushTap.id(v[4]) ?: return null,
            sender = optional(5),
            roomKind = if (v[6].isEmpty()) null else kinds[v[6]] ?: return null,
            roomName = optional(7),
            at = v[8].toLongOrNull() ?: return null,
            ownId = optional(9),
            reply = v[10] == "1",
        )
    }

    /** The kinds a push can name (`dto::push`). */
    private val kinds: Map<String, RoomKind> = mapOf(
        "channel" to RoomKind.Channel,
        "private" to RoomKind.Private,
        "direct" to RoomKind.Direct,
        "omnichannel" to RoomKind.Omnichannel,
    )
}
