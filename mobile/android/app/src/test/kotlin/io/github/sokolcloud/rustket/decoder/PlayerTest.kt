package io.github.sokolcloud.rustket.decoder

import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** A moving picture as the viewer plays it, over a process that answers, dies, hangs or lies as told, on a clock the test moves. */
class PlayerTest {
    private val loop = FakeLoop()
    private val pictures = FakeSystem(loop)
    private val system = FakeSystem(loop)
    private val scope = CoroutineScope(Dispatchers.Default)
    private val threads = Executors.newCachedThreadPool { Thread(it).apply { isDaemon = true } } as ThreadPoolExecutor
    private val decoder = PictureDecoder(
        pictures, loop, threads, DecoderLink.IDLE_MS, {},
        object : PictureDecoderEvents {
            override fun availableChanged() = Unit

            override fun restEnded(file: String) = Unit
        },
        HeifHere(loop, free = {}) { null },
        films = system,
    ).also { it.shown() }

    @After
    fun stop() = scope.cancel()

    /** The viewer over one picture: it draws each frame as it comes, unless told not to. */
    private inner class Screen(name: String, plays: Boolean = true, private val draws: Boolean = true) {
        /** The main thread does something else. */
        @Volatile
        var busy = false
        private val source = PictureSource.Bytes(name.toByteArray())
        val player = decoder.player(plays) { asked ->
            PictureRequest(source, false, 1_000, Wire.PLAYED, asked, front = true) { _, _ -> Wire.Plan(1, Wire.VIEW, 100, small = false) }
        }!!
        val stills = AtomicInteger()

        /** The frames it saw. */
        val seen = CopyOnWriteArrayList<Int>()

        @Volatile
        var last: Player.Frame<FakePicture>? = null
        private var on: Job? = null

        fun start() = apply {
            on = scope.launch {
                launch(Dispatchers.IO) {
                    player.frame.filterNotNull().collect {
                        while (busy) Thread.sleep(1)
                        if (it !== last) seen += it.picture.holds
                        last = it
                        player.shows(it)
                        if (draws) player.drawn(it)
                    }
                }
                player.run { stills.incrementAndGet() }
            }
        }

        /** Pauses, and what was on its way is there. */
        fun pause() {
            player.toggle()
            val over = loop.now() + FrameClock.PAUSE_MS
            waitUntil("the end of the pause is waited for") { loop.waitsFor(over) }
        }

        /** Home, or the next picture. */
        fun stop() = apply { on?.cancel() }

        fun sees(n: Int, step: Long = 41) {
            waitUntil("frame $n of $seen", 60_000) {
                if (n in seen) return@waitUntil true
                loop.advance(step)
                false
            }
        }
    }

    /** Moves the clock until [condition]. */
    private fun until(what: String, step: Long = 100, condition: () -> Boolean) = waitUntil(what, 60_000) { condition() || false.also { loop.advance(step) } }

    private fun link() = decoder.moving!!

    @Test
    fun noTimeGivenIsNotTheEnd() {
        assertEquals(Wire.Frame(100, last = false), FrameTime.of(running = true, inMs = null, gif = true))
        assertEquals(Wire.Frame(10, last = false), FrameTime.of(running = true, inMs = null, gif = false))
        assertEquals(Wire.Frame(70, last = false), FrameTime.of(running = true, inMs = 70, gif = true))
        // The time went by while it was drawn.
        assertEquals(Wire.Frame(0, last = false), FrameTime.of(running = true, inMs = -3, gif = true))
        assertTrue(FrameTime.of(running = false, inMs = null, gif = true).last)
    }

    @Test
    fun theNextFrameWaitsForTheLastToBeDrawn() {
        var now = 1_000L
        val clock = FrameClock({ now }, playing = true)
        clock.begin()
        assertEquals(0, clock.left())
        assertEquals(0, clock.undrawn())
        clock.came(40)
        clock.shown()
        assertEquals(41, clock.left())
        now += 200
        // Asked for by its time, not written yet.
        assertEquals(0, clock.left())
        clock.came(40)
        assertTrue("not drawn yet", clock.undrawn() > 0)
        clock.drawn()
        assertEquals(0, clock.undrawn())
        // Late: that one is seen for its whole time again.
        assertEquals(41, clock.left())
        for ((said, kept) in listOf(0 to 11L, 3 to 11L, Int.MAX_VALUE to 10_001L)) {
            clock.came(said)
            assertEquals("$said", kept, clock.left())
        }
    }

    @Test
    fun aPauseIsOverAfterAMinute() {
        var now = 1_000L
        val clock = FrameClock({ now }, playing = true)
        clock.begin()
        now += 100_000
        assertFalse(clock.over)
        clock.play(false)
        assertEquals(60_000, clock.left())
        now += 59_999
        assertFalse(clock.over)
        now += 1
        assertTrue(clock.over && clock.left() == 0L)
        clock.play(true)
        assertFalse(clock.over)
    }

