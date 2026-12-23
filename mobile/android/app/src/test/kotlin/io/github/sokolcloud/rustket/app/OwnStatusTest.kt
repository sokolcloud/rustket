package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.ClearAfter
import io.github.sokolcloud.rustket.ffi.CustomStatus
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StatusClear
import io.github.sokolcloud.rustket.ffi.StatusOptions
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun statusOptions(
    canSend: Boolean = true,
    offered: List<PresenceStatus> = listOf(PresenceStatus.ONLINE, PresenceStatus.AWAY, PresenceStatus.BUSY, PresenceStatus.OFFLINE),
    chosen: PresenceStatus? = PresenceStatus.ONLINE,
    custom: List<CustomStatus> = emptyList(),
    textAllowed: Boolean = true,
    clearAfter: Boolean = true,
    recent: List<String> = emptyList(),
) = StatusOptions(canSend, offered, chosen, custom, textAllowed, 120u, clearAfter, recent)

/**
 * The status sheet's model over a fake facade: what it offers comes from the options read, one
 * write at a time and each sent once, each outcome's sentence, the unknown answer keeping the
 * user's choice, the options read again after an answer and on a state change, `can_send`, the
 * cut text, a custom time in the past refused before any call, and the own avatar's notice.
 */
class OwnStatusTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val clock = AtomicLong(1_800_000_000_000L)
    private val calls = CopyOnWriteArrayList<String>()
    private val clears = CopyOnWriteArrayList<StatusClear>()
    private val answered = AtomicInteger()
    private val reads = AtomicInteger()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val logs = CopyOnWriteArrayList<String>()
    @Volatile private var options: () -> StatusOptions = { statusOptions() }
    @Volatile private var answer: () -> Unit = {}
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var me: Me? = Me("U1", "alice", "Alice", PresenceStatus.ONLINE, null)

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private val fake = object : StatusCalls {
        override suspend fun options(): StatusOptions {
            reads.incrementAndGet()
            return options.invoke()
        }

        private suspend fun call(what: String, clear: StatusClear?) {
            calls += what
            clear?.let { clears += it }
            try {
                gate?.await()
                answer()
            } finally {
                answered.incrementAndGet()
            }
        }

        override suspend fun setStatus(status: PresenceStatus, clear: StatusClear) = call("status $status", clear)

        override suspend fun setCustomStatus(id: String, clear: StatusClear) = call("custom $id", clear)

        override suspend fun setStatusText(text: String, clear: StatusClear) = call("text $text", clear)

        override suspend fun keepStatus() = call("keep", null)
    }

    private fun model() = OwnStatusModel(
        fake,
        CoroutineScope(scope.coroutineContext + SupervisorJob()),
        appScope,
        clock::get,
        { ZoneId.of("Asia/Bangkok") },
        { me },
        { posted += it },
        { logs += it },
    )

    private suspend fun opened(m: OwnStatusModel): OwnStatusState {
        m.open()
        return m.state.await("options read") { it.open && it.options != null && !it.loading }
    }

    /** The write's answer is in and the sheet shows it ([reads]: the options asked again after it). */
    private suspend fun answeredAndRead(m: OwnStatusModel, n: Int, readsBefore: Int): OwnStatusState {
        waitUntil("answer $n") { answered.get() == n }
        waitUntil("options read again") { reads.get() > readsBefore || !m.state.value.open }
        return m.state.await("idle") { it.busy == null }
    }

    @Test
    fun whatIsOfferedComesFromTheOptions() = runBlocking<Unit> {
        options = { statusOptions(offered = listOf(PresenceStatus.ONLINE, PresenceStatus.AWAY), custom = listOf(CustomStatus("c1", "Lunch", PresenceStatus.AWAY))) }
        val m = model()
        val s = opened(m)
        assertEquals(listOf(PresenceStatus.ONLINE, PresenceStatus.AWAY), s.options!!.offered)
        assertEquals(1, reads.get())
        // Not offered: nothing sent (invisible, busy, an unknown custom id).
        m.setStatus(PresenceStatus.OFFLINE)
        m.setStatus(PresenceStatus.BUSY)
        m.setCustom("c9")
        assertNull(m.state.value.busy)
        m.setCustom("c1")
        answeredAndRead(m, 1, 1)
        assertEquals(listOf("custom c1"), calls)
        // A status pick without a pick under "Clear after": Never.
        assertEquals(listOf<StatusClear>(StatusClear.Never), clears)
    }

    @Test
    fun oneWriteAtATimeEachSentOnce() = runBlocking<Unit> {
        val m = model()
        opened(m)
        gate = CompletableDeferred()
        m.setStatus(PresenceStatus.BUSY)
        waitUntil("the call") { calls.size == 1 }
        assertEquals(StatusWrite.Presence(PresenceStatus.BUSY), m.state.value.busy)
        assertFalse(m.takesATap())
        // Taps meanwhile are not sent, not queued.
        m.setStatus(PresenceStatus.AWAY)
        m.keep()
        // A keystroke meanwhile is refused: the field shows the model's text again.
        assertFalse(m.type("hello"))
        assertNull(m.state.value.typed)
        m.submitText()
        val before = reads.get()
        gate!!.complete(Unit)
        val s = answeredAndRead(m, 1, before)
        assertEquals(listOf("status BUSY"), calls)
        // Done: nothing said, the sheet stays open after a status pick.
        assertNull(s.said)
        assertTrue(s.open)
        assertTrue(m.takesATap())
    }

    @Test
    fun eachRefusalSaysWhyAndKeepsWhatWasTyped() = runBlocking<Unit> {
        val m = model()
        opened(m)
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "admin.not_allowed",
            FfiException.NotConnected() to "mobile.admin.not_connected",
            FfiException.RateLimited(30_000u) to "mobile.error.rate_limited_seconds",
            FfiException.Unsupported("x") to "mobile.status.unsupported",
            FfiException.InvalidArgument("x") to "mobile.status.invalid",
        )
        for ((i, case) in cases.withIndex()) {
            answer = { throw case.first }
            m.type("lunch $i")
            val before = reads.get()
            m.submitText()
            val s = answeredAndRead(m, i + 1, before)
            assertEquals(case.second, s.said!!.text.key)
            assertFalse(s.said!!.unsure)
            assertNull(s.unsure)
            assertEquals("lunch $i", s.typed)
            assertTrue(s.open)
        }
        // Each sent once, none again by the app.
        assertEquals(cases.indices.map { "text lunch $it" }, calls)
        // No text in a log line.
        assertTrue(logs.none { it.contains("lunch") })
    }

    @Test
    fun anUnknownAnswerKeepsTheChoiceAndSendsNothingAgain() = runBlocking<Unit> {
        val m = model()
        opened(m)
        answer = { throw FfiException.Network("down") }
        m.pickClear(ClearPick.After(ClearAfter.HOUR1))
        m.type("in a meeting")
        val before = reads.get()
        m.submitText()
        val s = answeredAndRead(m, 1, before)
        assertEquals("mobile.status.maybe_set", s.said!!.text.key)
        assertTrue(s.said!!.unsure)
        assertEquals(StatusWrite.Text("in a meeting"), s.unsure)
        // What the user typed and picked stays on screen; the sheet stays open.
        assertEquals("in a meeting", s.typed)
        assertEquals(ClearPick.After(ClearAfter.HOUR1), s.clear)
        assertTrue(s.open)
        // The state changes, the sheet is closed and opened: nothing is sent again.
        m.stateChanged()
        m.close()
        m.open()
        m.state.await("read") { it.open && !it.loading }
        waitUntil("read on opening") { reads.get() > before + 1 }
        assertEquals(1, calls.size)
        // A status pick: its row keeps the line.
        answer = { throw FfiException.Timeout() }
        val before1 = reads.get()
        m.setStatus(PresenceStatus.AWAY)
        val t = answeredAndRead(m, 2, before1)
        assertEquals(StatusWrite.Presence(PresenceStatus.AWAY), t.unsure)
        assertEquals(PresenceStatus.ONLINE, t.options!!.chosen)
        assertEquals(2, calls.size)
    }

    @Test
    fun theOptionsAreReadAgainAfterAnAnswerAndOnAStateChange() = runBlocking<Unit> {
        val m = model()
        opened(m)
        assertEquals(1, reads.get())
        options = { statusOptions(chosen = PresenceStatus.BUSY) }
        m.setStatus(PresenceStatus.BUSY)
        val s = answeredAndRead(m, 1, 1)
        m.state.await("chosen from the facade") { it.options?.chosen == PresenceStatus.BUSY }
        assertTrue(s.open)
        val before = reads.get()
        options = { statusOptions(chosen = PresenceStatus.AWAY) }
        m.stateChanged()
        m.state.await("read on a state change") { it.options?.chosen == PresenceStatus.AWAY }
        assertTrue(reads.get() > before)
        // Closed: a state change reads nothing.
        m.close()
        val closed = reads.get()
        m.stateChanged()
        assertEquals(closed, reads.get())
    }

    @Test
    fun nothingIsSentWithoutCanSend() = runBlocking<Unit> {
        options = { statusOptions(canSend = false, recent = listOf("old")) }
        val m = model()
        opened(m)
        assertFalse(m.takesATap())
        m.setStatus(PresenceStatus.AWAY)
        m.type("x")
        m.submitText()
        m.useRecent("old")
        m.clearText()
        assertNull(m.state.value.busy)
        assertTrue(calls.isEmpty())
        // Nor while the sheet is closed.
        options = { statusOptions() }
        val n = model()
        n.setStatus(PresenceStatus.AWAY)
        assertTrue(calls.isEmpty())
    }

    @Test
    fun aCutTextIsNotEditedButCanBeCleared() = runBlocking<Unit> {
        me = Me("U1", "alice", "Alice", PresenceStatus.ONLINE, null, statusText = "long…", statusTextCut = true)
        val m = model()
        opened(m)
        m.type("other")
        m.submitText()
        assertTrue(calls.isEmpty())
        val before2 = reads.get()
        m.clearText()
        answeredAndRead(m, 1, before2)
        assertEquals(listOf("text "), calls)
        // A text alone without an expiry: Never.
        assertEquals(listOf<StatusClear>(StatusClear.Never), clears)
    }

    @Test
    fun aTextSetClosesTheSheetAndKeepsTheExpiry() = runBlocking<Unit> {
        me = Me("U1", "alice", "Alice", PresenceStatus.AWAY, null, statusText = "old", statusExpiresAtMs = clock.get() + 600_000)
        val m = model()
        opened(m)
        m.type("old")
        m.submitText()
        // Unchanged: nothing to send.
        assertTrue(calls.isEmpty())
        m.type("new")
        m.submitText()
        waitUntil("answer") { answered.get() == 1 }
        val s = m.state.await("closed") { !it.open && it.busy == null }
        assertNull(s.typed)
        assertEquals(listOf<StatusClear>(StatusClear.Current), clears)
        // "Keep this status" while the expiry is ahead.
        m.open()
        m.state.await("open") { it.open && !it.loading }
        val before3 = reads.get()
        m.keep()
        answeredAndRead(m, 2, before3)
        assertEquals(listOf("text new", "keep"), calls)
        // None once it passed.
        clock.set(clock.get() + 600_000)
        m.keep()
        assertNull(m.state.value.busy)
        assertEquals(2, calls.size)
    }

    @Test
    fun aPresetCarriesTheOffsetAndAPastTimeIsRefusedBeforeAnyCall() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.pickClear(ClearPick.After(ClearAfter.TODAY))
        val before4 = reads.get()
        m.setStatus(PresenceStatus.BUSY)
        answeredAndRead(m, 1, before4)
        assertEquals(StatusClear.After(ClearAfter.TODAY, 420), clears.single())
        // The pick went with that write; the next one has the default again.
        assertNull(m.state.value.clear)
        // A time that passed while the sheet was open.
        m.pickClear(ClearPick.At(clock.get() + 60_000))
        clock.set(clock.get() + 120_000)
        m.setStatus(PresenceStatus.AWAY)
        val s = m.state.value
        assertEquals("later.custom_past", s.said!!.text.key)
        assertNull(s.clear)
        assertNull(s.busy)
        assertEquals(1, calls.size)
        // Where the server clears nothing, a pick is not sent.
        options = { statusOptions(clearAfter = false) }
        m.stateChanged()
        m.state.await("no clear after") { it.options?.clearAfter == false }
        m.pickClear(ClearPick.After(ClearAfter.HOUR4))
        val before5 = reads.get()
        m.setStatus(PresenceStatus.AWAY)
        answeredAndRead(m, 2, before5)
        assertEquals(StatusClear.Never, clears.last())
    }

    @Test
    fun aCallGoesOnWhenTheSheetClosesAndItsFailureIsPosted() = runBlocking<Unit> {
        val m = model()
        opened(m)
        gate = CompletableDeferred()
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        m.setStatus(PresenceStatus.BUSY)
        waitUntil("the call") { calls.size == 1 }
        m.close()
        // Opened again while it runs: still busy, no second call.
        m.open()
        assertEquals(StatusWrite.Presence(PresenceStatus.BUSY), m.state.value.busy)
        m.setStatus(PresenceStatus.AWAY)
        m.close()
        gate!!.complete(Unit)
        waitUntil("answer") { answered.get() == 1 }
        waitUntil("posted") { posted.size == 1 }
        assertEquals("mobile.status.failed_why", posted.single().key)
        assertEquals(1, calls.size)
        assertNull(m.state.value.busy)
    }

    @Test
    fun aRecentTextIsSentOnce() = runBlocking<Unit> {
        options = { statusOptions(recent = listOf("Lunch", "Commuting")) }
        val m = model()
        opened(m)
        m.useRecent("Not offered")
        assertTrue(calls.isEmpty())
        val before6 = reads.get()
        m.useRecent("Commuting")
        answeredAndRead(m, 1, before6)
        assertEquals(listOf("text Commuting"), calls)
    }

    @Test
    fun theOwnAvatarChangedNoticeDropsTheOwnPictures() = runBlocking<Unit> {
        val fetched = CopyOnWriteArrayList<String>()
        val loader = PictureLoader<String>(
            scope = scope,
            fetch = { _, url ->
                fetched += url
                Fetched(url.toByteArray(), null)
            },
            decode = { f, _ -> String(f.bytes) },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        val own = Me("U1", "alice", "Alice", PresenceStatus.ONLINE, "https://chat.example.com/avatar/alice?size=128")
        // The top bar and the header draw the same address at two sizes.
        val bar = PictureLoader.Key("s1", own.avatarUrl!!, 132)
        val header = PictureLoader.Key("s1", own.avatarUrl!!, 192)
        loader.load(bar)
        loader.load(header)
        assertTrue(loader.cached(bar) != null && loader.cached(header) != null)
        // As AppCore passes the notice on (`AvatarEvents.changed`): the core names the user.
        loader.invalidate("s1", username = "alice", userId = "U1", rid = null)
        assertNull(loader.cached(bar))
        assertNull(loader.cached(header))
        loader.load(bar)
        assertEquals(3, fetched.size)
    }

    @Test
    fun thePickerOffersTodayAndLaterOnTheWallClock() {
        val zone = ZoneId.of("Asia/Bangkok")
        // 2026-12-17 12:00 in Bangkok.
        val now = java.time.ZonedDateTime.of(2026, 12, 17, 12, 0, 0, 0, zone).toInstant().toEpochMilli()
        val today = StatusRules.pickerToday(now, zone)
        assertEquals(java.time.LocalDate.of(2026, 12, 17), today)
        // The date picker counts days at UTC midnight: yesterday is not offered, today and later are.
        assertFalse(StatusRules.selectableDay(StatusRules.pickerDay(today.minusDays(1)), today))
        assertTrue(StatusRules.selectableDay(StatusRules.pickerDay(today), today))
        assertTrue(StatusRules.selectableDay(StatusRules.pickerDay(today.plusDays(40)), today))
        // A picked yesterday, today a minute ago: refused; today in an hour: taken.
        assertNull(StatusRules.customAt(today.minusDays(1), java.time.LocalTime.of(19, 0), zone, now))
        assertNull(StatusRules.customAt(today, java.time.LocalTime.of(11, 59), zone, now))
        assertEquals(now + 3_600_000, StatusRules.customAt(today, java.time.LocalTime.of(13, 0), zone, now))
        // The time picker starts on the next whole hour.
        assertEquals(java.time.LocalTime.of(13, 0), StatusRules.pickerStartTime(now + 20 * 60_000, zone))
    }

    @Test
    fun writesWaitForTheConnectionAndWhatWasTypedStays() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.connected(false)
        assertFalse(m.takesATap())
        assertTrue(m.type("on a walk"))
        m.setStatus(PresenceStatus.BUSY)
        m.submitText()
        assertNull(m.state.value.busy)
        assertTrue("sent", calls.isEmpty())
        m.connected(true)
        assertEquals("on a walk", m.state.value.typed)
        m.setStatus(PresenceStatus.BUSY)
        answeredAndRead(m, 1, 1)
        assertEquals(listOf("status BUSY"), calls)
    }

    @Test
    fun aLaterReadClearsTheLineOfAnUnknownOutcome() = runBlocking<Unit> {
        val m = model()
        opened(m)
        answer = { throw FfiException.Timeout() }
        m.setStatus(PresenceStatus.BUSY)
        val s = answeredAndRead(m, 1, 1)
        assertEquals(true, s.said?.unsure)
        // The write's own read keeps it; a later one that succeeds shows what the server has.
        m.state.await("read") { !it.loading && reads.get() == 2 }
        assertEquals(true, m.state.value.said?.unsure)
        m.stateChanged()
        m.state.await("line gone") { it.said == null && it.unsure == null }
    }

    @Test
    fun theOwnPresenceSaysInvisibleOnlyWhenChosenAndShownOffline() {
        val off = PresenceStatus.OFFLINE
        assertEquals("status_menu.invisible", StatusRules.ownPresenceText(off, off).key)
        // Not known (the sheet not read yet), or another choice: what others see, as before.
        assertEquals("room_panel.status_offline", StatusRules.ownPresenceText(off, null).key)
        assertEquals("room_panel.status_offline", StatusRules.ownPresenceText(off, PresenceStatus.ONLINE).key)
        assertEquals("status_menu.away", StatusRules.ownPresenceText(PresenceStatus.AWAY, off).key)
        for (p in PresenceStatus.entries.filter { it != off }) {
            assertEquals(RowRules.presenceText(p), StatusRules.ownPresenceText(p, p))
        }
    }

    @Test
    fun theChosenPresenceStaysKnownAfterTheSheetCloses() = runBlocking<Unit> {
        options = { statusOptions(chosen = PresenceStatus.OFFLINE) }
        val m = model()
        opened(m)
        m.close()
        assertEquals(PresenceStatus.OFFLINE, m.state.value.options?.chosen)
        // Closed: no read of its own.
        assertEquals(1, reads.get())
    }

    @Test
    fun aBurstOfKeystrokesReachesTheModelWholeAndInOrder() = runBlocking<Unit> {
        val m = model()
        opened(m)
        val text = "on a walkB8yu-" + "x".repeat(100)
        for (i in 1..text.length) {
            assertTrue(m.type(text.substring(0, i)))
            assertEquals(i, m.state.value.typed?.length)
        }
        assertEquals(text, m.state.value.typed)
    }

    @Test
    fun aWritesSentenceStandsAtItsControl() {
        val options = statusOptions(custom = listOf(CustomStatus("c1", "Lunch", PresenceStatus.AWAY)), recent = listOf("old"))
        val said = StatusSaid(text("mobile.status.failed_why"), error = true)
        fun at(about: StatusWrite?, o: StatusOptions? = options, keeps: Boolean = true, s: StatusSaid? = said) =
            StatusRules.saidAt(OwnStatusState(open = true, options = o, said = s, about = about), keeps)
        assertNull(at(StatusWrite.Keep, s = null))
        assertEquals(StatusPart.PRESENCE, at(StatusWrite.Presence(PresenceStatus.AWAY)))
        assertEquals(StatusPart.CUSTOM, at(StatusWrite.Custom("c1")))
        assertEquals(StatusPart.TEXT, at(StatusWrite.Text("new")))
        assertEquals(StatusPart.RECENT, at(StatusWrite.Text("old", recent = true)))
        assertEquals(StatusPart.KEEP, at(StatusWrite.Keep))
        // A time that is not in the future is about no write.
        val past = StatusSaid(text("later.custom_past"), error = true)
        assertEquals(StatusPart.CLEAR, at(null, s = past))
        // Where the control is not on screen: above everything, never nowhere.
        assertEquals(StatusPart.TOP, at(null))
        assertEquals(StatusPart.TOP, at(StatusWrite.Keep, keeps = false))
        assertEquals(StatusPart.TOP, at(StatusWrite.Custom("gone")))
        assertEquals(StatusPart.TOP, at(StatusWrite.Presence(PresenceStatus.AWAY), statusOptions(offered = emptyList())))
        assertEquals(StatusPart.TOP, at(null, statusOptions(clearAfter = false), s = past))
        assertEquals(StatusPart.TOP, at(StatusWrite.Text("new"), statusOptions(textAllowed = false)))
        assertEquals(StatusPart.TOP, at(StatusWrite.Text("old", recent = true), statusOptions(textAllowed = false, recent = listOf("old"))))
        assertEquals(StatusPart.TOP, at(StatusWrite.Keep, null))
        // Gone from the recent texts: at the field, which holds it.
        assertEquals(StatusPart.TEXT, at(StatusWrite.Text("gone", recent = true)))
    }

    @Test
    fun aRefusalRemembersItsWriteAndAPastTimeHasNone() = runBlocking<Unit> {
        options = { statusOptions(recent = listOf("old")) }
        val m = model()
        opened(m)
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        val before = reads.get()
        m.useRecent("old")
        val s = answeredAndRead(m, 1, before)
        assertEquals(StatusWrite.Text("old", recent = true), s.about)
        assertNull(s.unsure)
        assertEquals(StatusPart.RECENT, StatusRules.saidAt(s, keeps = false))
        assertFalse(s.toString().contains("old"))
        m.pastTime()
        assertNull(m.state.value.about)
        assertEquals(StatusPart.CLEAR, StatusRules.saidAt(m.state.value, keeps = false))
    }

    @Test
    fun theControlsStayWhileAWriteRunsAndTakeNoSecondOne() = runBlocking<Unit> {
        val m = model()
        assertFalse(m.offersWrites())
        opened(m)
        gate = CompletableDeferred()
        m.setStatus(PresenceStatus.AWAY)
        waitUntil("the call") { calls.size == 1 }
        assertTrue(m.offersWrites())
        assertFalse(m.takesATap())
        m.setStatus(PresenceStatus.BUSY)
        gate!!.complete(Unit)
        answeredAndRead(m, 1, 0)
        assertEquals(1, calls.size)
        m.connected(false)
        assertFalse(m.offersWrites())
        m.connected(true)
        options = { statusOptions(canSend = false) }
        m.stateChanged()
        m.state.await("cannot send") { it.options?.canSend == false }
        assertFalse(m.offersWrites())
    }

    @Test
    fun aTextThatWasSetIsToldOnceAndARefusedOneNever() = runBlocking<Unit> {
        val told = CopyOnWriteArrayList<String>()
        val m = model()
        val job = scope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { m.textSet.collect { told += it } }
        opened(m)
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        m.type("In a meeting")
        val before = reads.get()
        m.submitText()
        answeredAndRead(m, 1, before)
        assertTrue(told.isEmpty())
        answer = {}
        // A presence keeps the sheet open: nothing to tell.
        val again = reads.get()
        m.setStatus(PresenceStatus.AWAY)
        answeredAndRead(m, 2, again)
        assertTrue(told.isEmpty())
        m.type("In a meeting")
        m.submitText()
        waitUntil("told") { told.size == 1 }
        assertEquals("In a meeting", told.single())
        job.cancel()
    }
}
