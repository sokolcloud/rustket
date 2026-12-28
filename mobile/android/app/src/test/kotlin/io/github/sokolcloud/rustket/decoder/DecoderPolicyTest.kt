package io.github.sokolcloud.rustket.decoder

import io.github.sokolcloud.rustket.decoder.DecoderPolicy.Ticket
import io.github.sokolcloud.rustket.decoder.DecoderPolicy.Verdict
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The order of the pictures, and what follows when the process that decodes them ends, on a clock the test moves. */
class DecoderPolicyTest {
    private var time = 1_000_000L
    private val policy = DecoderPolicy({ time }, old = false)
    private val oldPolicy = DecoderPolicy({ time }, old = true)

    private fun ticket(file: String, heavy: Boolean = false, asked: Boolean = false) = Ticket(file, heavy, asked)

    private fun DecoderPolicy.put(file: String, heavy: Boolean = false, asked: Boolean = false): Ticket =
        ticket(file, heavy, asked).also { assertNull("$file waits", admit(it)) }

    private fun DecoderPolicy.startNext(): Ticket? = next()?.also(::started)

    /** Starts what may run now. */
    private fun DecoderPolicy.startAll(): List<String> = generateSequence { startNext() }.map { it.file }.toList()

    /** Runs [file] alone until its process ends for [why]; what is settled by it. */
    private fun DecoderPolicy.runInto(why: End, file: String, asked: Boolean = false): List<Verdict> {
        val t = put(file, asked = asked)
        assertEquals(t, startNext())
        ended(why, listOf(t))
        return settled().map { it.second }
    }

    @Test
    fun aDeathIsTriedOnceMoreAlone() {
        val bad = policy.put("bad")
        policy.startNext()
        policy.ended(End.Marked, listOf(bad))
        assertEquals(emptyList<Any>(), policy.settled())
        val other = policy.put("other")
        assertEquals(other, policy.startNext())
        // Not beside another one, nor another beside it.
        assertNull(policy.next())
        policy.finished(other, well = true)
        assertEquals(bad, policy.startNext())
        policy.put("third")
        assertNull(policy.next())
    }

    @Test
    fun theSecondStrikeConvicts() {
        assertEquals(emptyList<Verdict>(), policy.runInto(End.Crashed, "bad"))
        val again = policy.startNext()!!
        policy.ended(End.Crashed, listOf(again))
        assertEquals(listOf(again to Verdict.CONVICTED), policy.settled())
        // One that comes out well between is innocent again.
        policy.runInto(End.Crashed, "once")
        policy.finished(policy.startNext()!!, well = true)
        assertFalse(policy.isSuspect("once"))
        assertEquals(emptyList<Verdict>(), policy.runInto(End.Crashed, "once"))
    }

    /** [file] runs, plays well for [ms] and is still there. */
    private fun play(file: String, ms: Long, asked: Boolean = false): Ticket {
        val t = policy.put(file, asked = asked)
        assertEquals(t, policy.startNext())
        goesOn(t, ms)
        return t
    }

    private fun goesOn(t: Ticket, ms: Long) = repeat((ms / DecoderPolicy.PLAYED_MS).toInt()) {
        time += DecoderPolicy.PLAYED_MS
        policy.played(t)
    }

    /** A picture that repeats without an end never comes out well. */
    @Test
    fun whatMayBeThePhonesDoingPassesFromOneThatPlaysOn() {
        for (why in listOf<(Ticket) -> End>({ End.Unexplained }, { End.Blamed(it, late = true) })) {
            val file = "loop ${why(ticket("x"))::class}"
            repeat(5) { turn ->
                val t = play(file, 2 * DecoderPolicy.REST_MS)
                assertFalse(policy.isSuspect(file))
                policy.ended(why(t), listOf(t))
                assertEquals("end $turn", emptyList<Any>(), policy.settled())
                assertTrue(policy.isSuspect(file))
                policy.leave(t)
            }
            // Soon after one that is not forgotten yet.
            val t = play(file, DecoderPolicy.PLAYED_MS)
            assertTrue(policy.isSuspect(file))
            policy.ended(why(t), listOf(t))
            assertEquals(1, policy.settled().size)
        }
    }

