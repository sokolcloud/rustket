package io.github.sokolcloud.rustket.decoder

/** Why a picture process went. */
internal sealed interface End {
    /** The app let it go: its screens are hidden, or nothing needed it. */
    data object LetGo : End

    /** The app ended it over [who], which took too long ([late]) or was answered with a lie. */
    data class Blamed(val who: DecoderPolicy.Ticket, val late: Boolean = false) : End

    /** It ended itself and left its mark. */
    data object Marked : End

    /** The system says that it crashed. */
    data object Crashed : End

    /** Nothing says why: the system short of memory, or a crash without a record. */
    data object Unexplained : End
}

/**
 * Which picture is decoded next, and what follows when the process that decodes them ends. Pure:
 * no thread, no Android; [DecoderLink] calls it from its one thread. [now] is a clock in milliseconds.
 *
 * A picture whose process died is tried once more, alone; the second time it is convicted, and
 * nothing hands it over again while the app runs. An end that nothing explains convicts nobody:
 * the second one in a row makes the file rest. Neither follows from the end of a process that had
 * another file before: that one may have harmed it ([DecoderLink] gives a suspect a new one); only
 * [old] versions let a file rest then too. What is known is kept by the file, not by who asked or at
 * which size, in memory only.
 *
 * A picture that comes out well clears its file. One that plays without an end never comes out: what may
 * have been the phone's doing, an end that nothing explains or a limit of time, passes from its file once
 * it has played for [PLAYED_MS] ([played]) and [REST_MS] went by since the last bad end, or since the rest that
 * followed it. So a file that plays for a while and then ends its process, again and again, gets no more than one
 * end in [REST_MS] out of it, as with a rest, after which a tap starts it. A crash, a mark and a lie are the file's
 * own and stay.
 *
 * [old]: Android 8.0 and 8.1, where the system tells nothing of an end: one picture at a
 * time, no second try after an end that nothing explains, and a rest that only a tap ends.
 */
