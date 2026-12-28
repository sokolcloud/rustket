package io.github.sokolcloud.rustket.decoder

import io.github.sokolcloud.rustket.WAIT_MS
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/** A real thread with a clock the test moves. */
internal class FakeLoop : Loop {
    private class Due(val at: Long, val block: () -> Unit)

    private val executor = Executors.newSingleThreadExecutor { Thread(it, "fake-loop").apply { isDaemon = true } }
    private val time = AtomicLong(1_000_000)
    private val timers = CopyOnWriteArrayList<Due>()

    /** What needs only real time to go on: the clock is not to overtake it. */
    val working: MutableSet<Any> = ConcurrentHashMap.newKeySet()

    override fun now(): Long = time.get()

    override fun post(block: () -> Unit) = executor.execute(block)

    override fun later(ms: Long, block: () -> Unit): Loop.Timer {
        val due = Due(now() + ms, block)
        timers += due
        return Loop.Timer { timers -= due }
    }

    /** Whether something waits for this moment. */
    fun waitsFor(at: Long): Boolean = timers.any { it.at == at }

    /** How long until the soonest of what is due in [within] ms; null: nothing is. */
    fun dueWithin(within: LongRange): Long? = timers.map { it.at - now() }.filter { it in within }.minOrNull()

    fun <R> on(block: () -> R): R = executor.submit(Callable(block)).get(WAIT_MS, TimeUnit.MILLISECONDS)

    /** Moves the clock, and what fell due comes late. */
    fun jump(ms: Long) = time.addAndGet(ms)

    /** Moves the clock, running what falls due on the way. */
    fun advance(ms: Long) {
        val target = now() + ms
        while (true) {
            val due = on { timers.filter { it.at <= target }.minByOrNull { it.at }?.also { timers -= it } } ?: break
            time.set(maxOf(now(), due.at))
            on(due.block)
        }
        time.set(target)
        on {}
    }
}

/** A pipe in memory, of 64 KB as the system's, whose ends are counted. */
internal class FakePipe(private val now: () -> Long, private val open: AtomicInteger) {
    private val bytes = ArrayDeque<Byte>()
    private val readers = HashSet<End>()
    private val writers = HashSet<End>()

    /** As a file on the disk: all there from the start. */
    fun fill(all: ByteArray) = synchronized(this) { bytes.addAll(all.asList()) }

    val filled: Int get() = synchronized(this) { bytes.size }

    fun end(writing: Boolean, counted: Boolean) = End(writing, counted).also { synchronized(this) { (if (writing) writers else readers) += it } }

    inner class End(private val writing: Boolean, private val counted: Boolean) : DecoderSystem.PipeEnd {
        private val closed = AtomicBoolean()
        val pipe get() = this@FakePipe

        init {
            if (counted) open.incrementAndGet()
        }

        fun copy() = end(writing, counted = false)

        override fun write(bytes: ByteArray, from: Int): Int {
            while (true) {
                synchronized(pipe) {
                    if (closed.get() || readers.isEmpty()) throw IOException("EPIPE")
                    val room = minOf(SIZE - pipe.bytes.size, bytes.size - from)
                    if (room > 0) {
                        for (i in from until from + room) pipe.bytes += bytes[i]
                        return room
                    }
                }
                Thread.sleep(1)
            }
        }

        override fun read(into: ByteBuffer): Int {
            while (true) {
                synchronized(pipe) {
                    if (closed.get()) throw IOException("EBADF")
                    val n = minOf(into.remaining(), pipe.bytes.size)
                    repeat(n) { into.put(pipe.bytes.removeFirst()) }
                    if (n > 0 || writers.isEmpty()) return n
                }
                Thread.sleep(1)
            }
        }

        override fun ready(ms: Long): Boolean {
            val until = now() + ms
            while (true) {
                synchronized(pipe) { if (pipe.bytes.isNotEmpty() || writers.isEmpty()) return true }
                if (now() >= until) return false
                Thread.sleep(1)
            }
        }

        override fun close() {
            if (closed.getAndSet(true)) return
            synchronized(pipe) { (if (writing) writers else readers) -= this }
            if (counted) open.decrementAndGet()
        }
    }

