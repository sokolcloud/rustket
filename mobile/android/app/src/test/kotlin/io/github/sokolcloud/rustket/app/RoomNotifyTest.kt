package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A room's notification settings: the word under the details' entry and the room menu's switch, a
 * change shown at once and taken back with its sentence, changes made while one runs (none lost,
 * none overtaken, also from another screen of the room), a change from elsewhere.
 */
class RoomNotifyTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val digests = MutableSharedFlow<ULong?>(replay = 1, extraBufferCapacity = 16).apply { tryEmit(1u) }
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val sent = CopyOnWriteArrayList<RoomNotificationsChanges>()
    private val gate = NotifyGate()

    /** What the room holds, as the facade says it. */
    @Volatile private var held: RoomNotifications? = roomNotifications()

    /** What the facade does with a save, before the room holds it. */
    @Volatile private var answer: suspend (RoomNotificationsChanges) -> Unit = {}

    @After
    fun stop() = scope.cancel()

    private fun record(): RoomDetails = roomDetails(notifications = held)

    private fun model(inPlace: Boolean = false) = RoomDetailsModel(
        OpenRoom("s", "R"),
        CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[kotlinx.coroutines.Job])),
        digests,
        read = ::record,
        act = {},
        post = { posted += it },
        done = {},
        log = {},
        actionScope = scope,
        failureInPlace = inPlace,
        notifyGate = gate,
        save = { turn ->
            turn()?.let { c ->
                sent += c
                answer(c)
                held = NotifyRules.over(held!!, c)
                record()
            }
        },
    )

    private suspend fun read(m: RoomDetailsModel) = m.state.await("read") { it.details != null }

    private val off = RoomNotificationsChanges(on = false)
    private val on = RoomNotificationsChanges(on = true)

    @Test
    fun theWordSaysWhatIsSet() {
        fun word(n: RoomNotifications) = NotifyRules.word(n)?.key
        assertEquals("room_panel.alert_all", word(roomNotifications()))
        assertEquals("room_panel.alert_default", word(roomNotifications(default = null)))
        assertEquals("room_panel.alert_mentions", word(roomNotifications(phones = PhoneAlert.MENTIONS)))
        assertEquals("room_panel.alert_nothing", word(roomNotifications(phones = PhoneAlert.NOTHING)))
        assertEquals("mobile.room_notify.off", word(roomNotifications(on = false, phones = PhoneAlert.ALL)))
        // A value of the server that this version does not know.
        assertNull(word(roomNotifications(phones = null)))
        assertEquals("mobile.room_notify.mute", NotifyRules.menuLabel(roomNotifications()).key)
        assertEquals("mobile.room_notify.unmute", NotifyRules.menuLabel(roomNotifications(on = false)).key)
        assertEquals(off, NotifyRules.menuChange(roomNotifications()))
    }

    @Test
    fun theEntryStandsWhereTheFacadeOffersThem() {
        fun entries(d: RoomDetails) = DetailsRules.entries(d, threads = true, search = true, call = null)
        assertEquals(DetailsEntry.NOTIFICATIONS, entries(record()).last())
        assertFalse(DetailsEntry.NOTIFICATIONS in entries(roomDetails(joined = false)))
        assertEquals(PanelKind.NOTIFICATIONS, DetailsRules.panel(DetailsEntry.NOTIFICATIONS))
        assertEquals("settings.notifications", DetailsRules.listTitle(PanelKind.NOTIFICATIONS)?.key)
    }

    @Test
    fun aChangeIsShownAtOnceAndStaysOnceSaved() = runBlocking<Unit> {
        val m = model()
        read(m)
        val saved = CompletableDeferred<Unit>()
        answer = { saved.await() }
        val seen = CopyOnWriteArrayList<Boolean>()
        scope.launch(Dispatchers.Unconfined) { m.state.collect { s -> s.notifications?.let { seen += it.on } } }
        waitUntil("collecting") { seen.isNotEmpty() }
        m.notify(off)
        assertFalse(m.state.value.notifications!!.on)
        assertTrue(m.state.value.details!!.notifications!!.on)
        waitUntil("sent") { sent.size == 1 }
        saved.complete(Unit)
        m.state.await("held") { it.pending == RoomNotificationsChanges() && it.details?.notifications?.on == false }
        assertFalse(m.state.value.notifications!!.on)
        // Never back to the old value on the way.
        assertEquals(1, seen.zipWithNext().count { (a, b) -> a != b })
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aFailedChangeIsTakenBackWithItsSentence() = runBlocking<Unit> {
        val m = model()
        read(m)
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "admin.not_allowed",
            FfiException.NotConnected() to "mobile.admin.not_connected",
            FfiException.Network("down") to "mobile.room_notify.unsure",
            FfiException.Timeout() to "mobile.room_notify.unsure",
            // Refused before anything was saved.
            FfiException.RateLimited(1000u) to ErrorText.rateLimited(1000u).key,
            FfiException.UnknownRoom() to "mobile.room.closed_gone",
        )
        for ((i, case) in cases.withIndex()) {
            val fail = CompletableDeferred<Unit>()
            answer = {
                fail.await()
                throw case.first
            }
            m.notify(off)
            assertFalse(m.state.value.notifications!!.on)
            fail.complete(Unit)
            waitUntil("said $i") { posted.size == i + 1 }
            assertEquals(case.second, posted.last().key)
            assertTrue(m.state.value.notifications!!.on)
        }
        // In the sheet while it is open.
        val sheet = model(inPlace = true)
        read(sheet)
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        sheet.notify(off)
        sheet.state.await("its line") { it.failure?.key == "admin.not_allowed" && it.notifications!!.on }
        assertEquals(cases.size, posted.size)
        // The next change clears it.
        answer = {}
        sheet.notify(off)
        sheet.state.await("cleared") { it.failure == null && it.details?.notifications?.on == false }
    }

    @Test
    fun changesWhileOneRunsAreSentAfterItWithoutTheOvertaken() = runBlocking<Unit> {
        val m = model()
        read(m)
        val first = CompletableDeferred<Unit>()
        answer = { if (sent.size == 1) first.await() }
        m.notify(off)
        waitUntil("sent") { sent.size == 1 }
        m.notify(RoomNotificationsChanges(on = true, showCounter = false))
        m.notify(RoomNotificationsChanges(phones = PhoneAlert.NOTHING))
        m.notify(off)
        m.notify(on)
        val shown = m.state.value.notifications!!
        assertEquals(roomNotifications(phones = PhoneAlert.NOTHING, showCounter = false), shown)
        Thread.sleep(200)
        assertEquals("one at a time", 1, sent.size)
        first.complete(Unit)
        m.state.await("all held") { it.pending == RoomNotificationsChanges() }
        assertEquals(
            listOf(off, RoomNotificationsChanges(showCounter = false), RoomNotificationsChanges(phones = PhoneAlert.NOTHING), on),
            sent.toList(),
        )
        assertEquals(shown, m.state.value.details?.notifications)
    }

    /** The screen closes with a change waiting, and is opened again: it shows it, and a newer one goes out last. */
    @Test
    fun changesOutliveTheirScreenAndKeepTheirOrder() = runBlocking<Unit> {
        val m = model()
        read(m)
        val first = CompletableDeferred<Unit>()
        answer = { if (sent.size == 1) first.await() }
        m.notify(off)
        waitUntil("sent") { sent.size == 1 }
        m.notify(RoomNotificationsChanges(muteGroupMentions = true))
        m.close()
        m.notify(on)
        val again = model()
        again.state.await("shown") { it.notifications == roomNotifications(on = false, muteGroupMentions = true) }
        again.notify(on)
        first.complete(Unit)
        again.state.await("held") { it.pending == RoomNotificationsChanges() && it.details?.notifications == roomNotifications(muteGroupMentions = true) }
        assertEquals(listOf(off, RoomNotificationsChanges(muteGroupMentions = true), on), sent.toList())
    }

    @Test
    fun aFailureLeavesTheLaterChanges() = runBlocking<Unit> {
        val m = model()
        read(m)
        val first = CompletableDeferred<Unit>()
        answer = { c ->
            if (sent.size == 1) {
                first.await()
                throw FfiException.Refused(Refusal.NOT_ALLOWED)
            }
            assertEquals(PhoneAlert.MENTIONS, c.phones)
        }
        m.notify(off)
        waitUntil("sent") { sent.size == 1 }
        m.notify(RoomNotificationsChanges(phones = PhoneAlert.MENTIONS))
        first.complete(Unit)
        m.state.await("the second held") { it.pending == RoomNotificationsChanges() && it.details?.notifications?.phones == PhoneAlert.MENTIONS }
        assertTrue(m.state.value.notifications!!.on)
        assertEquals(1, posted.size)
    }

    /** A change that failed before its turn (its handle did not open): the one behind it still waits for the first. */
    @Test
    fun oneThatFailsEarlyLetsNoneOvertake() = runBlocking<Unit> {
        val room = OpenRoom("s", "R")
        val first = gate.begin(room, off)
        val early = gate.begin(room, RoomNotificationsChanges(showCounter = false))
        val last = gate.begin(room, RoomNotificationsChanges(showMentions = false))
        assertEquals(off, first.turn())
        early.end(null)
        val turn = scope.async { last.turn() }
        Thread.sleep(200)
        assertFalse(turn.isCompleted)
        first.end(null)
        assertEquals(RoomNotificationsChanges(showMentions = false), withTimeout(10_000) { turn.await() })
    }

    @Test
    fun aChangeFromElsewhereArrives() = runBlocking<Unit> {
        val m = model()
        read(m)
        val saved = CompletableDeferred<Unit>()
        answer = { saved.await() }
        m.notify(off)
        held = roomNotifications(muteGroupMentions = true)
        digests.tryEmit(2u)
        // With the user's own change still over it.
        m.state.await("both") { it.notifications == roomNotifications(on = false, muteGroupMentions = true) }
        saved.complete(Unit)
        m.state.await("held") { it.pending == RoomNotificationsChanges() }
        assertEquals(roomNotifications(on = false, muteGroupMentions = true), m.state.value.notifications)
        // The user left the room: no settings, nothing sent.
        held = null
        digests.tryEmit(3u)
        m.state.await("gone") { it.details != null && it.notifications == null }
        m.notify(on)
        Thread.sleep(200)
        assertEquals(1, sent.size)
    }
}
