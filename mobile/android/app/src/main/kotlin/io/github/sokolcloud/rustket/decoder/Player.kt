package io.github.sokolcloud.rustket.decoder

import java.io.IOException
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.suspendCancellableCoroutine

/** What a frame's drawing says of the time it is to be seen. */
internal object FrameTime {
    private const val GIF_MS = 100
    private const val WEBP_MS = 10

    /** [running]: the picture goes on after it; [inMs]: when it wants to be drawn again, null: it did not say, which is not the end. */
    fun of(running: Boolean, inMs: Long?, gif: Boolean): Wire.Frame = when {
        !running -> Wire.Frame(0, last = true)
        inMs == null -> Wire.Frame(if (gif) GIF_MS else WEBP_MS, last = false)
        else -> Wire.Frame(inMs.coerceIn(0, Int.MAX_VALUE.toLong()).toInt(), last = false)
    }
}

/**
 * When the next frame is asked for: once the last one was seen for its time. It is written into a
 * picture once nobody draws that one any more. Any thread; [now] in ms.
 */
internal class FrameClock(private val now: () -> Long, private var playing: Boolean) {
    private var pausedAt = 0L
    private var due = 0L
    private var undrawn = false

    /** A picture begins. */
    @Synchronized
    fun begin() {
        due = 0
        undrawn = false
        pausedAt = now()
    }

    /** A frame is there, to be seen for [ms]. */
    @Synchronized
    fun came(ms: Int) {
        // One millisecond more: a frame asked for too early is the same again.
        due = now() + kept(ms) + 1
    }

    /** It goes to the screen. */
    @Synchronized
    fun shown() {
        undrawn = true
    }

    /** The frame [shown] is on the screen, and no screen shows the one before. */
    @Synchronized
    fun drawn() {
        undrawn = false
    }

    @Synchronized
    fun play(on: Boolean) {
        if (playing && !on) pausedAt = now()
        playing = on
    }

    /** Stopped, not at its end. */
    val paused: Boolean @Synchronized get() = !playing

    /** Paused for so long that its process goes. */
    val over: Boolean @Synchronized get() = !playing && now() - pausedAt >= PAUSE_MS

    /** In how many ms to ask, or to look again; 0: now, for the next frame or because it is [over]. */
    @Synchronized
    fun left(): Long = when {
        !playing -> pausedAt + PAUSE_MS - now()
        else -> due - now()
    }.coerceAtLeast(0)

    /** In how many ms to look again whether the next one may be written; 0: it may. */
    @Synchronized
    fun undrawn(): Long = if (undrawn) UNTIL_TOLD_MS else 0

    companion object {
        const val LEAST_MS = 10
        const val MOST_MS = 10_000
        const val PAUSE_MS = 60_000L

        /** How long a frame that says [ms] is seen. */
        fun kept(ms: Int): Int = ms.coerceIn(LEAST_MS, MOST_MS)

        private const val UNTIL_TOLD_MS = 60_000L
    }
}

/**
 * A moving picture as the viewer plays it: [run] while it is on the screen, the frames in [frame],
 * the button in [button]. Its process plays and this asks for one frame after the other, so nothing goes
 * on where nobody looks. One that its process ends over is played once more from the start; after
 * that its last frame stays, a still picture without a word.
 */