    @Test
    fun whatIsTheFilesOwnStaysHoweverLongItPlays() {
        for (why in listOf<(Ticket) -> End>({ End.Crashed }, { End.Marked }, { End.Blamed(it) })) {
            val file = "bad ${why(ticket("x"))}"
            policy.runInto(why(ticket(file)).let { if (it is End.Blamed) End.Crashed else it }, file)
            policy.drain()
            val t = play(file, 5 * DecoderPolicy.REST_MS)
            assertTrue(policy.isSuspect(file))
            policy.ended(why(t), listOf(t))
            assertEquals(listOf(t to Verdict.CONVICTED), policy.settled())
        }
    }

    /** However long it plays before each: no more often than one that ends at once and is let run after each rest. */
    @Test
    fun oneThatEndsItsProcessAgainAndAgainGainsNothingByPlayingBefore() {
        fun ends(playedMs: Long): Int {
            val file = "for ever $playedMs"
            val until = time + 100 * DecoderPolicy.REST_MS
            var ends = 0
            while (time < until) {
                time += DecoderPolicy.PAUSE_BEFORE_RETRY_MS
                policy.rested()
                val t = ticket(file)
                if (policy.admit(t) != null) continue
                assertEquals(t, policy.startNext())
                goesOn(t, playedMs)
                policy.ended(End.Unexplained, listOf(t))
                policy.drain()
                ends++
            }
            return ends
        }
        val atOnce = ends(0)
        for (minutes in listOf(1L, 2, 5, 9, 10, 11, 20, 30)) {
            val ends = ends(minutes * 60_000)
            assertTrue("$minutes min: $ends, at once: $atOnce", ends <= atOnce)
        }
    }

    @Test
    fun threeInTheChildRunAgainOneByOne() {
        val three = listOf("a", "b", "c").map { policy.put(it) }
        assertEquals(listOf("a", "b", "c"), policy.startAll())
        policy.put("d")
        assertNull(policy.next())
        policy.ended(End.Marked, three)
        assertEquals(listOf("d"), policy.startAll())
    }

    @Test
    fun theInnocentAreShown() {
        val three = listOf("a", "bad", "c").map { policy.put(it) }
        policy.startAll()
        policy.ended(End.Crashed, three)
        val shown = mutableListOf<String>()
        while (true) {
            val t = policy.startNext() ?: break
            if (t.file == "bad") policy.ended(End.Crashed, listOf(t)) else shown += t.file.also { policy.finished(t, well = true) }
            policy.settled()
        }
        assertEquals(listOf("a", "c"), shown)
        assertTrue(policy.isConvicted("bad"))
        assertFalse(policy.isSuspect("a") || policy.isSuspect("c"))
    }

    @Test
    fun whatWaitedGoesBeforeSuspects() {
        policy.runInto(End.Marked, "bad")
        policy.put("heavy 1", heavy = true)
        policy.put("heavy 2", heavy = true)
        val light = policy.put("light")
        assertEquals(light, policy.startNext())
        assertEquals("heavy 1", policy.startNext()?.file)
        // One heavy one at a time.
        assertNull(policy.startNext())
        policy.leave(policy.drain().first { it.file == "heavy 2" })
    }

    /** The viewer's picture: a room full of others does not hold it up. */
    @Test
    fun whatAPersonLooksAtAloneGoesFirst() {
        fun front(file: String, heavy: Boolean) = Ticket(file, heavy, asked = false, front = true).also { assertNull(policy.admit(it)) }
        policy.runInto(End.Marked, "bad")
        for (i in 1..5) policy.put("light $i")
        policy.put("heavy 1", heavy = true)
        val first = front("viewer 1", heavy = true)
        assertEquals(first, policy.startNext())
        front("viewer 2", heavy = true)
        // One heavy one at a time all the same, and what is light goes on meanwhile.
        assertEquals(listOf("light 1", "light 2"), policy.startAll())
        policy.finished(first, well = true)
        assertEquals("viewer 2", policy.startNext()?.file)
        assertNull(policy.startNext())
    }

