package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.UploadsSummary
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The files being sent, for the line that shows them: how many, and the whole [percent] of their bytes (null: not known yet). */
data class UploadShown(val count: Int, val percent: Int?)

/** Files that failed while the app was in the background: how many (null: perhaps one) and the room of the last (null: not known). */
data class UploadsFailed(val count: Int?, val target: PushTarget?)

/** What a started hold does: [run], or end at once; [sayMaybe]: an earlier process was sending and died, what became of its files is not known. */
data class JobStart(val run: Boolean, val sayMaybe: Boolean)

/**
 * What keeps the process running while files are sent, and the notifications that go with it.
 * Called with the keeper's lock held: an implementation returns soon and holds no lock of its
 * own while it calls the keeper.
 */
interface UploadHold {
    /** Asks the system to keep the process; false when it refused. Allowed only from a visible app or right after it. */
    fun begin(): Boolean

    /** The hold's line shows [shown]. */
    fun update(shown: UploadShown)

    /** Nothing is sent any more: the process may die right after it. */
    fun end()

    /** Says that files were not sent. */
    fun showFailed(failed: UploadsFailed)

    /** The app is on the screen: what [showFailed] said in this process goes. */
    fun clearFailed()

    companion object {
        /** No hold: a file goes on only while the system leaves the process alone (Android 13 and earlier, tests). */
        val NONE: UploadHold = object : UploadHold {
            override fun begin() = false

            override fun update(shown: UploadShown) = Unit

            override fun end() = Unit

            override fun showFailed(failed: UploadsFailed) = Unit

            override fun clearFailed() = Unit
        }
    }
}

/** An account's uploads, as the keeper reads them. */
interface UploadSource {
    val serverId: String

    /** `Account.uploads_summary` (answers at once). */
    fun summary(): UploadsSummary

    /** `Account.cancel_uploads`. */
    suspend fun cancel()

    companion object {
        fun of(serverId: String, account: Account): UploadSource = object : UploadSource {
            override val serverId = serverId

            override fun summary() = account.uploadsSummary()

            override suspend fun cancel() = account.cancelUploads()
        }
    }
}

/**
 * Holds the process ([hold]) while an account has unfinished uploads: from the state that
 * counts the first to [END_DELAY_MS] after the last. It only reads the facade's counts: it
 * starts and stops no transfer, but for the person's Cancel ([cancelAll]). Files that fail
 * while the app is in the background are said once nothing is sent any more.
 *
 * An account is read only between [accountOpened] and [accountGone], under the lock: never a
 * closed one.
 */
