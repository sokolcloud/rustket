package io.github.sokolcloud.rustket.decoder

import io.github.sokolcloud.rustket.WAIT_MS
import io.github.sokolcloud.rustket.app.Fetched
import io.github.sokolcloud.rustket.app.PictureErrors
import io.github.sokolcloud.rustket.app.PictureKind
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.ui.Picture
import io.github.sokolcloud.rustket.waitUntil
import java.io.IOException
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** The way to the picture process with a process that answers, dies, hangs or lies as told, on a clock the test moves. */
class DecoderLinkTest {
    private val loop = FakeLoop()
    private val system = FakeSystem(loop)
    private val scope = CoroutineScope(Dispatchers.Default)
    private val rested = CopyOnWriteArrayList<String>()

    @Volatile
    private var onRest: (String) -> Unit = {}
    private val changes = AtomicInteger()
    private val lines = CopyOnWriteArrayList<String>()
    private val threads = Executors.newCachedThreadPool { Thread(it).apply { isDaemon = true } }
    private val heif = CopyOnWriteArrayList<String>()

    @Volatile
    private var heifGate = CountDownLatch(0)

    private fun decoder(system: FakeSystem = this.system) = PictureDecoder(
        system, loop, threads, DecoderLink.IDLE_MS, { lines += it },
        object : PictureDecoderEvents {
            override fun availableChanged() {
                changes.incrementAndGet()
            }

            override fun restEnded(file: String) {
                rested += file
                onRest(file)
            }
        },
        HeifHere(loop, free = { it.freed = true }) { r ->
            heif += String(r.bytes).drop(HEIC.length)
            heifGate.await()
            FakePicture("heif")
        },
    )

    private val decoder by lazy { decoder().also { it.shown() } }

    @After
    fun stop() = scope.cancel()

    private fun request(name: String, heavy: Boolean = false, asked: Boolean = false, bytes: ByteArray = name.toByteArray()) =
        PictureRequest(bytes, heavy, 1_000, SIDE, asked) { _, _ -> Wire.Plan(1, Wire.FIT, SIDE, small = false) }

    private fun load(name: String, heavy: Boolean = false, asked: Boolean = false, from: PictureDecoder<FakePicture> = decoder): Deferred<Decoded<FakePicture>> =
        scope.async { from.decode(request(name, heavy, asked)) }

    private fun <T> Deferred<T>.now(): T = runBlocking { withTimeout(WAIT_MS) { await() } }

    /** Moves the clock in steps until [this] is there. */
    private fun <T> Deferred<T>.soon(most: Long = 60_000): T {
        var left = most
        waitUntil("an answer", 60_000) {
            if (!isCompleted && left > 0 && loop.working.isEmpty()) loop.advance(100).also { left -= 100 }
            isCompleted
        }
        return now()
    }

    private fun Decoded<FakePicture>.name() = (this as Decoded.Picture).picture.name

    @Test
    fun picturesComeBackEachWithItsOwn() {
        assertEquals((1..20).map { "p$it" }, (1..20).map { load("p$it") }.map { it.now().name() })
        assertEquals(1, system.processes.size)
        waitUntil("all closed but the mark's pipe") { system.open.get() == 1 }
        assertTrue(system.most.get() <= DecoderPolicy.PARALLEL)
    }

    @Test
    fun everyDeathUnbinds() {
        for (act in listOf(Act.CRASH, Act.MARK, Act.VANISH, Act.LIE, Act.HANG, Act.SHORT, Act.SILENT_PIXELS)) {
            val s = FakeSystem(loop)
            val d = decoder(s).also { it.shown() }
            var runs = 0
            s.act = { if (it == "bad" && runs++ == 0) act else Act.WELL }
            assertEquals("$act", "bad", load("bad", from = d).soon().name())
            assertEquals("$act", 2, s.processes.size)
            assertEquals("$act", 1, s.unbound.get())
            assertFalse("$act", s.processes[0].bound)
            assertTrue("$act", s.processes[1].bound)
            // The next picture is well there.
            assertEquals("good", load("good", from = d).soon().name())
            d.hidden()
            waitUntil("$act: nothing left open") { s.open.get() == 0 }
        }
    }