    @Test
    fun anEndNothingExplainsIsRememberedUntilItComesOutWell() {
        policy.runInto(End.Marked, "bad")
        assertFalse(policy.endedAlone("bad"))
        policy.finished(policy.startNext()!!, well = true)
        policy.runInto(End.Unexplained, "large")
        assertTrue(policy.endedAlone("large"))
        time += DecoderPolicy.PAUSE_BEFORE_RETRY_MS
        policy.finished(policy.startNext()!!, well = true)
        assertFalse(policy.endedAlone("large"))
        // Two in the process: either may have been too much.
        val two = listOf("c", "d").map { file -> policy.put(file) }
        repeat(2) { policy.startNext() }
        policy.ended(End.Unexplained, two)
        for (file in listOf("c", "d")) assertFalse(policy.endedAlone(file))
    }

    @Test
    fun aHeavyOneWaitsForTheOtherAndTheLightOnesPass() {
        val first = policy.put("heavy 1", heavy = true)
        policy.put("heavy 2", heavy = true)
        policy.put("light 1")
        policy.put("light 2")
        assertEquals(listOf("light 1", "light 2", "heavy 1"), policy.startAll())
        policy.finished(first, well = true)
        assertEquals(listOf("heavy 2"), policy.startAll())
    }

    @Test
    fun theLateOneIsToBlame() {
        val (a, late, c) = listOf("a", "late", "c").map { policy.put(it) }
        policy.startAll()
        policy.ended(End.Blamed(late), listOf(a, late, c))
        assertEquals(emptyList<Any>(), policy.settled())
        // The others start again as if nothing had been.
        assertEquals(listOf("a", "c"), policy.startAll())
        assertTrue(policy.isSuspect("late"))
    }

    @Test
    fun aConvictedPictureNeverGoesInAgain() {
        policy.runInto(End.Crashed, "bad")
        policy.ended(End.Crashed, listOf(policy.startNext()!!))
        policy.settled()
        time += 100_000_000
        // Whoever asks, at whatever size, also a person.
        assertEquals(Verdict.CONVICTED, policy.admit(ticket("bad")))
        assertEquals(Verdict.CONVICTED, policy.admit(ticket("bad", asked = true)))
        assertNull(policy.next())
    }

    @Test
    fun twoSizesOfOneFileAreOneStrike() {
        val two = List(2) { policy.put("bad") }
        policy.startAll()
        policy.ended(End.Crashed, two)
        assertEquals(emptyList<Any>(), policy.settled())
        assertFalse(policy.isConvicted("bad"))
    }

    @Test
    fun theRegisterIsBounded() {
        repeat(DecoderPolicy.MAX_FILES + 50) {
            policy.runInto(End.Marked, "file $it")
            policy.drain()
            time += DecoderPolicy.WINDOW_MS + DecoderPolicy.SLOW_MS
        }
        assertEquals(DecoderPolicy.MAX_FILES, policy.known)
        assertTrue(policy.isSuspect("file ${DecoderPolicy.MAX_FILES + 49}"))
    }

    @Test
    fun aStrikeOutlivesItsCaller() {
        val t = policy.put("bad")
        policy.startNext()
        policy.ended(End.Crashed, listOf(t))
        policy.leave(t)
        assertNull(policy.next())
        // Its row is scrolled back: a suspect as before.
        val back = policy.put("bad")
        assertEquals("light", policy.put("light").let { policy.startNext()?.file })
        policy.finished(policy.drain().first(), well = false)
        assertEquals("bad", back.file)
        assertTrue(policy.isSuspect("bad"))
    }

