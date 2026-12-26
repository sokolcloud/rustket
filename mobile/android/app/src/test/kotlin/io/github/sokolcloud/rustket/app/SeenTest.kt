package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.time.ZoneId
import kotlin.math.exp
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * What of a moving list counts as seen: the rules against `mobile/rules/seen.json`
 * (docs/mobile.md, "Rule tables"), and a room under a finger, frame by frame, as the facade takes
 * its reports (all between two of one viewing was seen).
 */
class SeenTest {
    private val table by lazy { RuleTable("seen.json", "settled", "gap") }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    private suspend fun <T> StateFlow<T>.await(what: String, until: (T) -> Boolean): T = try {
        withTimeout(20_000) { first(until) }
    } catch (e: TimeoutCancellationException) {
        throw AssertionError("$what did not come: $value", e)
    }

    @Test
    fun whichFramesAreSettled() = table.run("settled") { case ->
        val frame = 1_000_000_000L / case.long("rate")
        val rule = SettledRule(density = 100f)
        var at = 0L
        var place = 0.0
        val given = StringBuilder()
        case.list("parts").forEachIndexed { i, json ->
            JsonMembers(json, "parts[$i]").run {
                val way = long("speed").toDouble() * frame / 1e9
                val finger = bool("finger")
                repeat(long("frames").toInt()) {
                    at += frame
                    place += way
                    val lines = listOf(LaidOut("m:a", (place * 100).roundToInt(), 5_000))
                    given.append(if (rule.next(at, lines, finger, scrolling = false)) '1' else '0')
                }
                end()
            }
        }
        case.text("settled") to given.toString()
    }

    private fun ids(json: Json): List<Int> = (json as Json.Array).items.flatMap { range ->
        val (first, last) = (range as Json.Array).items.map { (it as Json.Number).text.toInt() }
        first..last
    }

    @Test
    fun whereANewViewingBegins() = table.run("gap") { case ->
        val loaded = ids(case.value("loaded")).map { message("$it", it.toLong()) }
        val told = case.list("told")
        val reported = HashMap<String, ReportGap.Told>()
        told.forEachIndexed { i, turn -> ids(turn).forEach { reported["$it"] = ReportGap.Told(it.toLong(), i + 1) } }
        val shown = ids(case.value("shown")).mapTo(HashSet()) { "$it" }
        case.bool("begins") to ReportGap.starts(reported, shown, told.size, loaded)
    }

    @Test
    fun aListThatOnlySaysThatItDoesNotScrollIsNotAtRest() {
        // Between a drag and its fling the list says so for a frame.
        val rule = SettledRule(density = 1f)
        var at = 0L
        fun next(offset: Int, finger: Boolean, scrolling: Boolean): Boolean {
            at += 16_666_667
            return rule.next(at, listOf(LaidOut("m:a", offset, 100)), finger, scrolling)
        }
        for (i in 0..4) assertFalse(next(i * 50, finger = true, scrolling = true))
        assertFalse(next(250, finger = false, scrolling = false))
        assertFalse(next(250, finger = false, scrolling = true))
        assertFalse(next(290, finger = false, scrolling = true))
        // The fling has ended.
        assertFalse(next(290, finger = false, scrolling = false))
        assertTrue(next(290, finger = false, scrolling = false))
    }

    @Test
    fun aPageAboveOrANewMessageBelowIsNoMovement() {
        val rule = SettledRule(density = 1f)
        var at = 0L
        fun next(vararg lines: LaidOut): Boolean {
            at += 16_666_667
            return rule.next(at, lines.toList(), finger = false, scrolling = false)
        }
        repeat(3) { next(LaidOut("m:b", 0, 100), LaidOut("top", 100, 40)) }
        assertTrue(next(LaidOut("m:b", 0, 100), LaidOut("m:a", 100, 100), LaidOut("top", 200, 40)))
        assertTrue(next(LaidOut("m:c", -80, 80), LaidOut("m:b", 0, 100), LaidOut("m:a", 100, 100)))
        assertFalse("other lines altogether", next(LaidOut("m:z", 0, 100)))
    }