    @Test
    fun theFramesComeOneAfterTheOtherInTurnsOfTwoPictures() {
        val s = Screen("gif").start()
        s.sees(6)
        assertEquals((1..6).toList(), s.seen.take(6))
        assertEquals(true, s.player.button.value)
        assertEquals(0, s.stills.get())
        val film = system.films.single()
        assertFalse(film.pictures.any { it.freed })
        // The still pictures' process has nothing to do with it.
        assertEquals(0, pictures.processes.size)
    }

    @Test
    fun aFrameNobodyDrewIsNotWrittenOver() {
        val s = Screen("gif", draws = false).start()
        until("the second is asked for") { system.asked.size == 2 }
        loop.advance(2_000)
        // The second lies ready, and no more are asked for.
        assertEquals(listOf("gif 1", "gif 2"), system.asked.toList())
        assertEquals(listOf(1), s.seen.toList())
        s.player.drawn(s.last!!)
        waitUntil("the second") { s.seen.toList() == listOf(1, 2) }
        until("the third is asked for") { system.asked.size == 3 }
        loop.advance(2_000)
        assertEquals(3, system.asked.size)
        assertEquals(listOf(1, 2), s.seen.toList())
    }

    @Test
    fun anEndedOneStartsAgain() {
        system.frameAt = { _, n -> Wire.Frame(40, last = n == 3) }
        val s = Screen("gif").start()
        s.sees(3)
        waitUntil("the button") { s.player.button.value == false }
        until("let go") { system.process == null }
        loop.advance(5_000)
        assertEquals(listOf(1, 2, 3), s.seen.toList())
        val last = s.last!!
        assertFalse("its last frame stays", last.picture.freed)
        s.player.toggle()
        waitUntil("from its first frame") { s.seen.toList() == listOf(1, 2, 3, 1) }
        assertEquals(true, s.player.button.value)
        waitUntil("those of the first run go") { last.picture.freed }
        assertFalse(s.last!!.picture.freed)
        assertEquals(0, link().ends)
    }

    @Test
    fun aPauseAsksForNothingAndGoesOnWhereItWas() {
        val s = Screen("gif").start()
        s.sees(2)
        s.pause()
        assertEquals(false, s.player.button.value)
        val at = system.asked.size
        repeat(50) { loop.advance(1_000) }
        assertEquals(at, system.asked.size)
        s.player.toggle()
        s.sees(at + 1)
        assertEquals(1, system.processes.size)
    }

    @Test
    fun aLongPauseLetsTheProcessGo() {
        val s = Screen("gif").start()
        s.sees(2)
        s.pause()
        until("let go", 1_000) { system.process == null }
        assertEquals(0, link().ends)
        assertFalse(s.last!!.picture.freed)
        loop.advance(5_000)
        assertEquals(1, system.processes.size)
        val before = s.seen.size
        s.player.toggle()
        waitUntil("anew") { s.seen.size > before }
        assertEquals(1, s.seen[before])
        assertEquals(2, system.processes.size)
    }

    @Test
    fun whatEndsTheProcessDuringAPauseIsNoMatter() {
        val s = Screen("gif").start()
        for (turn in 1..3) {
            until("it plays") { system.processes.size == turn && s.seen.count { it == 1 } == turn }
            s.pause()
            loop.advance(1_000)
            system.process!!.die()
            // Its thread too, which the clock is not to overtake.
            waitUntil("nobody in it") { system.process == null && threads.activeCount == 0 }
            loop.advance(10_000)
            assertEquals("not started again for nobody", turn, system.processes.size)
            assertEquals(false, s.player.button.value)
            s.player.toggle()
        }
        until("it plays") { system.processes.size == 4 && system.process != null }
        assertEquals(0, s.stills.get())
    }

    /** The screen is late with the last frame of a run whose process ended over it. */
    @Test
    fun aRunThatBeganBeforeTheLastFrameOfTheOneBeforeWasDrawnPlays() {
        system.actAt = { _, n -> if (system.films.size == 1 && n == 3) Act.MARK else Act.WELL }
        system.act = { if (system.films.size == 2) Act.WAIT else Act.WELL }
        val s = Screen("gif").start()
        s.sees(1)
        s.busy = true
        until("the second run") { system.order.size == 2 }
        s.busy = false
        waitUntil("the last frame of the first") { s.seen.toList() == listOf(1, 2) }
        system.release("gif")
        until("it plays", 41) { s.seen.size >= 6 }
        assertEquals(listOf(1, 2, 1, 2, 3, 4), s.seen.take(6))
        waitUntil("those of the first run go") { system.films[0].pictures.all { it.freed } }
    }