    @Test
    fun anUnexplainedEndConvictsNobody() {
        for (p in listOf(policy, oldPolicy)) {
            repeat(20) {
                p.runInto(End.Unexplained, "large", asked = true)
                p.drain()
                time += DecoderPolicy.WINDOW_MS + DecoderPolicy.REST_MS
                assertFalse(p.isConvicted("large"))
            }
        }
    }

    /** Its process has nobody else in it. */
    @Test
    fun aMovingPictureIsConvictedByStrikesOnly() {
        val moving = DecoderPolicy({ time }, old = false, parallel = 1)
        repeat(20) {
            moving.runInto(End.Unexplained, "gif", asked = true)
            moving.drain()
            time += DecoderPolicy.WINDOW_MS + DecoderPolicy.REST_MS
            assertFalse(moving.isConvicted("gif"))
        }
        // The one the person went on from ends for the next.
        repeat(3) { assertEquals(emptyList<Verdict>(), moving.runInto(End.LetGo, "left")).also { moving.drain() } }
        assertFalse(moving.isSuspect("left"))
        moving.runInto(End.Crashed, "bad")
        val next = moving.put("next")
        moving.put("third")
        assertEquals(next, moving.startNext())
        assertNull("one at a time", moving.next())
        moving.finished(next, well = false)
        moving.finished(moving.startNext()!!, well = false)
        moving.ended(End.Crashed, listOf(moving.startNext()!!))
        assertEquals(listOf(Verdict.CONVICTED), moving.settled().map { it.second })
    }

    @Test
    fun anUnexplainedEndIsTriedOnceMoreAloneThenRests() {
        assertEquals(emptyList<Verdict>(), policy.runInto(End.Unexplained, "large"))
        val again = policy.wakeAt()!!
        assertEquals(time + 5_000, again)
        assertNull(policy.next())
        // Others do not wait for that.
        val other = policy.put("other")
        assertEquals(other, policy.startNext())
        time = again
        assertNull(policy.next())
        policy.finished(other, well = true)
        val t = policy.startNext()!!
        assertTrue(t.alone)
        policy.ended(End.Unexplained, listOf(t))
        assertEquals(listOf(t to Verdict.RESTING), policy.settled())
        assertEquals(Verdict.RESTING, policy.admit(ticket("large")))
    }

    private fun rest(file: String) {
        policy.runInto(End.Unexplained, file)
        time += 5_000
        policy.ended(End.Unexplained, listOf(policy.startNext()!!))
        policy.settled()
    }

    @Test
    fun aRestEndsByATapOrAfterTenMinutes() {
        rest("large")
        val asked = policy.put("large", asked = true)
        assertEquals(asked, policy.startNext())
        assertTrue("its rest is over", policy.finished(asked, well = true))
        assertNull(policy.admit(ticket("large")))
        policy.drain()

        rest("other")
        time += DecoderPolicy.REST_MS - 1
        assertEquals(Verdict.RESTING, policy.admit(ticket("other")))
        assertEquals(emptyList<String>(), policy.rested())
        assertEquals(time + 1, policy.wakeAt())
        time += 1
        assertEquals(listOf("other"), policy.rested())
        assertEquals("told once", emptyList<String>(), policy.rested())
        policy.put("other")
        // Not innocent by that: alone.
        assertTrue(policy.startNext()!!.alone)
    }

    @Test
    fun theNextUnexplainedEndAfterATapRestsAnew() {
        rest("large")
        time += 500_000
        assertEquals(listOf(Verdict.RESTING), policy.runInto(End.Unexplained, "large", asked = true))
        time += DecoderPolicy.REST_MS - 1
        assertEquals(Verdict.RESTING, policy.admit(ticket("large")))
        // Each tap is one run.
        assertNull(policy.admit(ticket("large", asked = true)))
    }