class Player<T : Any> internal constructor(
    private val link: DecoderLink<Boolean>,
    private val system: DecoderSystem<T>,
    plays: Boolean,
    private val request: (asked: Boolean) -> PictureRequest,
) {
    /** One frame; [picture] stays as it is until [drawn] is called for it. */
    class Frame<T : Any> internal constructor(internal val reel: Any, val picture: T)

    /** The film of one run; its pictures go once it ended and nobody draws them any more. */
    private class Reel<T : Any>(val film: DecoderSystem.Film<T>) {
        var ended = false
        var shown = false
        var unwanted = false
    }

    private val clock = FrameClock(link::now, plays)
    private val wants = MutableStateFlow(plays)

    @Volatile
    private var line: Line? = null
    private val reels = ArrayList<Reel<T>>()

    private val frames = MutableStateFlow<Frame<T>?>(null)
    val frame: StateFlow<Frame<T>?> = frames.asStateFlow()

    private val buttons = MutableStateFlow<Boolean?>(null)

    /** Whether it plays; null: there is nothing to play or to stop (yet). */
    val button: StateFlow<Boolean?> = buttons.asStateFlow()

    /** It was tried: it does nothing until it is wanted. */
    @Volatile
    private var tried = false

    /** No process was to be had: whether it was to play, or only to show its first frame. */
    @Volatile
    private var putOff: Boolean? = null

    @Volatile
    private var tapped = false
    private val file by lazy { request(false).source.id() }

    /** The person's button. */
    fun toggle() {
        val on = !(buttons.value ?: return)
        if (on) {
            tapped = true
            link.asked()
        }
        want(on)
        buttons.value = on
    }

    private fun want(on: Boolean) {
        clock.play(on)
        wants.value = on
        line?.look()
    }

    /**
     * Plays until the caller's cancel, which ends the process at once; run again it starts anew from the
     * first frame, unless it is paused. [still]: there is not even a first frame, another must show the picture;
     * a tap on the button may still bring one. Reads the file: not on the main thread.
     */
    suspend fun run(still: () -> Unit) {
        while (true) {
            if (tried || frames.value != null) {
                val off = putOff
                combine(wants, link.available) { wanted, available -> wanted || off != null && available }.first { it }
                if (off == true && !wants.value) {
                    want(true)
                    buttons.value = true
                }
            }
            putOff = null
            val asked = tapped
            tapped = false
            val answer = play(asked)
            tried = true
            when (answer) {
                // To its end, or its pause was long.
                is Decoded.Picture -> if (answer.picture) rest()
                Decoded.Cannot -> {
                    want(false)
                    buttons.value = null
                    if (frames.value == null) still()
                    awaitCancellation()
                }
                is Decoded.Resting, Decoded.Passing, Decoded.NoDecoder -> {
                    val was = wants.value
                    rest()
                    if (answer == Decoded.NoDecoder && (was || frames.value == null)) putOff = was
                    if (frames.value == null) still()
                }
            }
        }
    }

    private fun rest() {
        want(false)
        buttons.value = false
    }

    private suspend fun play(asked: Boolean): Decoded<Boolean> {
        val file = try {
            file
        } catch (_: IOException) {
            // It went.
            return Decoded.Passing
        }
        val request = request(asked)
        return suspendCancellableCoroutine { caller ->
            val job = DecoderLink.Job<Boolean>(
                file, request, lastMs = 0, free = {}, well = { it },
                answer = { result -> caller.resume(result) { _, _, _ -> } },
                talk = { Playing(system, it, request, this).run() },
            )
            caller.invokeOnCancellation { link.leave(job) }
            link.submit(job)
        }
    }

    /** [frame] is drawn, and the one before no longer. */
    fun drawn(frame: Frame<T>) {
        if (frames.value !== frame) return
        clock.drawn()
        line?.look()
    }

    /** [frame] is the one that is drawn from now on: those of an earlier run go. A later one may have begun by then. */
    fun shows(frame: Frame<T>) = leaveReels { all -> all.take(maxOf(all.indexOfFirst { it === frame.reel }, 0)) }

    /** Nobody draws any of it any more. */
    fun clear() {
        tried = false
        synchronized(reels) {
            frames.value = null
            leaveReels { it }
        }
    }

    private fun leaveReels(which: (List<Reel<T>>) -> List<Reel<T>>) {
        val gone = synchronized(reels) {
            which(reels).onEach { it.unwanted = true }.filter { it.ended }.also { reels.removeAll(it.toSet()) }
        }
        gone.forEach { it.film.free() }
    }

    // On the thread of the conversation.

    internal fun begins(line: Line, film: DecoderSystem.Film<T>): Any {
        clock.begin()
        this.line = line
        return Reel(film).also { synchronized(reels) { reels += it } }
    }

    internal fun came(reel: Any) {
        @Suppress("UNCHECKED_CAST")
        val mine = reel as Reel<T>
        val picture = mine.film.take()
        clock.shown()
        synchronized(reels) {
            if (mine.unwanted) return
            mine.shown = true
            frames.value = Frame(mine, picture)
        }
        // By then the button may say something else already.
        buttons.compareAndSet(null, wants.value)
    }

    internal fun ends(line: Line, reel: Any) {
        @Suppress("UNCHECKED_CAST")
        val mine = reel as Reel<T>
        if (this.line === line) this.line = null
        mine.film.close()
        val free = synchronized(reels) {
            mine.ended = true
            (mine.unwanted || !mine.shown).also { if (it) reels -= mine }
        }
        if (free) mine.film.free()
    }

    internal fun timed(frame: Wire.Frame) = clock.came(frame.ms)

    internal fun left(): Long = clock.left()

    internal fun undrawn(): Long = clock.undrawn()

    internal val paused: Boolean get() = clock.paused

    /** Paused over a frame: a run would only put the first one in its place. */
    internal val stands: Boolean get() = clock.paused && frames.value != null
    internal val over: Boolean get() = clock.over
}

/** One run of a moving picture: whether it came to its end, or its pause was too long. */
internal class Playing<T : Any>(
    private val films: DecoderSystem<T>,
    line: Line,
    request: PictureRequest,
    private val player: Player<T>,
) : Conversation<Boolean>(films, line, request) {
    override fun talk(): Ended<Boolean> {
        // While it waited for its second try.
        if (player.stands) return Ended.Done(false)
        val size = open() ?: return Ended.Cannot
        if (request.plan(size.width, size.height) == null) return Ended.Cannot
        val shape = Wire.played(size, request.side)
        val film = films.film(shape)
        val reel = player.begins(line, film)
        try {
            line.limit(Wire.decodeMs(size.width, size.height, Wire.VIEW))
            system.section("picture play") { Wire.playing(remote.ask(Wire.PLAY, id, shape.width, shape.height, film)).said() } ?: return Ended.Cannot
            // Of the frames that were followed by another one, their time on the screen; not that of a pause.
            var played = 0L
            while (true) {
                line.limit(Wire.FRAME_MS)
                val frame = system.section("picture frame") { Wire.frame(remote.ask(Wire.FRAME, id)).said() } ?: return Ended.Cannot
                line.limit(null)
                if (played >= DecoderPolicy.PLAYED_MS) {
                    played = 0
                    line.played()
                }
                played += FrameClock.kept(frame.ms)
                player.timed(frame)
                if (!line.wait(player::undrawn)) return stopped()
                player.came(reel)
                if (frame.last) return Ended.Done(true)
                if (!line.wait(player::left)) return stopped()
                if (player.over) return Ended.Done(false)
            }
        } finally {
            player.ends(line, reel)
        }
    }

    /** Paused, nothing of it runs in the process: what ends that one then is no matter. */
    private fun stopped(): Ended<Boolean> = if (player.paused) Ended.Done(false) else Ended.Broken
}