    @Test
    fun onePausedWhileItWaitsForItsSecondTryStaysWhereItIs() {
        system.actAt = { _, n -> if (system.films.size == 1 && n == 3) Act.VANISH else Act.WELL }
        val s = Screen("gif").start()
        until("it ended", 41) { system.asked.size == 3 && system.process == null }
        s.player.toggle()
        until("the second try") { system.processes.size == 2 }
        until("its process goes", 1_000) { system.process == null }
        assertEquals(listOf(1, 2), s.seen.toList())
        assertEquals(false, s.player.button.value)
        assertFalse(s.last!!.picture.freed)
        s.player.toggle()
        until("it plays", 41) { s.seen.size >= 5 }
        assertEquals(listOf(1, 2, 1, 2, 3), s.seen.take(5))
    }

    /** With the animations off in the system. */
    @Test
    fun oneThatIsNotToPlayShowsItsFirstFrame() {
        val s = Screen("gif", plays = false).start()
        s.sees(1)
        waitUntil("the button") { s.player.button.value == false }
        loop.advance(10_000)
        assertEquals(listOf(1), s.seen.toList())
        s.player.toggle()
        s.sees(3)
        assertEquals(1, system.processes.size)
    }

    @Test
    fun goingOnEndsTheSessionAtOnce() {
        val s = Screen("one").start()
        s.sees(3)
        val first = system.process!!
        s.stop()
        // Without the clock.
        waitUntil("ended") { first.dead && !first.bound }
        s.player.clear()
        waitUntil("its pictures go") { system.films.single().run { closed && pictures.all { it.freed } } }
        val next = Screen("two").start()
        next.sees(2)
        next.stop()
        // Back: another player, from its first frame, and nothing is held against it.
        val again = Screen("one").start()
        again.sees(2)
        assertEquals(1, again.seen.first())
        assertEquals(0, link().ends)
        assertEquals(1, system.mostAlive.get())
        waitUntil("only the mark's pipe is open") { system.open.get() == 1 }
    }

    /** In whatever it was as the person went on. */
    @Test
    fun aQuickSwipeHoldsOneProcessAndBlamesNobody() {
        system.act = { if (it.startsWith("slow")) Act.HANG else Act.WELL }
        system.actAt = { name, _ -> if (name.startsWith("late")) Act.HANG else Act.WELL }
        repeat(5) { turn ->
            for (kind in listOf("quick", "slow", "late", "well")) {
                val s = Screen("$kind $turn").start()
                when (kind) {
                    "slow" -> waitUntil("begun") { "$kind $turn" in system.order }
                    "late" -> waitUntil("begun") { "$kind $turn 1" in system.asked }
                    "well" -> s.sees(1)
                }
                s.stop()
                s.player.clear()
            }
        }
        system.act = { Act.WELL }
        system.actAt = { _, _ -> Act.WELL }
        for (name in listOf("slow 0", "late 0")) Screen(name).start().apply { sees(2) }.stop().player.clear()
        waitUntil("all let go") { system.process == null && system.processes.size == system.unbound.get() }
        waitUntil("all pictures gone") { system.films.all { it.closed && it.pictures.all { p -> p.freed } } }
        assertEquals(1, system.mostAlive.get())
        assertEquals(0, link().ends)
    }

    @Test
    fun oneItsProcessDiesOnTwiceStaysAsItIs() {
        for (act in listOf(Act.CRASH, Act.MARK, Act.LIE, Act.HANG)) {
            system.actAt = { name, n -> if (name == "bad $act" && n == 3) act else Act.WELL }
            val s = Screen("bad $act").start()
            // Its start needs only real time: a clock that ran meanwhile would end it for being late.
            waitUntil("$act: it plays") { s.seen.isNotEmpty() }
            val processes = system.processes.size
            until("$act: the second run") { system.processes.size == processes + 1 }
            waitUntil("$act: it plays again") { s.seen.size >= 3 }
            until("$act: no button, ${s.seen}") { s.seen.size >= 4 && s.player.button.value == null }
            assertEquals("$act", listOf(1, 2, 1, 2), s.seen.toList())
            assertEquals("a frame is a still picture", 0, s.stills.get())
            assertFalse(s.last!!.picture.freed)
            // Convicted: not even at another look.
            s.stop()
            val runs = system.order.size
            val again = Screen("bad $act").start()
            waitUntil("shown still") { again.stills.get() == 1 }
            assertNull(again.player.button.value)
            assertEquals(runs, system.order.size)
            again.stop()
            loop.advance(DecoderPolicy.SLOW_MS)
        }
        // As a still picture it has done nothing.
        val still = scope.async {
            decoder.decode(PictureRequest(PictureSource.Bytes("bad CRASH".toByteArray()), false, 1_000, 100, false, front = true) { _, _ -> Wire.Plan(1, Wire.VIEW, 100, small = false) })
        }
        waitUntil("the still picture") { still.isCompleted }
        assertEquals(1, pictures.order.size)
        assertEquals(0, decoder.link.ends)
    }