    @Test
    fun theMarkIsAStrikeWithoutARecord() {
        policy.runInto(End.Marked, "bad")
        assertTrue(policy.isSuspect("bad"))
        // At once, not after the pause of an unexplained end.
        assertEquals("bad", policy.next()?.file)
    }

    @Test
    fun lateOnesSlowDownThenPauseToo() = slowThenPause { End.Blamed(it) }

    @Test
    fun unexplainedEndsSlowDownThenPauseToo() = slowThenPause { End.Unexplained }

    /** How many of three good pictures run at once now. */
    private fun atOnce(): Int {
        val good = listOf("a", "b", "c").map { policy.put(it) }
        return policy.startAll().size.also {
            policy.drain()
            good.forEach { policy.finished(it, well = true) }
        }
    }

    private fun slowThenPause(why: (Ticket) -> End) {
        fun bad(i: Int) {
            val t = policy.put("bad $i")
            assertEquals(t, policy.startNext())
            policy.ended(why(t), listOf(t))
            policy.settled()
            policy.drain()
            time += 100
        }
        repeat(3) { bad(it) }
        assertEquals(3, atOnce())
        bad(3)
        assertEquals(1, atOnce())
        for (i in 4..8) bad(i)
        assertTrue(policy.closed <= time)
        bad(9)
        assertTrue(policy.closed > time)
    }

    @Test
    fun aBadRoomGoesOneByOneThenConvictsAtOnceThenPauses() {
        fun bad(i: Int): List<Verdict> = policy.runInto(End.Marked, "bad $i").also { policy.drain() }
        repeat(3) { assertEquals(emptyList<Verdict>(), bad(it)) }
        val open = listOf("a", "b", "c").map { policy.put(it) }
        assertEquals(3, policy.startAll().size)
        open.forEach { policy.finished(it, well = true) }
        assertEquals(emptyList<Verdict>(), bad(3))
        // The fourth within a minute: one at a time.
        val slow = listOf("a", "b").map { policy.put(it) }
        assertEquals(listOf("a"), policy.startAll())
        policy.finished(slow[0], well = true)
        assertEquals(listOf("b"), policy.startAll())
        policy.finished(slow[1], well = true)
        for (i in 4..8) assertEquals(listOf(Verdict.CONVICTED), bad(i))
        assertTrue(policy.closed <= time)
        bad(9)
        assertEquals(time + 30_000, policy.closed)
        // Five minutes later as before.
        time += DecoderPolicy.SLOW_MS
        listOf("a", "b", "c").forEach { policy.put(it) }
        assertEquals(3, policy.startAll().size)
    }

    @Test
    fun oldAndroidRestsAtTheFirstOne() {
        assertEquals(listOf(Verdict.RESTING), oldPolicy.runInto(End.Unexplained, "large"))
        time += 100 * DecoderPolicy.REST_MS
        assertEquals("only a tap ends it", Verdict.RESTING, oldPolicy.admit(ticket("large")))
        assertNull(oldPolicy.wakeAt())
        assertEquals(listOf(Verdict.RESTING), oldPolicy.runInto(End.Unexplained, "large", asked = true))
        val tapped = oldPolicy.put("large", asked = true)
        oldPolicy.startNext()
        assertTrue(oldPolicy.finished(tapped, well = true))
        assertNull(oldPolicy.admit(ticket("large")))
    }

    @Test
    fun oldAndroidRunsOneAndConvictsAtOnce() {
        listOf("a", "b").forEach { oldPolicy.put(it) }
        assertEquals(listOf("a"), oldPolicy.startAll())
        oldPolicy.finished(oldPolicy.drain().first(), well = false)
        val p = DecoderPolicy({ time }, old = true)
        assertEquals(listOf(Verdict.CONVICTED), p.runInto(End.Marked, "bad"))
    }