internal class DecoderPolicy(
    private val now: () -> Long,
    private val old: Boolean,
    /** So many run at once. */
    private val parallel: Int = PARALLEL,
) {
    /**
     * One request for the picture of [file] ([FileId]); [asked]: a person tapped for it, which lets it run through a rest
     * once; [front]: a person looks at it alone, so it goes before the others.
     */
    open class Ticket(val file: String, val heavy: Boolean, asked: Boolean, val front: Boolean = false) {
        internal var through = asked
        internal var notBefore = 0L
        internal var startedAt = 0L
        internal var alone = false
    }

    enum class Verdict { CONVICTED, RESTING }

    private class Known {
        var strikes = 0

        /** So many of the [strikes] for taking too long. */
        var late = 0
        var unexplained = false

        /** From when on playing well clears it. */
        var clearsFrom = 0L

        /** Nothing else ran in the process at that end. */
        var alone = false
        var convicted = false

        /** Until when it rests; 0: it does not. */
        var restsUntil = 0L

        val suspect: Boolean get() = strikes > 0 || unexplained || restsUntil != 0L
    }

    private val files = object : LinkedHashMap<String, Known>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Known>): Boolean = size > MAX_FILES
    }
    private val waiting = ArrayList<Ticket>()
    private val running = ArrayList<Ticket>()
    private val badEnds = ArrayDeque<Long>()
    private var slowUntil = 0L
    private var closedUntil = 0L

    /** The same, for processes that die before their first picture. */
    private var emptyUntil = 0L
    private var emptyDeath: Long? = null
    private var hidden = false
    private var hiddenAt: Long? = null

    /** Files something is known of (tests). */
    val known: Int get() = files.size

    fun isConvicted(file: String): Boolean = files[file]?.convicted == true

    fun isSuspect(file: String): Boolean = files[file]?.suspect == true

    /** Nothing explained the last end over it, and nothing ran beside it: the system may have been short of memory for it. */
    fun endedAlone(file: String): Boolean = files[file]?.let { it.unexplained && it.alone } == true

    val hasWaiting: Boolean get() = waiting.isNotEmpty()

    /** Takes [ticket] into the queue; or what is known of its file already. */
    fun admit(ticket: Ticket): Verdict? = verdict(ticket) ?: null.also { waiting += ticket }

    private fun verdict(ticket: Ticket): Verdict? {
        val known = files[ticket.file] ?: return null
        return when {
            known.convicted -> Verdict.CONVICTED
            now() < known.restsUntil && !ticket.through -> Verdict.RESTING
            else -> null
        }
    }

    /** The picture to start now: one a person looks at alone, light ones, heavy ones one by one, then suspects, each alone. */
    fun next(): Ticket? {
        val at = now()
        if (running.size >= (if (old || at < slowUntil) 1 else parallel) || running.any { it.alone }) return null
        val (suspects, others) = waiting.partition { files[it.file]?.suspect == true }
        val heavyRuns = running.any { it.heavy }
        val may = others.filter { !it.heavy || !heavyRuns }
        (may.firstOrNull { it.front } ?: may.firstOrNull { !it.heavy } ?: may.firstOrNull())?.let { return it }
        return if (others.isEmpty() && running.isEmpty()) suspects.firstOrNull { it.notBefore <= at } else null
    }

    fun started(ticket: Ticket) {
        waiting -= ticket
        running += ticket
        ticket.alone = isSuspect(ticket.file)
        ticket.startedAt = now()
    }

    /**
     * [ticket] came back by itself; [well]: with its picture, which clears its file. Whether a
     * rest ended with that.
     */
    fun finished(ticket: Ticket, well: Boolean): Boolean {
        running -= ticket
        val known = files[ticket.file] ?: return false
        if (!well || known.convicted) return false
        files -= ticket.file
        return known.restsUntil != 0L
    }

    /** [ticket], still in the process, has played well for [PLAYED_MS] once more. Whether a rest ended with that. */
    fun played(ticket: Ticket): Boolean {
        val known = files[ticket.file] ?: return false
        if (known.convicted || now() < known.clearsFrom) return false
        val rested = known.restsUntil != 0L
        known.strikes -= known.late
        known.late = 0
        known.unexplained = false
        known.alone = false
        known.restsUntil = 0
        if (!known.suspect) files -= ticket.file
        return rested
    }

    /** Nobody waits for [ticket] any more: it leaves the queue. One in the process runs to its end. */
    fun leave(ticket: Ticket) {
        waiting -= ticket
    }

    fun hidden() {
        hidden = true
        hiddenAt = now()
    }

    fun shown() {
        hidden = false
    }

    /** Whether the app's screens were hidden at any time since [ticket] started. */
    private fun hiddenSince(ticket: Ticket): Boolean = hidden || (hiddenAt ?: return false) >= ticket.startedAt

    /**
     * The process went while it worked on [broken]. All of them are in the queue again afterwards;
     * [settled] gives those that are not to run any more. [fresh]: it never had another file than
     * theirs, one and the same.
     */
    fun ended(why: End, broken: List<Ticket>, fresh: Boolean = true) {
        running -= broken.toSet()
        waiting.addAll(0, broken)
        if (broken.isEmpty() || why == End.LetGo) return
        val at = now()
        // A mark and a crash are judged as they are; anything else a hide explains.
        val struck = when (why) {
            End.Marked, End.Crashed -> broken
            is End.Blamed -> if (hiddenSince(why.who)) return else listOf(why.who)
            else -> emptyList()
        }
        val unexplained = if (why == End.Unexplained) broken.filterNot(::hiddenSince) else emptyList()
        if (struck.isEmpty() && unexplained.isEmpty()) return
        // By how it stood when they ran.
        val atOnce = old || at < slowUntil
        for (file in struck.mapTo(LinkedHashSet()) { it.file }) {
            val known = files.getOrPut(file) { Known() }
            known.strikes++
            if (why is End.Blamed && why.late) known.late++
            known.clearsFrom = maxOf(known.clearsFrom, at + REST_MS)
            if (fresh && (atOnce || known.strikes >= 2)) known.convicted = true
        }
        for ((file, tickets) in unexplained.groupBy { it.file }) {
            val known = files.getOrPut(file) { Known() }
            if (old || known.unexplained && fresh) {
                known.restsUntil = if (old) Long.MAX_VALUE else at + REST_MS
                tickets.forEach { it.through = false }
            } else {
                tickets.forEach { it.notBefore = at + PAUSE_BEFORE_RETRY_MS }
            }
            known.unexplained = true
            known.clearsFrom = maxOf(at, known.restsUntil.takeIf { it != Long.MAX_VALUE } ?: at) + REST_MS
            known.alone = broken.size == 1
        }
        badEnds += at
        while (at - badEnds.first() >= WINDOW_MS) badEnds.removeFirst()
        if (badEnds.size >= SLOW_AFTER) slowUntil = at + SLOW_MS
        if (badEnds.size >= PAUSE_AFTER) closedUntil = maxOf(closedUntil, at + PAUSE_MS)
    }

    /** Takes out of the queue what is convicted or rests by now. */
    fun settled(): List<Pair<Ticket, Verdict>> {
        val out = waiting.mapNotNull { t -> verdict(t)?.let { t to it } }
        waiting -= out.mapTo(HashSet()) { it.first }
        return out
    }

    /** Empties the queue: no process is to be had. */
    fun drain(): List<Ticket> = waiting.toList().also { waiting.clear() }

    /**
     * The process died with nobody in it. That counts for nothing, but two that never finished a
     * picture ([useful] false) within a minute close the way for a while.
     */
    fun endedEmpty(useful: Boolean) {
        if (useful || hidden) return
        val at = now()
        emptyDeath = if (emptyDeath?.let { at - it < WINDOW_MS } == true) {
            emptyUntil = at + CLOSED_MS
            null
        } else {
            at
        }
    }

    /**
     * The app is back or a person tapped: the way that processes which died before their first
     * picture closed is open for one more, whose death closes it again. Whether it was closed so.
     */
    fun reopen(): Boolean {
        val at = now()
        if (at >= emptyUntil) return false
        emptyUntil = 0
        emptyDeath = at
        return true
    }

    /** Until when no picture is decoded at all; 0 or a time that passed: now. */
    val closed: Long get() = maxOf(closedUntil, emptyUntil)

    /** The files whose rest is over by now: they may run again (as suspects). */
    fun rested(): List<String> {
        val at = now()
        return files.filterValues { it.restsUntil in 1..at }.onEach { it.value.restsUntil = 0 }.keys.toList()
    }

    /** When something changes by the clock alone: a suspect's turn, a rest's end, the way open again. */
    fun wakeAt(): Long? {
        val at = now()
        val turns = waiting.map { it.notBefore }.filter { it > at }
        val rests = files.values.map { it.restsUntil }.filter { it in 1 until Long.MAX_VALUE }
        return (turns + rests + listOf(closed).filter { it > at }).minOrNull()
    }

    companion object {
        const val PARALLEL = 3
        const val MAX_FILES = 256
        const val PAUSE_BEFORE_RETRY_MS = 5_000L
        const val REST_MS = 600_000L
        const val PLAYED_MS = 60_000L
        const val WINDOW_MS = 60_000L
        const val SLOW_AFTER = 4
        const val SLOW_MS = 300_000L
        const val PAUSE_AFTER = 10
        const val PAUSE_MS = 30_000L
        const val CLOSED_MS = 300_000L
    }
}