    private companion object {
        const val SIZE = 64 shl 10
    }
}

/** What the fake process does with a picture, which is named by its bytes. */
internal enum class Act { WELL, CANNOT, WAIT, HANG, LIE, SHORT, CRASH, MARK, VANISH, SILENT_PIXELS }

internal class FakePicture(val name: String) {
    @Volatile
    var freed = false

    /** The number of the frame in it. */
    @Volatile
    var holds = 0
}

/** The system with a picture process that answers, dies, hangs or lies as told by [act]. */
internal class FakeSystem(private val loop: FakeLoop, override val old: Boolean = false) : DecoderSystem<FakePicture> {
    /** What becomes of the picture named, at its next run. */
    @Volatile
    var act: (String) -> Act = { Act.WELL }

    /** null: refused; false: bound, but never connected. */
    @Volatile
    var starts: Boolean? = true

    @Volatile
    var version = Wire.VERSION

    /** So many of the next files are not read. */
    val unread = AtomicInteger()

    /** Unbinding does not end it, as some phone might have it. */
    @Volatile
    var immortal = false

    /** Thrown instead of the pipe after so many. */
    @Volatile
    var pipesLeft = Int.MAX_VALUE
    var noPipe: () -> Exception = { IOException("EMFILE") }

    val open = AtomicInteger()
    val processes = CopyOnWriteArrayList<Process>()
    val unbound = AtomicInteger()
    val sheets = CopyOnWriteArrayList<FakePicture>()

    /** The order in which pictures were decoded, and the ones being decoded now. */
    val order = CopyOnWriteArrayList<String>()
    val inside = CopyOnWriteArrayList<String>()

    /** The most decoded at once. */
    val most = AtomicInteger()
    val sessionIds = CopyOnWriteArrayList<Int>()

    /** Files handed over as they lie on the disk. */
    val files = AtomicInteger()

    /** What was asked for, at each decode. */
    val samples = CopyOnWriteArrayList<Int>()

    /** What the system has on record: the pid, and when that process ended. */
    val records = ConcurrentHashMap<Int, Long>()
    private val released = ConcurrentHashMap.newKeySet<String>()

    fun release(name: String) = released.add(name)

    /** The process alive now. */
    val process: Process? get() = processes.lastOrNull { !it.dead }

    override fun bind(events: DecoderSystem.Events): DecoderSystem.Bound? {
        val connects = starts ?: return null
        val process = Process(events, 100 + processes.size)
        processes += process
        mostAlive.accumulateAndGet(processes.count { !it.dead }, ::maxOf)
        if (connects) events.connected(process)
        return DecoderSystem.Bound {
            unbound.incrementAndGet()
            process.bound = false
            if (!immortal) process.die()
        }
    }

    override fun pipe(): DecoderSystem.Pipe {
        if (pipesLeft-- <= 0) throw noPipe()
        val pipe = FakePipe(loop::now, open)
        return DecoderSystem.Pipe(pipe.end(writing = false, counted = true), pipe.end(writing = true, counted = true))
    }

    override fun file(file: File): DecoderSystem.PipeEnd {
        val pipe = FakePipe(loop::now, open)
        pipe.fill(file.readBytes())
        files.incrementAndGet()
        return pipe.end(writing = false, counted = true)
    }

    override fun sheet(shape: Wire.Shape) = object : DecoderSystem.Sheet<FakePicture> {
        private val name = StringBuilder()

        override fun put(from: ByteBuffer, top: Int, rows: Int) {
            while (from.hasRemaining() && name.length < 40) from.get().toInt().let { if (it != 0) name.append(it.toChar()) else from.position(from.limit()) }
        }

        override fun done() = FakePicture(name.toString()).also { sheets += it }

        override fun drop() = Unit
    }

    val films = CopyOnWriteArrayList<FakeFilm>()