    /** [n] more frames of a picture whose frames last 10 s: the clock moves only to where the next one is due, which is later than any limit. */
    private fun Screen.frames(n: Int) {
        val goal = seen.size + n
        waitUntil("frame $goal", 60_000) {
            seen.size >= goal || false.also {
                // One whose wait began anew while the clock moved is due already.
                loop.advance(0)
                loop.dueWithin(Wire.FRAME_MS + 1..FrameClock.MOST_MS + 1L)?.let(loop::advance)
            }
        }
    }

    /** One that repeats comes to no end of its own that could clear it. */
    @Test
    fun twoEndsFarApartDoNotStopOneThatRepeats() {
        system.frameAt = { _, _ -> Wire.Frame(FrameClock.MOST_MS, last = false) }
        for (act in listOf(Act.HANG, Act.VANISH, Act.CRASH)) {
            val name = "loop $act"
            val runs = system.films.size
            system.actAt = { _, n -> if (system.films.size == runs + 1 && n == 2 || system.films.size == runs + 2 && n == 80) act else Act.WELL }
            val s = Screen(name).start()
            waitUntil("$act: it plays") { s.seen.size == 1 }
            until("$act: the second run", 50) { system.films.size == runs + 2 }
            waitUntil("$act: it plays again") { s.seen.size == 2 }
            s.frames(78)
            if (act == Act.CRASH) {
                until("$act: no button", 50) { s.player.button.value == null }
                assertEquals(runs + 2, system.films.size)
            } else {
                until("$act: the third run", 50) { system.films.size == runs + 3 }
                s.frames(2)
                assertEquals(true, s.player.button.value)
            }
            s.stop()
            s.player.clear()
            waitUntil("let go") { system.process == null }
        }
    }

    @Test
    fun oneThatDoesNotMoveIsShownStill() {
        system.act = { Act.CANNOT }
        val s = Screen("one frame").start()
        waitUntil("shown still") { s.stills.get() == 1 }
        assertNull(s.player.button.value)
        assertEquals(0, s.seen.size)
        assertEquals(0, link().ends)
    }

    /** The system short of memory, say. */
    @Test
    fun anEndNothingExplainsOnlyMakesItRestUntilATap() {
        system.actAt = { _, n -> if (n == 2) Act.VANISH else Act.WELL }
        val s = Screen("large").start()
        until("it rests") { s.player.button.value == false }
        assertEquals(listOf(1, 1), s.seen.toList())
        loop.advance(30_000)
        assertEquals(2, system.order.size)
        // Each tap is one more run.
        s.player.toggle()
        until("it rests again") { system.order.size == 3 && s.player.button.value == false }
        system.actAt = { _, _ -> Act.WELL }
        s.player.toggle()
        s.sees(3)
        assertEquals(true, s.player.button.value)
        // Without a tap another look has only the still picture, with the button.
        s.stop()
        val again = Screen("large").start()
        waitUntil("shown still") { again.stills.get() == 1 }
        assertEquals(false, again.player.button.value)
        again.player.toggle()
        again.sees(2)
    }

    @Test
    fun withoutAProcessItIsStillAndPlaysOnceThereIsOne() {
        system.starts = null
        val s = Screen("gif").start()
        waitUntil("shown still") { s.stills.get() == 1 }
        assertEquals(false, s.player.button.value)
        assertTrue("the others are decoded", decoder.available.value)
        system.starts = true
        until("it plays by itself") { 2 in s.seen }
        assertEquals(true, s.player.button.value)
    }

    @Test
    fun homeAndBackStartsAnewUnlessItIsPaused() {
        val s = Screen("gif").start()
        s.sees(4)
        s.stop()
        decoder.hidden()
        waitUntil("ended") { system.process == null }
        val last = s.last!!
        assertFalse("it stays until then", last.picture.freed)
        decoder.shown()
        val before = s.seen.size
        s.start()
        waitUntil("from its first frame") { s.seen.size > before }
        assertEquals(1, s.seen[before])
        assertNotSame(last.reel, s.last!!.reel)
        s.player.toggle()
        loop.advance(1_000)
        s.stop()
        waitUntil("ended") { system.process == null }
        val paused = s.last
        val runs = system.order.size
        s.start()
        // Nothing is to happen.
        Thread.sleep(200)
        assertEquals(runs, system.order.size)
        assertSame(paused, s.last)
        assertEquals(0, link().ends)
    }
}