    @Test
    fun onlyWhatASettledListShowsIsReportedAndOnce() {
        val frames = SeenFrames(density = 1f)
        var at = 0L
        var reports = 0
        fun next(offset: Int, finger: Boolean = false, scrolling: Boolean = false, viewing: ULong = 1u): Boolean {
            at += 16_666_667
            val look = ListLook(listOf(LaidOut("m:a", offset, 100)), 0, 600, scrolling, finger, emptySet(), 1u, viewing)
            return frames.next(at, look) { reports++ }
        }
        // A fling: judged frame by frame, nothing reported, neither when asked again.
        for (i in 0..9) assertTrue(next(i * 50, scrolling = true))
        frames.again { reports++ }
        assertTrue(next(450))
        assertEquals(0, reports)
        // At rest: reported once, and the next frame matters only when something changes.
        assertFalse(next(450))
        assertFalse(next(450))
        assertEquals(1, reports)
        frames.again { reports++ }
        assertEquals(2, reports)
        // The same rows of another viewing.
        assertFalse(next(450, viewing = 2u))
        assertEquals(3, reports)
        // A finger on it: every frame is judged, at once and once it has gone slowly for a while.
        for (i in 1..20) assertTrue(next(450 + i, finger = true, scrolling = true, viewing = 2u))
        assertTrue("$reports", reports > 4)
    }

    /** A room of 100 messages of 60 dp in a list 600 dp high, at its end, on a screen of 60 frames a second. */
    private inner class Phone(private var firstUnread: String?, private var reading: RoomReading) {
        private val density = 2.625f
        private var rows: List<MessageRow> = (0 until 100).map { message("$it", 1_000L + it) }
        private var viewing: ULong = 1u
        private var renewals = 0
        private val frames = SeenFrames(density)
        private var at = 0L

        /** How far the list is scrolled up, in dp. */
        var up = 0.0
        val room = FakeRoom()
        val session = RoomSession(
            OpenRoom("S", "R"), scope, scope,
            {
                room.observer = it
                room
            },
            { ZoneId.of("UTC") }, {}, {},
        )

        private fun timeline(): TimelineSnapshot =
            timeline(*rows.toTypedArray(), reading = reading, firstUnread = firstUnread, viewing = viewing)

        suspend fun open() {
            session.start { true }
            session.phase.await("open") { it == RoomPhase.Open }
            session.screen(true)
            room.publish(timeline())
            session.view.await("the rows") { it.messages == 100 }
            repeat(4) { frame(0.0, finger = false) }
        }

        /** The room asks no more: another reading, with its snapshot. */
        suspend fun reads(next: RoomReading) {
            reading = next
            room.publish(timeline())
            session.view.await("$next") { it.snapshot?.reading == next }
            answer()
        }

        /** A message comes that nobody has seen: the first unread, with another viewing. */
        suspend fun comes() {
            firstUnread = "${rows.size}"
            rows = rows + message("${rows.size}", 1_000L + rows.size)
            viewing++
            reads(RoomReading.FIRST_UNREAD)
        }

        /** The server says that [id], shown for long, is unread: the viewing goes on. */
        suspend fun turnsOutUnread(id: Int) {
            firstUnread = "$id"
            reads(RoomReading.FIRST_UNREAD)
        }

        /** How often the app began a new viewing. */
        val renewed: Int get() = room.calls.count { it == "renew" }

        /** The facade's answer to that: the snapshot of another viewing. */
        private suspend fun answer() {
            if (renewed == renewals) return
            renewals = renewed
            viewing++
            room.publish(timeline())
            session.view.await("the new viewing") { it.viewing == viewing }
        }

        /** One frame in which the list goes at [speed] (dp a second), as the screen judges it. */
        suspend fun frame(speed: Double, finger: Boolean) {
            at += 16_666_667
            up = (up + speed / 60).coerceIn(0.0, 100 * 60.0 - 600)
            // Laid out from the bottom, the newest first.
            val lines = rows.indices.map { LaidOut("m:${rows.lastIndex - it}", ((it * 60 - up) * density).roundToInt(), (60 * density).toInt()) }
                .filter { it.offset + it.size > 0 && it.offset < 600 * density }
            val view = session.view.value
            val end = (600 * density).toInt()
            val look = ListLook(lines, 0, end, scrolling = finger || speed != 0.0, finger, view.pending, view.epoch, view.viewing)
            frames.next(at, look) { session.layout(VisibleRows.of(lines, 0, end) { false }, view.epoch, view.viewing) }
            answer()
        }

        suspend fun rest() = repeat(4) { frame(0.0, finger = false) }

        /** A flick of a tenth of a second, and what a fling makes of it: about 1.5 s. */
        suspend fun fling() {
            for (speed in listOf(0.0, 500.0, 1_800.0, 3_400.0, 4_600.0, 5_200.0)) frame(speed, finger = true)
            for (i in 0 until 90) frame(5_200 * exp(-i / 18.0), finger = false)
            rest()
        }

        /** The finger draws the list up by [dp], as somebody reads. */
        suspend fun read(dp: Int) {
            repeat(dp / 5) { frame(300.0, finger = true) }
            rest()
        }

        /** The messages that count as seen: all between those reported since the viewing last began. */
        val seen: IntRange
            get() {
                val ids = room.calls.drop(room.calls.lastIndexOf("renew") + 1)
                    .filter { it.startsWith("shown:") }.map { it.removePrefix("shown:").toInt() }
                return if (ids.isEmpty()) IntRange.EMPTY else ids.min()..ids.max()
            }
    }