class UploadKeeper(
    private val scope: CoroutineScope,
    private val hold: UploadHold,
    private val log: (String) -> Unit,
    private val wait: suspend (Long) -> Unit = ::delay,
) {
    private enum class State { IDLE, HELD, ENDING }

    private class Member {
        /** `AccountSnapshot.uploads_active`. */
        var active = 0

        /** The failures read last: they only grow while the account is open. */
        var failures = 0uL

        /** The last numbers of this hold, and the bytes of the files that left them. */
        var sent = 0uL
        var total = 0uL
        var finished = 0uL
    }

    private val lock = Any()
    private val members = LinkedHashMap<UploadSource, Member>()
    private var state = State.IDLE

    /** Counts the holds and the ends begun: a wait that finds another value is over. */
    private var holds = 0
    private var ends = 0
    private var visible = false

    /** The app is closed ([close]): the process is not held, and a sheet hands over no more files ([SendSheet]). */
    @Volatile
    var closed = false
        private set

    /** The system stopped the hold and may start it again later: nothing keeps the process now. */
    private var stopped = false
    private var shown: UploadShown? = null

    /** Failures since the app left the screen, the last one's place, and whether some are not said yet. */
    private var failed = 0
    private var failedAt: PushTarget? = null
    private var unsaid = false

    /** How often the person cancelled everything: a loop that hands over files stops when it changes ([SendSheet]). */
    @Volatile
    var cancels = 0
        private set

    fun accountOpened(source: UploadSource) = synchronized(lock) {
        members[source] = Member()
    }

    /** The account's state counts [active] unfinished uploads. Nothing for an account that is gone. */
    fun accountActive(source: UploadSource, active: Int): Unit = synchronized(lock) {
        val member = members[source] ?: return
        val same = member.active == active
        member.active = active
        changed(same)
    }

    /** Before the account is closed: it is read no more. */
    fun accountGone(source: UploadSource): Unit = synchronized(lock) {
        members.remove(source) ?: return
        changed(same = false)
    }

    /** The app left the screen: from now on failures are said; a hold that was refused is asked for once more. */
    fun toBackground() = synchronized(lock) {
        visible = false
        readFailures()
        failed = 0
        failedAt = null
        unsaid = false
        if (state == State.IDLE && active() > 0) begin()
    }

    /** The app is on the screen: its rooms show what failed. */
    fun toForeground() = synchronized(lock) {
        visible = true
        hold.clearFailed()
    }

    /**
     * The age check closed the app: until [open] nothing holds the process and no file is
     * accepted. One accepted before is not cancelled, since its copy may be the only one: it goes
     * on while the system leaves the process alone, or waits as failed in its room.
     */
    fun close() = synchronized(lock) {
        closed = true
        if (state != State.IDLE) finish()
        hold.clearFailed()
    }

    /** The app is open again. */
    fun open() = synchronized(lock) {
        closed = false
        if (state == State.IDLE && active() > 0) begin()
    }

    /** The person's Cancel: every unfinished upload of every account, and the files a sheet has not handed over yet. */
    fun cancelAll() {
        val sources = synchronized(lock) {
            // Before the calls: a file accepted after them is withdrawn by its sheet.
            cancels++
            members.keys.toList()
        }
        for (source in sources) {
            scope.launch { cancel(source) }
        }
    }

    /**
     * The unfinished uploads of account [serverId] once more: a file was accepted after the
     * person's Cancel, and its room, which could cancel it alone, is closed.
     */
    suspend fun cancelAgain(serverId: String) {
        for (source in synchronized(lock) { members.keys.filter { it.serverId == serverId } }) cancel(source)
    }

    private suspend fun cancel(source: UploadSource) = try {
        source.cancel()
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        // An account that has stopped has nothing left to cancel.
        log("cancel uploads: ${e.javaClass.simpleName}")
    }

    /** The system started the hold; [ownProcess]: this process asked for it. */
    fun jobStarted(ownProcess: Boolean): JobStart = synchronized(lock) {
        stopped = false
        JobStart(run = state != State.IDLE, sayMaybe = !ownProcess && !closed)
    }

    /**
     * The system stopped the hold (no network, too long, too hot); true: it is to start it again.
     * Not once nothing is sent any more: a swiped app's process dies here, and a hold started
     * again in a new one would say that a file may not have been sent.
     */
    fun jobStopped(): Boolean = synchronized(lock) {
        stopped = state != State.IDLE
        if (state == State.ENDING) finish()
        stopped
    }

    internal val held: Boolean get() = synchronized(lock) { state != State.IDLE }

    private fun active(): Long = members.values.sumOf { it.active.toLong() }

    private fun changed(same: Boolean) {
        if (active() > 0) {
            if (state == State.ENDING) state = State.HELD
            if (state == State.IDLE && !same) begin()
            return
        }
        sayFailures()
        if (state != State.HELD) return
        if (stopped) {
            finish()
            return
        }
        state = State.ENDING
        val end = ++ends
        scope.launch {
            // A sheet sends its files one after another: they share one hold.
            wait(END_DELAY_MS)
            synchronized(lock) { if (state == State.ENDING && ends == end) finish() }
        }
    }

    private fun begin() {
        if (closed || !hold.begin()) return
        state = State.HELD
        stopped = false
        shown = null
        for (m in members.values) {
            m.sent = 0uL
            m.total = 0uL
            m.finished = 0uL
        }
        read()
        val mine = ++holds
        scope.launch {
            while (true) {
                wait(POLL_MS)
                synchronized(lock) {
                    if (state == State.IDLE || holds != mine) return@launch
                    read()
                }
            }
        }
    }

    private fun finish() {
        // First: the end of the hold may be the end of the process.
        sayFailures()
        state = State.IDLE
        stopped = false
        hold.end()
    }

    private fun sayFailures() {
        readFailures()
        if (visible || closed || !unsaid) return
        unsaid = false
        hold.showFailed(UploadsFailed(failed, failedAt))
    }

    private fun readFailures() {
        for ((source, member) in members) summary(source)?.let { note(source, member, it) }
    }

    /** Null when the facade fails to say: what it said last stays. */
    private fun summary(source: UploadSource): UploadsSummary? = try {
        source.summary()
    } catch (e: Exception) {
        log("uploads summary: ${e.javaClass.simpleName}")
        null
    }

    private fun note(source: UploadSource, member: Member, summary: UploadsSummary) {
        val grown = if (summary.failures > member.failures) summary.failures - member.failures else 0uL
        member.failures = summary.failures
        if (grown == 0uL) return
        failed += grown.toInt()
        failedAt = summary.lastFailure?.let { PushTarget(source.serverId, it.rid, it.tmid) }
        unsaid = true
    }

    /** Reads every account once and shows what changed. */
    private fun read() {
        var count = 0L
        var sent = 0uL
        var total = 0uL
        var known = 0uL
        for ((source, m) in members) {
            val s = summary(source) ?: continue
            note(source, m, s)
            // A file that ends takes its bytes out of both numbers: they are kept as sent.
            m.finished += maxOf(less(s.total, m.total), less(s.sent, m.sent))
            m.sent = s.sent
            m.total = s.total
            count += s.active.toLong()
            known += s.total
            sent += s.sent + m.finished
            total += s.total + m.finished
        }
        if (count == 0L) return
        val before = shown?.percent
        // A file still being checked has no size yet: what was shown stays.
        val now = if (known == 0uL) null else (sent.toDouble() / total.toDouble() * 100).toInt().coerceIn(0, 100)
        val next = UploadShown(count.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), if (now == null || before == null) now ?: before else maxOf(now, before))
        if (next == shown) return
        shown = next
        hold.update(next)
    }

    /** How much [now] is below [before]. */
    private fun less(now: ULong, before: ULong): ULong = if (now < before) before - now else 0uL

    companion object {
        const val END_DELAY_MS = 1000L
        const val POLL_MS = 1000L
    }
}
