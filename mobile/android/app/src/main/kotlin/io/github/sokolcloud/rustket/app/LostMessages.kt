package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.KeptMessage
import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull

/** The facade's calls behind [LostMessages] (tests answer them). */
interface KeptCalls {
    /** `Account.kept_messages`. */
    suspend fun kept(): List<KeptMessage>

    /** `Account.state`: the newest one, which the app's own flow may lag behind. */
    fun state(): AccountSnapshot

    companion object {
        fun of(account: Account): KeptCalls = object : KeptCalls {
            override suspend fun kept() = account.keptMessages()

            override fun state() = account.state()
        }
    }
}

/**
 * Says, once each, which messages of an account were not sent because their room went (deleted,
 * the user removed): one sentence per room. The facade is asked when its `kept_revision` is higher
 * than it was before the last question ([look]), one question at a time, so that no answer comes
 * after a newer one; a question that failed is not repeated before the next rise. What was said is
 * remembered by message id while the account is in the process, and written nowhere.
 *
 * Not said: a room ended by the user's own act here ([begin], [end]), and an answer that comes
 * when the account is signed out, being signed out or removed, or has another user.
 */
class LostMessages(
    private val calls: KeptCalls,
    /** The user is signing out or deleting the account. */
    private val leaving: () -> Boolean,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    /** The messages of every answer that counts ([look]); called under the lock. */
    private val kept: (List<KeptMessage>) -> Unit = {},
) {
    /** Held over a question. */
    private val turn = Mutex()

    /** Guards what is below; never held over a call of the facade. */
    private val lock = Any()
    private var closed = false

    /** `kept_revision` before the last question, and whether that question was answered. */
    private var asked = 0uL
    private var answered = true
    private var questions = 0L
    private val said = HashSet<String>()

    /** The question whose answer last had a room said. */
    private val told = HashMap<String, Long>()

    /** The rooms the user is ending, those of them whose lost messages wait for how that goes, and those it ended. */
    private val own = HashSet<String>()
    private val held = MutableStateFlow(emptySet<String>())
    private val ended = HashSet<String>()

    /** Asks if there may be something new, and says it; returns once every state published before the call is covered. */
    suspend fun look(): Unit = turn.withLock {
        // The facade publishes what went with these before it answers the act.
        val settled = synchronized(lock) { ended.toSet() }
        try {
            val before = calls.state()
            val question = synchronized(lock) {
                if (before.keptRevision <= asked && held.value.all { it in own }) {
                    if (answered) ended -= settled
                    return
                }
                asked = maxOf(asked, before.keptRevision)
                answered = false
                held.value = emptySet()
                ++questions
            }
            val list = calls.kept()
            // Read after the answer: it says whose the answer is (docs/mobile.md, `kept_messages`).
            val after = calls.state()
            synchronized(lock) {
                answered = true
                val user = before.me?.userId
                val same = KeyRules.signedIn(after.phase) && (user == null || user == after.me?.userId)
                if (same && !closed && !leaving()) {
                    sayNew(list, question)
                    kept(list)
                }
                ended -= settled
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("kept messages not read: ${e.javaClass.simpleName}")
        }
    }

    private fun sayNew(kept: List<KeptMessage>, question: Long) {
        for ((rid, lost) in kept.filter { it.roomGone && it.id !in said }.groupBy { it.rid }) {
            if (rid in own) {
                held.value += rid
                continue
            }
            said += lost.map { it.id }
            if (rid in ended) continue
            told[rid] = question
            post(sentence(lost.firstNotNullOfOrNull { m -> m.roomName?.takeIf { it.isNotEmpty() } }))
        }
    }

    /** The moment a room opens, for [saidSince]. */
    fun mark(): Long = synchronized(lock) { questions }

    /** Whether the end of room [rid] was said here since [mark], also by what the facade knows only now. */
    suspend fun saidSince(rid: String, mark: Long): Boolean {
        look()
        return synchronized(lock) { (told[rid] ?: 0) > mark }
    }

    /** The user begins to leave or delete room [rid]. */
    fun begin(rid: String) {
        synchronized(lock) { own += rid }
    }

    /** Whether room [rid], which the user is ending, goes with a lost message within [ms]. */
    suspend fun awaitHeld(rid: String, ms: Long): Boolean = withTimeoutOrNull(ms) { held.first { rid in it } } != null

    /** The act of [begin] is over; [byUser]: it ended the room. A [look] has to follow. */
    fun end(rid: String, byUser: Boolean) {
        synchronized(lock) {
            own -= rid
            if (byUser) ended += rid
        }
    }

    /** The account is gone from the app: nothing more is said. */
    fun close() {
        synchronized(lock) { closed = true }
    }

    companion object {
        /** What is said of a room called [name] that went with a message; without a name what is said of any room that went. */
        fun sentence(name: String?): LocalizedText =
            if (name == null) text("mobile.room.closed_gone") else text("mobile.room.left_gone", "room" to name)
    }
}