    @Test
    fun aFlingOverTheFirstUnreadMessageDoesNotReadTheRoom() = runBlocking<Unit> {
        val p = Phone(firstUnread = "80", reading = RoomReading.FIRST_UNREAD)
        p.open()
        assertEquals(90..99, p.seen)
        p.fling()
        assertTrue("the fling went past it: ${p.up}", p.up > 20 * 60)
        assertFalse("seen: ${p.seen}", 80 in p.seen)
        assertFalse("what is on screen counts", p.seen.isEmpty())
        // Back down to it with a finger that reads: now it was seen.
        while (p.up > 15 * 60) p.frame(-300.0, finger = true)
        p.rest()
        assertTrue("seen: ${p.seen}", 80 in p.seen)
    }

    @Test
    fun aFingerThatReadsUpToTheFirstUnreadMessageReadsTheRoom() = runBlocking<Unit> {
        val p = Phone(firstUnread = "80", reading = RoomReading.FIRST_UNREAD)
        p.open()
        repeat(4) { p.read(300) }
        assertTrue("${p.up}", p.up > 15 * 60)
        assertEquals("one viewing", 0, p.renewed)
        assertTrue("seen: ${p.seen}", 80 in p.seen && 99 in p.seen)
    }

    @Test
    fun aRoomThatAsksTheServerBeginsAViewingToo() = runBlocking<Unit> {
        // The question goes on (the facade's tests), and one that failed is asked again.
        val p = Phone(firstUnread = null, reading = RoomReading.ASKING_SERVER)
        p.open()
        p.fling()
        assertEquals(1, p.renewed)
        assertFalse("seen: ${p.seen}", p.seen.isEmpty() || 80 in p.seen)
        p.reads(RoomReading.OLDER_MESSAGES)
        p.rest()
        assertEquals(1, p.renewed)
        assertFalse("seen: ${p.seen}", p.seen.isEmpty() || 80 in p.seen)
    }

    @Test
    fun aFlingInARoomThatWaitsForNothingBeginsAViewingToo() = runBlocking<Unit> {
        val p = Phone(firstUnread = null, reading = RoomReading.NOT_WAITING)
        p.open()
        p.fling()
        assertEquals(1, p.renewed)
        assertFalse("what is on screen counts, nothing passed over: ${p.seen}", p.seen.isEmpty() || 85 in p.seen)
        // One of the messages passed over turns out to be unread: it was not seen.
        p.turnsOutUnread(85)
        p.rest()
        assertFalse("seen: ${p.seen}", p.seen.isEmpty() || 85 in p.seen)
        // One that comes was not seen either.
        p.comes()
        p.rest()
        assertEquals(1, p.renewed)
        assertFalse("seen: ${p.seen}", p.seen.isEmpty() || 100 in p.seen)
    }

    @Test
    fun aRenewedViewingIsNoLeaving() = runBlocking<Unit> {
        // The facade moves the divider of a room that was hidden (Room.renew_viewing does not).
        val p = Phone(firstUnread = "80", reading = RoomReading.FIRST_UNREAD)
        p.open()
        p.fling()
        assertEquals(1, p.renewed)
        assertEquals(listOf("visible:true"), p.room.calls.filter { it.startsWith("visible:") })
    }
}