    @Test
    fun aPictureTheProcessDiesOnTwiceIsNotRunAThirdTime() {
        system.act = { if (it == "bad") Act.CRASH else Act.WELL }
        assertEquals(Decoded.Cannot, load("bad").soon())
        assertEquals(Decoded.Cannot, load("bad", asked = true).soon())
        assertEquals(listOf("bad", "bad"), system.order.toList())
        assertEquals("good", load("good").soon().name())
    }

    @Test
    fun aRestingPictureRunsOnceForEachTapAndSaysWhenItsRestIsOver() {
        system.act = { if (it == "large") Act.VANISH else Act.WELL }
        val first = load("large").soon()
        assertEquals(2, system.order.size)
        val file = (first as Decoded.Resting).file
        assertEquals(first, load("large").soon())
        assertEquals(2, system.order.size)
        assertEquals(first, load("large", asked = true).soon())
        assertEquals(3, system.order.size)
        loop.advance(DecoderPolicy.REST_MS)
        assertEquals(listOf(file), rested.toList())
        system.act = { Act.WELL }
        assertEquals("large", load("large").soon().name())
    }

    /** The loader over a decoder whose process always goes without a word. */
    @Test
    fun aRestingAvatarIsNotDownloadedAgainAndAgain() {
        var act = Act.VANISH
        system.act = { act }
        @Suppress("UNCHECKED_CAST")
        val decoder = decoder as PictureDecoder<android.graphics.Bitmap>
        val png = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13) + "IHDR".toByteArray() +
            byteArrayOf(0, 0, 0, 100, 0, 0, 0, 100, 8, 2, 0, 0, 0)
        val loader = PictureLoader(
            scope = scope,
            fetch = { _, _ -> Fetched(png, "image/png") },
            decode = { fetched, key -> Picture.decode(fetched, key, decoder) },
            sizeOf = Picture::sizeOf,
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = loop::now,
            available = { decoder.available.value },
        )
        onRest = loader::restEnded
        fun load(kind: PictureKind) = scope.async { loader.load(PictureLoader.Key("s", "u", SIDE, kind)) }
        // Its letter, and no download every 15 seconds, also when the network comes back.
        val letter = PictureLoader.Result.Failed(null, lasting = false)
        assertEquals(letter, load(PictureKind.AVATAR).soon())
        loop.advance(60_000)
        loader.retry("s")
        assertEquals(letter, load(PictureKind.AVATAR).soon())
        assertEquals(1, loader.downloads)
        // The same file in a message is a place to tap, without another run.
        val message = load(PictureKind.IMAGE).soon()
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), message)
        assertEquals(2, system.order.size)
        // A tap is one.
        loader.retryNow(PictureLoader.Key("s", "u", SIDE, PictureKind.IMAGE))
        assertEquals(message, load(PictureKind.IMAGE).soon())
        assertEquals(3, system.order.size)
        // When its rest is over the face is asked for again by itself, once.
        val told = loader.changes.value
        loop.advance(DecoderPolicy.REST_MS)
        assertEquals(told + 1, loader.changes.value)
        load(PictureKind.AVATAR).soon()
        assertEquals(4, system.order.size)
        // Shown well after a tap in a message, it is a face again too.
        act = Act.WELL
        val before = loader.changes.value
        loader.retryNow(PictureLoader.Key("s", "u", SIDE, PictureKind.IMAGE))
        load(PictureKind.IMAGE).soon()
        assertEquals(before + 1, loader.changes.value)
        load(PictureKind.AVATAR).soon()
        assertEquals(6, system.order.size)
    }

    /** A process that had the file "evil" ends over the next other one. */
    private fun harmedBy(end: Act): (String) -> Act {
        val harmed = CopyOnWriteArrayList<Any>()
        return { name ->
            val process = system.process
            when {
                name.startsWith("bad") -> Act.MARK
                name.startsWith("evil") -> Act.WELL.also { harmed += process ?: "none" }
                process in harmed -> end
                else -> Act.WELL
            }
        }
    }

    @Test
    fun aSuspectGetsAProcessThatHadNoOtherFile() {
        system.act = harmedBy(Act.VANISH)
        load("evil 0").now()
        val honest = load("honest")
        waitUntil("the first end") { system.processes.first().dead }
        loop.on {}
        loop.advance(1_000)
        // Another stranger's file goes before it, into the process it would have met.
        load("evil 1").now()
        assertEquals("honest", honest.soon().name())
        assertEquals(listOf("evil 0", "honest", "evil 1", "honest"), system.order.toList())
        assertEquals(3, system.processes.size)
        assertEquals("only the first ended by itself", 1, decoder.link.ends)
    }

    @Test
    fun whereOneStrikeConvictsItIsOnlyInAProcessOfItsOwn() {
        system.act = harmedBy(Act.MARK)
        repeat(2) { assertEquals(Decoded.Cannot, load("bad $it").soon()) }
        // Four ends within a minute: slow from now on.
        load("evil").now()
        assertEquals("honest", load("honest").now().name())
        // A bad one is out at its first end in a new process, and at the second after another file.
        for (i in 2..3) assertEquals(Decoded.Cannot, load("bad $i").now())
        assertEquals(
            listOf("bad 0", "bad 0", "bad 1", "bad 1", "evil", "honest", "honest", "bad 2", "bad 2", "bad 3"),
            system.order.toList(),
        )
    }

    @Test
    fun theEndOfAPauseIsNotMissed() {
        system.act = { if (it.startsWith("bad")) Act.MARK else Act.WELL }
        // Ten ends: two each, then one each.
        for (i in 0..7) assertEquals(Decoded.Cannot, load("bad $i").now())
        assertEquals(Decoded.NoDecoder, load("p").now())
        assertFalse(decoder.available.value)
        decoder.hidden()
        loop.on {}
        // It ends before anybody looks, and the app is back at that moment.
        loop.jump(DecoderPolicy.PAUSE_MS)
        decoder.shown()
        loop.on {}
        loop.advance(1)
        assertTrue(decoder.available.value)
        assertEquals("p", load("p").now().name())
    }

    @Test
    fun anInnocentPictureBesideABadOneIsShown() {
        var bad = 0
        system.act = { if (it == "bad" && bad++ < 2) Act.CRASH else Act.WAIT }
        val others = listOf(load("a"), load("b"))
        waitUntil("two inside") { system.inside.size == 2 }
        listOf("a", "b").forEach(system::release)
        val verdict = load("bad")
        assertEquals(listOf("a", "b"), others.map { it.soon().name() })
        assertEquals(Decoded.Cannot, verdict.soon())
    }

    @Test
    fun aStartThatNeverComesIsUnavailable() {
        system.starts = false
        val waiting = load("p")
        waitUntil("bound") { system.processes.size == 1 }
        loop.advance(DecoderLink.START_MS - 1)
        assertTrue(decoder.available.value)
        loop.advance(1)
        assertEquals(Decoded.NoDecoder, waiting.now())
        assertFalse(decoder.available.value)
        assertEquals(1, system.unbound.get())
        // While it is so nothing waits.
        assertEquals(Decoded.NoDecoder, load("q").now())
        // Tried again after 1, 5 and 30 seconds, then no more by itself.
        for ((i, pause) in listOf(1_000L, 5_000L, 30_000L).withIndex()) {
            loop.advance(pause - 1)
            assertEquals(1 + i, system.processes.size)
            loop.advance(1)
            assertEquals(2 + i, system.processes.size)
            loop.advance(DecoderLink.START_MS)
        }
        loop.advance(3_600_000)
        assertEquals(4, system.processes.size)
        // A person's tap tries it, and so does the app's return.
        system.starts = null
        decoder.asked()
        loop.on {}
        assertFalse(decoder.available.value)
        system.starts = true
        decoder.hidden()
        decoder.shown()
        waitUntil("available") { decoder.available.value }
        assertEquals("p", load("p").now().name())
        assertEquals(listOf("picture decoder: no connection", "picture decoder: back"), lines.toList())
    }

    @Test
    fun noConnectionNeverDecodesHere() {
        val refused = FakeSystem(loop).apply { starts = null }
        val stranger = FakeSystem(loop).apply { version = 99 }
        val noPipe = FakeSystem(loop).apply { pipesLeft = 0 }
        for (s in listOf(refused, stranger, noPipe)) {
            val d = decoder(s).also { it.shown() }
            assertEquals(Decoded.NoDecoder, load("p", from = d).now())
            assertFalse(d.available.value)
            assertEquals(0, s.order.size)
            waitUntil("closed") { s.open.get() == 0 }
        }
        assertEquals(emptyList<String>(), heif.toList())
    }

    @Test
    fun aStuckCallGivesItsThreadUp() {
        system.immortal = true
        // Each only at its first run.
        system.act = { name -> if (name.startsWith("stuck") && system.order.count { it == name } == 1) Act.HANG else Act.WELL }
        repeat(DecoderLink.MAX_STUCK) { i ->
            assertTrue(decoder.available.value)
            // The first makes it a suspect; other files after that, or it would be convicted.
            val stuck = load("stuck $i")
            waitUntil("inside") { "stuck $i" in system.inside }
            loop.advance(Wire.decodeMs(100, 100))
            assertFalse(system.processes.last().bound)
            loop.advance(DecoderLink.STUCK_MS)
            if (i < DecoderLink.MAX_STUCK - 1) {
                assertEquals("stuck $i", stuck.soon().name())
            } else {
                assertEquals(Decoded.NoDecoder, stuck.now())
            }
        }
        assertFalse(decoder.available.value)
        loop.advance(3_600_000)
        decoder.hidden()
        decoder.shown()
        decoder.asked()
        assertEquals(Decoded.NoDecoder, load("good").now())
        // They come back at last: what they bring is let go, and pictures are decoded again.
        repeat(3) { system.release("stuck $it") }
        waitUntil("available") { decoder.available.value }
        assertEquals("good", load("good").now().name())
        waitUntil("closed but the mark's pipe") { system.open.get() == 1 }
    }

    @Test
    fun idleAndHiddenLetGo() {
        load("p").now()
        loop.on {}
        loop.advance(DecoderLink.IDLE_MS - 1)
        assertTrue(system.processes.single().bound)
        loop.advance(1)
        assertFalse(system.processes.single().bound)
        // Only when it is needed again.
        assertEquals(1, system.processes.size)
        load("q").now()
        loop.on {}
        decoder.hidden()
        assertFalse(decoder.available.value)
        loop.on {}
        assertFalse(system.processes[1].bound)
        assertEquals(Decoded.NoDecoder, load("r").now())
        decoder.shown()
        assertTrue(decoder.available.value)
        assertEquals(2, system.processes.size)
        assertEquals(End.LetGo.toString(), "LetGo")
        assertEquals(0, decoder.link.ends)
    }

    @Test
    fun whatRunsWhenTheAppIsHiddenHasTwoSecondsAndNoBlame() {
        system.act = { Act.WAIT }
        val (first, second) = listOf("first", "second").map { load(it) }
        waitUntil("both inside") { system.inside.size == 2 }
        decoder.hidden()
        system.release("first")
        assertEquals("first", first.now().name())
        assertFalse(second.isCompleted)
        assertTrue(system.processes.single().bound)
        loop.advance(DecoderLink.LAST_MS)
        assertEquals(Decoded.NoDecoder, second.now())
        assertFalse(system.processes.single().bound)
        // Back again: at once, not as a suspect.
        system.act = { Act.WELL }
        decoder.shown()
        assertEquals("second", load("second").now().name())
    }

    @Test
    fun aReturnWithinTheTwoSecondsKeepsTheProcess() {
        system.act = { Act.WAIT }
        val p = load("p")
        waitUntil("inside") { system.inside.size == 1 }
        decoder.hidden()
        loop.advance(500)
        decoder.shown()
        loop.advance(DecoderLink.LAST_MS - 600)
        system.release("p")
        assertEquals("p", p.now().name())
        assertTrue(system.processes.single().bound)
    }

    @Test
    fun aCancelledCallClosesItsBuffers() {
        system.act = { if (it == "gone") Act.WAIT else Act.WELL }
        val gone = load("gone")
        waitUntil("inside") { system.inside.size == 1 }
        gone.cancel()
        system.release("gone")
        waitUntil("decoded for nobody") { system.sheets.size == 1 }
        waitUntil("freed") { system.sheets.single().freed }
        waitUntil("closed") { system.open.get() == 1 }
        assertEquals("the process stays", 1, system.processes.size)
    }

    @Test
    fun whoLeavesTheQueueIsNotDecoded() {
        system.act = { Act.WAIT }
        val inside = (1..3).map { load("p$it") }
        waitUntil("three inside") { system.inside.size == 3 }
        val gone = load("gone")
        val last = load("last")
        loop.on {}
        runBlocking { gone.job.cancel() }
        (1..3).forEach { system.release("p$it") }
        system.release("last")
        (inside + last).forEach { it.now() }
        assertFalse("gone" in system.order)
    }

    @Test
    fun aBufferThatCannotBeMadeIsAPassingFailure() {
        class ErrnoException : Exception("EMFILE")
        load("first").now()
        for (e in listOf(IOException("x"), ErrnoException())) {
            for (left in 0..1) {
                system.noPipe = { e }
                system.pipesLeft = left
                assertEquals(Decoded.Passing, load("p").now())
                system.pipesLeft = Int.MAX_VALUE
                assertEquals("p", load("p").now().name())
            }
        }
        waitUntil("closed") { system.open.get() == 1 }
        assertEquals("nobody's fault", 1, system.processes.size)
    }

    @Test
    fun aStuckHeifHoldsUpNobodyElse() {
        fun heic(name: String) = scope.async { decoder.decode(request(name, bytes = (HEIC + name).toByteArray())) }
        assertEquals("heif", heic("0").now().name())
        heifGate = CountDownLatch(1)
        val stuck = heic("1")
        waitUntil("the first is in") { heif.size == 2 }
        val behind = heic("2")
        assertEquals("p", load("p").now().name())
        loop.advance(HeifHere.LIMIT_MS)
        assertEquals(Decoded.Cannot, stuck.now())
        assertEquals(Decoded.Cannot, behind.now())
        assertEquals(Decoded.Cannot, heic("3").now())
        assertEquals(listOf("0", "1"), heif.toList())
        // Its thread comes back: the next one is decoded.
        heifGate.countDown()
        waitUntil("decoded again") { heic("4").now() is Decoded.Picture }
        assertFalse("ftyp" in system.order.joinToString())
    }

    @Test
    fun aSessionNumberIsNeverUsedTwice() {
        system.act = { if (it == "bad") Act.MARK else Act.WELL }
        (1..10).map { load("p$it") }.forEach { it.now() }
        load("bad").soon()
        (1..10).map { load("q$it") }.forEach { it.soon() }
        assertEquals(system.sessionIds.size, system.sessionIds.toSet().size)
        assertTrue(system.sessionIds.size >= 22)
    }

    @Test
    fun theMarkIsReadWithoutWaiting() {
        // Without a mark the clock has to run for a second; with one it stands still.
        system.act = { Act.MARK }
        val at = loop.now()
        assertEquals(Decoded.Cannot, load("bad").now())
        assertEquals(at, loop.now())
        assertEquals(End.Marked, decoder.link.lastEnd)
        system.act = { Act.VANISH }
        val vanished = load("vanished")
        waitUntil("gone") { system.order.last() == "vanished" && system.processes.last().dead }
        loop.on {}
        assertFalse(vanished.isCompleted)
        loop.advance(1_000)
        assertEquals(End.Unexplained, decoder.link.lastEnd)
    }

    @Test
    fun aRecordOfAnEarlierChildDoesNotCount() {
        system.act = { Act.VANISH }
        // The pid of the first process, from long before.
        system.records[100] = loop.now() - 1
        val p = load("p")
        waitUntil("gone") { system.processes.firstOrNull()?.dead == true }
        loop.on {}
        loop.advance(1_000)
        assertEquals(End.Unexplained, decoder.link.lastEnd)
        p.cancel()
    }

    @Test
    fun aReadEndsWithTheSessionsTime() {
        system.act = { if (it == "silent") Act.SILENT_PIXELS else Act.WELL }
        val silent = load("silent")
        waitUntil("decoded") { system.order.size == 1 && system.inside.isEmpty() }
        loop.on {}
        loop.advance(Wire.decodeMs(100, 100) - 1)
        assertTrue(system.processes.first().bound)
        loop.advance(1)
        waitUntil("let go") { !system.processes.first().bound }
        assertTrue(decoder.link.lastEnd is End.Blamed)
        assertEquals(Decoded.Cannot, silent.soon())
    }

    /** Where letting go does not end the process, its pipe stays open: the reader comes back by the clock. */
    @Test
    fun aReadEndsAtItsTimeWithoutTheProcessesHelp() {
        system.immortal = true
        system.act = { if (it == "silent" && system.order.size == 1) Act.SILENT_PIXELS else Act.WELL }
        val silent = load("silent")
        waitUntil("decoded") { system.order.size == 1 && system.inside.isEmpty() }
        loop.on {}
        loop.advance(Wire.decodeMs(100, 100))
        // The clock stands still: not after STUCK_MS only.
        waitUntil("asked again") { system.order.size == 2 }
        assertEquals("silent", silent.soon().name())
    }

    @Test
    fun aSourceNobodyReadsEndsAtItsTime() {
        system.unread.set(1)
        val large = scope.async { decoder.decode(request("large", bytes = ByteArray(200_000) { 'x'.code.toByte() })) }
        waitUntil("begun") { system.sessionIds.size == 1 }
        loop.on {}
        loop.advance(Wire.SOURCE_MS)
        waitUntil("let go") { !system.processes.first().bound }
        assertTrue(large.soon() is Decoded.Picture)
        decoder.hidden()
        waitUntil("closed") { system.open.get() == 0 }
    }

    @Test
    fun everyDescriptorIsClosed() {
        val acts = Act.entries - Act.WAIT
        var i = 0
        system.act = { acts[i++ % acts.size] }
        (1..30).forEach { load("p$it").soon(400_000) }
        decoder.hidden()
        loop.advance(DecoderLink.LAST_MS)
        waitUntil("closed") { system.open.get() == 0 }
        // A start that fails leaves nothing open either.
        system.version = 99
        decoder.shown()
        load("q").soon()
        waitUntil("closed after a failed start") { system.open.get() == 0 }
        assertTrue(system.processes.none { it.bound })
    }

    @Test
    fun aCallThatBreaksOffInALivingProcessIsALie() {
        // The pixels end too early, and nobody dies.
        system.act = { if (it == "short") Act.SHORT else Act.WELL }
        val short = load("short")
        waitUntil("broken off") { system.order.size == 1 && system.inside.isEmpty() }
        assertEquals(Decoded.Cannot, short.soon())
        assertTrue(decoder.link.lastEnd is End.Blamed)
        assertEquals(2, system.order.size)
    }

    @Test
    fun aProcessNobodyIsInMayDie() {
        load("p").now()
        loop.on {}
        val first = system.process
        first?.die()
        loop.on {}
        assertTrue(decoder.available.value)
        assertEquals("q", load("q").now().name())
        assertNotSame(first, system.process)
    }

    @Test
    fun twoThatDieBeforeTheirFirstPictureCloseTheWayForAWhile() {
        fun start() {
            decoder.expect()
            waitUntil("started") { loop.on { system.process != null && decoder.link.pid == system.process?.pid } }
            system.process?.die()
            loop.on {}
        }
        repeat(2) { start() }
        assertFalse(decoder.available.value)
        // A tap or the app's return is one more try.
        for (again in listOf({ decoder.asked() }, { decoder.hidden().also { decoder.shown() } })) {
            again()
            loop.on {}
            assertTrue(decoder.available.value)
            start()
            assertFalse(decoder.available.value)
        }
        assertEquals(Decoded.NoDecoder, load("p").now())
        loop.advance(DecoderPolicy.CLOSED_MS)
        assertTrue(decoder.available.value)
        assertEquals("p", load("p").now().name())
    }

    @Test
    fun availableIsToldOnceForEachChange() {
        assertTrue(decoder.available.value)
        decoder.shown()
        assertEquals(1, changes.get())
        decoder.hidden()
        decoder.hidden()
        assertEquals(2, changes.get())
        assertNull(system.process)
        assertSame(decoder.available, decoder.available)
    }

    private companion object {
        const val SIDE = 10
        const val HEIC = "\u0000\u0000\u0000\u0010ftypheic\u0000\u0000\u0000\u0000"
    }
}