    /** What becomes of the picture named at its frame so-and-so, from 1 on; and what that frame says. */
    @Volatile
    var actAt: (String, Int) -> Act = { _, _ -> Act.WELL }

    @Volatile
    var frameAt: (String, Int) -> Wire.Frame = { _, _ -> Wire.Frame(FRAME_MS, last = false) }

    /** The frames asked for, in their order. */
    val asked = CopyOnWriteArrayList<String>()

    /** The most processes alive at once. */
    val mostAlive = AtomicInteger()

    override fun film(size: Wire.Size) = FakeFilm(size).also { films += it }

    /** The process writes the number of its frame into it. */
    class FakeFilm(val size: Wire.Size) : DecoderSystem.Film<FakePicture> {
        @Volatile
        var holds = 0

        @Volatile
        var closed = false
        val pictures = listOf(FakePicture("one"), FakePicture("other"))
        private var at = 0

        override fun take(): FakePicture {
            check(!closed && pictures.none { it.freed })
            at = 1 - at
            return pictures[at].also { it.holds = holds }
        }

        override fun close() {
            closed = true
        }

        override fun free() = pictures.forEach { it.freed = true }
    }

    override fun free(picture: FakePicture) {
        picture.freed = true
    }

    override fun crashed(pid: Int, since: Long): Boolean = records[pid]?.let { it >= since } == true

    override fun wallClock(): Long = loop.now()

    override fun <R> section(name: String, block: () -> R): R = block()