    @Test
    fun aDeathWhileHiddenCountsForNothing() {
        val t = policy.put("photo")
        policy.startNext()
        time += 100
        policy.hidden()
        time += 200
        policy.shown()
        policy.ended(End.Unexplained, listOf(t))
        assertEquals(emptyList<Any>(), policy.settled())
        assertFalse(policy.isSuspect("photo"))
        // Nor does its being late.
        policy.startNext()
        policy.hidden()
        policy.ended(End.Blamed(t), listOf(t))
        assertFalse(policy.isSuspect("photo"))
        // One that started after the return is judged.
        time += 1
        policy.shown()
        policy.startNext()
        policy.ended(End.Blamed(t), listOf(t))
        assertTrue(policy.isSuspect("photo"))
    }

    @Test
    fun aHideExplainsNeitherAMarkNorACrash() {
        for (why in listOf(End.Marked, End.Crashed)) {
            val t = policy.put("$why")
            policy.startNext()
            policy.hidden()
            policy.ended(why, listOf(t))
            assertTrue("$why", policy.isSuspect("$why"))
            policy.shown()
            policy.drain()
        }
    }

    @Test
    fun aDeathWithNobodyInItCountsForNothingButTwoCloseTheLink() {
        policy.endedEmpty(useful = false)
        assertTrue(policy.closed <= time)
        time += DecoderPolicy.WINDOW_MS
        policy.endedEmpty(useful = false)
        assertTrue(policy.closed <= time)
        // One that had finished a picture is no such death.
        policy.endedEmpty(useful = true)
        assertTrue(policy.closed <= time)
        policy.endedEmpty(useful = false)
        assertEquals(time + 300_000, policy.closed)
        assertEquals(policy.closed, policy.wakeAt())
    }

    @Test
    fun aReturnOrATapOpensThatWayForOneMore() {
        assertFalse(policy.reopen())
        repeat(2) { policy.endedEmpty(useful = false) }
        assertTrue(policy.reopen())
        assertTrue(policy.closed <= time)
        // One more is enough to close it again.
        time += 1_000
        policy.endedEmpty(useful = false)
        assertEquals(time + 300_000, policy.closed)
        // The pause of a bad room is not opened so.
        time += 300_000
        repeat(DecoderPolicy.PAUSE_AFTER) { policy.runInto(End.Marked, "bad $it").also { policy.drain() } }
        assertFalse(policy.reopen())
        assertTrue(policy.closed > time)
    }

    /** The process had another file before: that one may have harmed it. */
    @Test
    fun anEndInAProcessThatHadAnotherFileConvictsNobody() {
        fun DecoderPolicy.end(why: End, fresh: Boolean): List<Verdict> {
            time += 10_000
            val t = startNext() ?: put("honest").also { startNext() }
            ended(why, listOf(t), fresh)
            return settled().map { it.second }
        }
        repeat(3) { assertEquals(emptyList<Verdict>(), policy.end(End.Marked, fresh = false)) }
        assertTrue(policy.isSuspect("honest"))
        assertEquals("alone in a new one", listOf(Verdict.CONVICTED), policy.end(End.Marked, fresh = true))

        val unexplained = DecoderPolicy({ time }, old = false)
        repeat(3) { assertEquals(emptyList<Verdict>(), unexplained.end(End.Unexplained, fresh = false)) }
        assertEquals(listOf(Verdict.RESTING), unexplained.end(End.Unexplained, fresh = true))

        // Neither where one strike is enough.
        assertEquals(emptyList<Verdict>(), oldPolicy.end(End.Marked, fresh = false))
        assertEquals(listOf(Verdict.CONVICTED), oldPolicy.end(End.Marked, fresh = true))
        val slow = DecoderPolicy({ time }, old = false)
        repeat(DecoderPolicy.SLOW_AFTER) { slow.runInto(End.Marked, "bad $it").also { slow.drain() } }
        assertEquals(emptyList<Verdict>(), slow.end(End.Marked, fresh = false))
        assertEquals(listOf(Verdict.CONVICTED), slow.end(End.Marked, fresh = true))
    }
}
