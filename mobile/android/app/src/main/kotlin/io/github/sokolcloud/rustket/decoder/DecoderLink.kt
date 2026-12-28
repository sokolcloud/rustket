package io.github.sokolcloud.rustket.decoder

import java.nio.ByteBuffer
import java.util.concurrent.Executor
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** What became of a picture. */
internal sealed interface Decoded<out T> {
    data class Picture<T>(val picture: T) : Decoded<T>

    /** It cannot be shown: not decodable, or the picture process ended over it twice. */
    data object Cannot : Decoded<Nothing>

    /** Not now: the process ended over [file] and nothing says why. A person's tap runs it once more. */
    data class Resting(val file: String) : Decoded<Nothing>

    /** No picture process is to be had ([PictureDecoder.available]). */
    data object NoDecoder : Decoded<Nothing>

    /** Something of the app's own was missing; may pass. */
    data object Passing : Decoded<Nothing>
}

/**
 * The way to the picture process: starts it when a picture needs it, hands the pictures over as
 * [DecoderPolicy] says, and lets it go when its time is up, when nothing needed it for [idleMs],
 * and when the app's screens are hidden. All state lives on [loop]; the conversations run on [threads].
 */
internal class DecoderLink<T : Any>(
    private val system: DecoderSystem<*>,
    private val loop: Loop,
    private val threads: Executor,
    private val idleMs: Long,
    private val log: (String) -> Unit,
    /** [available] changed. */
    private val changed: () -> Unit,
    /** A file that rested may run again. */
    private val restEnded: (String) -> Unit,
    parallel: Int = DecoderPolicy.PARALLEL,
) {
    class Job<T : Any>(
        file: String,
        val request: PictureRequest,
        /** How long it may still run once its caller went; null: to its end. */
        val lastMs: Long?,
        private val free: (T) -> Unit,
        /** Whether it came out so well that nothing is held against its file any more. */
        val well: (T) -> Boolean = { true },
        private val answer: (Decoded<T>) -> Unit,
        val talk: (Line) -> Ended<T>,
    ) : DecoderPolicy.Ticket(file, request.heavy, request.asked, request.front) {
        /** Its caller went. */
        internal var left = false
        private var answered = false

        internal fun finish(result: Decoded<T>) {
            if (!left && !answered) answer(result) else (result as? Decoded.Picture)?.let { free(it.picture) }
            answered = true
        }

        internal fun free(ended: Ended<T>) {
            (ended as? Ended.Done)?.let { free(it.picture) }
        }
    }

    private inner class Starting(val since: Long) {
        var bound: DecoderSystem.Bound? = null
        var timer: Loop.Timer? = null
    }

    private inner class Child(val bound: DecoderSystem.Bound, val remote: Remote, val pid: Int, val since: Long, val mark: DecoderSystem.PipeEnd) {
        val running = LinkedHashMap<Job<T>, Line>()

        /** What it had in hand when it ended, or did not bring to an end. */
        val broken = ArrayList<Job<T>>()

        /** Every file it was handed. */
        val files = HashSet<String>()

        /** It finished a picture, or said of one that it cannot. */
        var useful = false
        var why: End? = null

        /** A call broke off: it is dying, or lies. */
        var doubtful = false
        var known = false
        var stuck: Loop.Timer? = null
    }

    private val policy = DecoderPolicy(loop::now, system.old, parallel)
    private val ids = java.util.concurrent.atomic.AtomicInteger()
    private val buffers = ThreadLocal<ByteBuffer>()

    private var starting: Starting? = null
    private var child: Child? = null
    private var judged: Child? = null

    /** The last start failed; [tries]: how many since the app came to the screen. */
    private var noStart = false
    private var tries = 0

    /** Threads given up that are still away. */
    private var stuckThreads = 0

    /** The policy had closed the way at the last [review]. */
    private var paused = false
    private var restart: Loop.Timer? = null
    private var idle: Loop.Timer? = null
    private var wake: Loop.Timer? = null

    private val gate = Any()

    @Volatile
    private var shown = false

    @Volatile
    private var blocked = false
    private val availableFlow = MutableStateFlow(false)

    /** Whether a picture handed over now is decoded: the app is on the screen and the process can be had. */
    val available: StateFlow<Boolean> = availableFlow.asStateFlow()

    fun now(): Long = loop.now()

    /** Conversations begun, and the process of the last one (tests). */
    @Volatile
    var sessions = 0
        private set

    @Volatile
    var pid = 0
        private set

    /** How many processes ended by themselves or over a picture, and the last reason (tests). */
    @Volatile
    var ends = 0
        private set

    @Volatile
    var lastEnd: End? = null
        private set

    fun submit(job: Job<T>) = loop.post {
        if (job.left) return@post
        if (!availableFlow.value) return@post job.finish(Decoded.NoDecoder)
        policy.admit(job)?.let { return@post job.finish(answer(job, it)) }
        pump()
    }

    /**
     * The caller of [job] went: it leaves the queue, or its picture is freed when it comes. The one a person
     * looked at may take long: after [Job.lastMs] more its process goes, and what else ran there runs again.
     */
    fun leave(job: Job<T>) = loop.post {
        job.left = true
        policy.leave(job)
        val c = child
        if (job.lastMs == null || c == null || job !in c.running) return@post
        if (job.lastMs == 0L) end(c, End.LetGo) else loop.later(job.lastMs) { if (job in c.running) end(c, End.LetGo) }
    }

    /** A picture may follow soon: the process starts beside its download. */
    fun expect() = loop.post {
        if (availableFlow.value && judged == null) {
            start()
            rest()
        }
    }

    /** A person asked for a picture while none can be had: a start that failed is tried again, and so is a process after those that died at once. */
    fun asked() = loop.post {
        if (!shown) return@post
        if (policy.reopen()) review()
        if (noStart) start()
    }

    fun shown() {
        turn { shown = true }
        loop.post {
            if (!shown) return@post
            policy.shown()
            tries = 0
            if (policy.reopen()) review()
            if (noStart) start()
            pump()
        }
    }

    fun hidden() {
        turn { shown = false }
        loop.post {
            policy.hidden()
            if (shown) return@post
            restart?.cancel()
            starting?.let(::abandon)
            fail()
            val c = child ?: return@post
            if (c.running.isEmpty()) end(c, End.LetGo) else loop.later(LAST_MS) { if (!shown) end(c, End.LetGo) }
        }
    }

    /** [change]s what [available] rests on; a change of it is told once. */
    private fun turn(change: () -> Unit) {
        synchronized(gate) {
            change()
            val now = shown && !blocked
            if (availableFlow.value == now) return
            availableFlow.value = now
        }
        changed()
    }

    // From here on everything runs on the loop.

    private fun review() {
        val dead = stuckThreads >= MAX_STUCK
        paused = policy.closed > loop.now()
        val before = blocked
        val now = dead || paused || noStart
        turn { blocked = now }
        if (before != now) log("picture decoder: " + if (!now) "back" else if (paused || dead) "paused" else "no connection")
        if (!availableFlow.value) fail()
        wakeLater()
    }

    private fun wakeLater() {
        wake?.cancel()
        val now = loop.now()
        // The way may be open again and nobody has seen it yet: whoever cancels that timer sets it anew.
        val at = if (paused && policy.closed <= now) now else policy.wakeAt()
        wake = at?.let { loop.later((it - now).coerceAtLeast(0)) { wakened() } }
    }

    private fun wakened() {
        policy.rested().forEach(restEnded)
        review()
        pump()
    }

    /** Nothing that waits is decoded now. */
    private fun fail() = policy.drain().forEach { job(it).finish(Decoded.NoDecoder) }

    @Suppress("UNCHECKED_CAST")
    private fun job(ticket: DecoderPolicy.Ticket): Job<T> = ticket as Job<T>

    private fun answer(ticket: DecoderPolicy.Ticket, verdict: DecoderPolicy.Verdict): Decoded<T> = when (verdict) {
        DecoderPolicy.Verdict.CONVICTED -> Decoded.Cannot
        DecoderPolicy.Verdict.RESTING -> Decoded.Resting(ticket.file)
    }

    // The start.

    private fun start() {
        if (starting != null || child != null || stuckThreads >= MAX_STUCK) return
        restart?.cancel()
        val s = Starting(system.wallClock())
        starting = s
        s.timer = loop.later(START_MS) { failed(s) }
        s.bound = system.bind(object : DecoderSystem.Events {
            override fun connected(remote: Remote) = loop.post { if (starting === s) greet(s, remote) }

            override fun gone() = loop.post {
                if (starting === s) failed(s) else child?.takeIf { it.bound === s.bound }?.let { end(it, null) }
            }
        })
        if (s.bound == null) failed(s)
    }

    /** The first call, on a thread of its own: a process that does not answer it holds up nothing here. */
    private fun greet(s: Starting, remote: Remote) = threads.execute {
        var mark: DecoderSystem.PipeEnd? = null
        val pid = try {
            val pipe = system.pipe()
            mark = pipe.reading
            Wire.hello(
                try {
                    remote.ask(Wire.HELLO, Wire.VERSION, pipe.writing)
                } finally {
                    pipe.writing.close()
                },
            )
        } catch (_: Exception) {
            null
        } catch (_: OutOfMemoryError) {
            null
        }
        loop.post {
            val bound = s.bound
            if (starting !== s || pid == null || mark == null || bound == null) {
                mark?.close()
                if (starting === s) failed(s)
            } else {
                s.timer?.cancel()
                starting = null
                child = Child(bound, remote, pid, s.since, mark)
                this.pid = pid
                noStart = false
                tries = 0
                review()
                rest()
                pump()
            }
        }
    }

    private fun abandon(s: Starting) {
        s.timer?.cancel()
        s.bound?.unbind()
        starting = null
    }

    private fun failed(s: Starting) {
        if (starting !== s) return
        abandon(s)
        noStart = true
        review()
        val again = AGAIN_MS.getOrNull(tries++)
        if (shown && again != null) restart = loop.later(again) { if (shown) start() }
    }

    // The pictures.

    private fun pump() {
        while (availableFlow.value && judged == null && child?.doubtful != true) {
            val next = policy.next() ?: break
            val c = child ?: return start()
            // A suspect answers for itself only, not for what another file did to the process: it gets a new one.
            if (policy.isSuspect(next.file) && c.files.any { it != next.file }) return end(c, End.LetGo)
            idle?.cancel()
            policy.started(next)
            run(c, job(next))
        }
        wakeLater()
    }

    private fun run(c: Child, job: Job<T>) {
        c.files += job.file
        sessions++
        var timer: Loop.Timer? = null
        // A number is used once: a late one-way call must not close the session after it.
        val well = { loop.post { if (job in c.running && policy.played(job)) restEnded(job.file) } }
        val line = Line(c.remote, ids.incrementAndGet(), policy.endedAlone(job.file), loop::now, ::buffer, loop::later, well) { ms ->
            timer?.cancel()
            timer = ms?.let { loop.later(it) { if (job in c.running) end(c, End.Blamed(job, late = true)) } }
        }
        c.running[job] = line
        try {
            threads.execute {
                val ended = job.talk(line)
                loop.post { back(c, job, ended) }
            }
        } catch (_: OutOfMemoryError) {
            // No thread to be had.
            loop.post { back(c, job, Ended.Passing) }
        }
    }

    /** The calling thread's own, for [bytes] at least: most pictures are small, and it stays as long as the thread. */
    private fun buffer(bytes: Int): ByteBuffer =
        buffers.get()?.takeIf { it.capacity() >= bytes } ?: ByteBuffer.allocateDirect(bytes).also(buffers::set)

    private fun back(c: Child, job: Job<T>, ended: Ended<T>) {
        if (c.running.remove(job) == null) {
            // Given up long ago; its thread is there again.
            job.free(ended)
            stuckThreads--
            review()
            return pump()
        }
        when (ended) {
            is Ended.Done, Ended.Cannot, Ended.Passing -> {
                c.useful = c.useful || ended != Ended.Passing
                val woke = policy.finished(job, well = ended is Ended.Done && job.well(ended.picture))
                job.finish(
                    when (ended) {
                        is Ended.Done -> Decoded.Picture(ended.picture)
                        Ended.Cannot -> Decoded.Cannot
                        else -> Decoded.Passing
                    },
                )
                if (woke) restEnded(job.file)
            }
            Ended.Late, Ended.Lied -> {
                c.broken += job
                end(c, End.Blamed(job, late = ended == Ended.Late))
            }
            Ended.Broken -> {
                c.broken += job
                if (c.why == null && !c.known) {
                    // Its death is told in a moment. If not, it broke off alive, which no honest one does.
                    c.doubtful = true
                    loop.later(DEATH_MS) { end(c, End.Blamed(job)) }
                }
            }
        }
        if (c === judged) judge(c) else rest()
        pump()
    }

    /** Lets the process go when nothing runs in it: at once behind hidden screens, else after a while. */
    private fun rest() {
        val c = child ?: return
        idle?.cancel()
        if (c.running.isNotEmpty() || c.doubtful) return
        if (shown) idle = loop.later(idleMs) { if (c.running.isEmpty()) end(c, End.LetGo) } else end(c, End.LetGo)
    }

    // The end.

    /** [why] null: it died, and is asked why. */
    private fun end(c: Child, why: End?) {
        if (child !== c) return
        child = null
        idle?.cancel()
        c.known = why != null
        c.why = why
        if (why == null && marked(c)) {
            c.known = true
            c.why = End.Marked
        }
        c.mark.close()
        c.bound.unbind()
        c.running.values.forEach(Line::stop)
        if (why != End.LetGo) {
            ends++
            lastEnd = c.why
        }
        if (c.running.isEmpty() && c.broken.isEmpty()) {
            if (why == null) policy.endedEmpty(c.useful)
            review()
            return pump()
        }
        judged = c
        c.stuck = loop.later(STUCK_MS) {
            stuckThreads += c.running.size
            c.broken += c.running.keys
            c.running.clear()
            judge(c)
        }
        if (!c.known) ask(c, 0)
        judge(c)
    }

    private fun marked(c: Child): Boolean = try {
        val one = ByteBuffer.allocate(1)
        c.mark.ready(0) && c.mark.read(one) == 1 && one.get(0) in Wire.MARK_MEMORY..Wire.MARK_EXCEPTION
    } catch (_: Exception) {
        false
    }

    /** Asks the system three times within a second whether it crashed; then nothing explains the end. */
    private fun ask(c: Child, turn: Int) {
        loop.later(ASK_MS[turn]) {
            if (judged !== c || c.known) return@later
            val crashed = system.crashed(c.pid, c.since)
            if (crashed || turn == ASK_MS.lastIndex) {
                c.known = true
                c.why = if (crashed) End.Crashed else End.Unexplained
                lastEnd = c.why
                judge(c)
            } else {
                ask(c, turn + 1)
            }
        }
    }

    /** Once every conversation is back and the reason is known. */
    private fun judge(c: Child) {
        if (judged !== c || !c.known || c.running.isNotEmpty()) return
        c.stuck?.cancel()
        judged = null
        policy.ended(c.why ?: End.Unexplained, c.broken, fresh = c.files.size == 1)
        // What was known of a file stays, but nobody waits for these.
        c.broken.filter { it.left }.forEach(policy::leave)
        for ((ticket, verdict) in policy.settled()) job(ticket).finish(answer(ticket, verdict))
        review()
        pump()
    }

    companion object {
        const val START_MS = 10_000L
        const val IDLE_MS = 60_000L
        const val IDLE_LOW_MS = 20_000L

        /** What still runs when the app's screens are hidden, or when the viewer has left it. */
        const val LAST_MS = 2_000L
        const val DEATH_MS = 1_000L

        /** A thread not back by then, once the process is let go, is given up; while [MAX_STUCK] are away no more are spent. */
        const val STUCK_MS = 5_000L
        const val MAX_STUCK = 3
        private val AGAIN_MS = listOf(1_000L, 5_000L, 30_000L)
        private val ASK_MS = listOf(100L, 300L, 600L)
    }
}