    inner class Process(private val events: DecoderSystem.Events, val pid: Int) : Remote {
        @Volatile
        var dead = false

        @Volatile
        var bound = true
        private val ends = CopyOnWriteArrayList<FakePipe.End>()
        private val sources = ConcurrentHashMap<Int, ByteArray>()
        private val playing = ConcurrentHashMap<Int, FakeFilm>()
        private var mark: FakePipe.End? = null

        fun die() {
            if (dead) return
            dead = true
            ends.forEach { it.close() }
            events.gone()
        }

        fun die(mark: Int) {
            this.mark?.write(byteArrayOf(mark.toByte()), 0)
            die()
        }

        private fun take(arg: Any) = (arg as FakePipe.End).copy().also {
            ends += it
            if (dead) it.close()
        }

        private fun waitUntil(condition: () -> Boolean) {
            while (!condition()) {
                if (dead) throw Broke()
                Thread.sleep(1)
            }
        }

        /** As [waitUntil], and only the clock or the test can end it. */
        private fun hang(session: Any, condition: () -> Boolean) {
            loop.working -= session
            try {
                waitUntil(condition)
            } finally {
                loop.working += session
            }
        }

        private fun key(id: Any) = this@FakeSystem to id

        override fun tell(code: Int, vararg args: Any) {
            if (code == Wire.CLOSE) loop.working -= key(args[0])
            if (dead) throw Broke()
            if (code != Wire.SOURCE) return
            loop.working += key(args[0])
            sessionIds += args[0] as Int
            val from = take(args[3])
            if (unread.getAndUpdate { maxOf(it - 1, 0) } > 0) return loop.working.minusAssign(key(args[0]))
            thread(isDaemon = true) {
                val length = (args[2] as Int).takeIf { it != Wire.WHOLE_FILE } ?: from.pipe.filled
                val into = ByteBuffer.allocate(length)
                while (into.hasRemaining() && from.read(into) > 0) Unit
                from.close()
                sources[args[0] as Int] = into.array()
            }
        }

        override fun ask(code: Int, vararg args: Any): IntArray {
            if (dead) throw Broke()
            return when (code) {
                Wire.HELLO -> intArrayOf(version, pid).also { mark = take(args[1]) }
                Wire.OPEN -> {
                    waitUntil { sources.containsKey(args[0] as Int) }
                    intArrayOf(Wire.OK, 100, 100)
                }
                Wire.PLAY -> {
                    val name = name(args[0] as Int)
                    order += name
                    playing[args[0] as Int] = args[3] as FakeFilm
                    act(key(args[0]), name, act(name)) ?: intArrayOf(Wire.OK)
                }
                Wire.FRAME -> {
                    val film = playing.getValue(args[0] as Int)
                    val name = name(args[0] as Int)
                    film.holds++
                    asked += "$name ${film.holds}"
                    val frame = frameAt(name, film.holds)
                    act(key(args[0]), name, actAt(name, film.holds)) ?: intArrayOf(Wire.OK, frame.ms, if (frame.last) 1 else 0)
                }
                else -> decode(key(args[0]).also { samples += args[1] as Int }, name(args[0] as Int), take(args[5]), args[3] as Int)
            }
        }

        /** null: it goes well. */
        private fun act(session: Any, name: String, act: Act): IntArray? {
            when (act) {
                Act.WELL -> return null
                Act.CANNOT -> return intArrayOf(Wire.CANNOT)
                Act.LIE -> return intArrayOf(Wire.OK, -1, 0)
                Act.WAIT -> hang(session) { name in released }
                Act.HANG -> hang(session) { false }
                Act.CRASH -> {
                    records[pid] = loop.now()
                    die()
                }
                Act.MARK -> die(Wire.MARK_MEMORY)
                else -> die()
            }
            if (dead) throw Broke()
            return null
        }

        private fun name(id: Int) = String(sources[id] ?: ByteArray(0)).trimEnd('.')

        private fun decode(session: Any, name: String, into: FakePipe.End, side: Int): IntArray {
            order += name
            inside += name
            most.accumulateAndGet(inside.size, ::maxOf)
            try {
                when (act(name)) {
                    Act.CANNOT -> return intArrayOf(Wire.CANNOT).also { into.close() }
                    Act.WAIT -> hang(session) { name in released }
                    Act.HANG -> hang(session) { immortal && name in released }
                    Act.LIE -> return intArrayOf(Wire.OK, side + 1, side, Wire.CONFIG_8888, 1).also { into.close() }
                    Act.SHORT -> return well(side).also { into.close() }
                    Act.SILENT_PIXELS -> return well(side).also { loop.working -= session }
                    Act.CRASH -> {
                        records[pid] = loop.now()
                        die()
                    }
                    Act.MARK -> die(Wire.MARK_MEMORY)
                    Act.VANISH -> die()
                    Act.WELL -> Unit
                }
                if (dead) throw Broke()
            } finally {
                inside -= name
            }
            thread(isDaemon = true) {
                try {
                    val pixels = name.toByteArray().copyOf(side * side * 4)
                    var at = 0
                    while (at < pixels.size) at += into.write(pixels, at)
                } catch (_: IOException) {
                    // The app has left.
                } finally {
                    into.close()
                }
            }
            return well(side)
        }

        private fun well(side: Int) = intArrayOf(Wire.OK, side, side, Wire.CONFIG_8888, 1)
    }

    companion object {
        const val FRAME_MS = 40
    }
}

/** A decoder of bitmaps whose picture process the system refuses: it counts who wanted it. */
internal class NoDecoderSystem : DecoderSystem<android.graphics.Bitmap> {
    val starts = AtomicInteger()
    override val old = false

    override fun bind(events: DecoderSystem.Events): DecoderSystem.Bound? = null.also { starts.incrementAndGet() }

    override fun pipe() = throw IOException()

    override fun file(file: File) = throw IOException()

    override fun sheet(shape: Wire.Shape) = throw IOException()

    override fun film(size: Wire.Size) = throw IOException()

    override fun free(picture: android.graphics.Bitmap) = Unit

    override fun crashed(pid: Int, since: Long) = false

    override fun wallClock() = 0L

    override fun <R> section(name: String, block: () -> R): R = block()

    fun decoder(): PictureDecoder<android.graphics.Bitmap> {
        val loop = FakeLoop()
        val events = object : PictureDecoderEvents {
            override fun availableChanged() = Unit

            override fun restEnded(file: String) = Unit
        }
        return PictureDecoder(this, loop, { it.run() }, 1_000, {}, events, HeifHere(loop, free = {}) { null }).also { it.shown() }
    }
}
