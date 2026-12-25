package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.VideoCallAgain
import io.github.sokolcloud.rustket.ffi.VideoCallCard
import io.github.sokolcloud.rustket.ffi.VideoCallFace
import io.github.sokolcloud.rustket.ffi.VideoCallLink
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import io.github.sokolcloud.rustket.ffi.VideoCallOptions
import io.github.sokolcloud.rustket.ffi.VideoCallState
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Video calls (docs/mobile.md, "Video calls"): the card in every state, where a call can be
 * started, the start sheet, each failure's sentence, which addresses open, and the order and the
 * number of the facade's calls. That something did not happen is shown by the same thing
 * happening next.
 */
class CallsTest {
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val opened = CopyOnWriteArrayList<CallOpen>()
    private val posted = CopyOnWriteArrayList<Pair<OpenRoom, LocalizedText>>()
    private val logged = CopyOnWriteArrayList<String>()
    @Volatile private var options: suspend () -> VideoCallOptions = { VideoCallOptions(mic = true, cam = true, embedded = false) }
    @Volatile private var start: suspend () -> String = { "new" }
    @Volatile private var join: suspend (String) -> VideoCallLink = { VideoCallLink("$ADDRESS/$it", false) }

    /** Whether an address is held: false as when a newer tap asked for another call. */
    @Volatile private var holds: (CallOpen) -> Boolean = { true }

    /** Runs before a notice is noted. */
    @Volatile private var saying: () -> Unit = {}

    @After
    fun stop() = appScope.cancel()

    private val room = OpenRoom("srv", "R")
    private val other = OpenRoom("srv", "Q")
    private val over = NavState(selected = "srv")

    private val calls = object : CallCalls {
        override suspend fun options(rid: String): VideoCallOptions {
            asked += "options:$rid"
            return options()
        }

        override suspend fun start(rid: String): String {
            asked += "start:$rid"
            return start()
        }

        override suspend fun join(callId: String, mic: Boolean, cam: Boolean): VideoCallLink {
            asked += "join:$callId:$mic:$cam"
            return join(callId)
        }
    }

    private val taps = CallTaps { 7L }

    private fun model(choice: CallChoice = CallChoice(), handedMs: Long = 20) =
        CallsModel(calls, appScope, choice, taps, { o -> holds(o).also { if (it) opened += o } }, { r, t -> saying(); posted += r to t }, { logged += it }, handedMs)

    private suspend fun CallsModel.ready(r: OpenRoom = room): CallSheetState {
        openSheet(r, "general", direct = false, over = over)
        return sheet.await("the options") { it.asked is CallAsked.Options }
    }

    private fun said() = posted.map { it.second }

    private fun failed(what: String, why: LocalizedText) = text("mobile.report.failed_why", "failed" to text(what), "why" to why)

    // The card

    private val faces = listOf("Ann", "Bob", "Cy").map { VideoCallFace(it, null) }

    private fun call(
        state: VideoCallState,
        canJoin: Boolean = false,
        again: VideoCallAgain? = null,
        joined: Int = 0,
        faces: List<VideoCallFace> = emptyList(),
    ) = VideoCallCard("c1", state, canJoin, again, faces, joined.toUInt())

    @Test
    fun theCardInEveryState() {
        val ended = VideoCallState.Ended(notAnswered = false)
        val missed = VideoCallState.Ended(notAnswered = true)
        fun joined(n: Int) = text("videoconf.joined", "count" to n)
        // A state, and its card with a connection; without one only Loading differs.
        val table = listOf(
            call(VideoCallState.Loading) to CardModel(text("videoconf.loading")),
            call(VideoCallState.Unavailable) to CardModel(text("mobile.call.unavailable"), off = true),
            call(VideoCallState.Calling) to CardModel(text("videoconf.calling"), text("videoconf.waiting")),
            call(VideoCallState.Calling, canJoin = true) to CardModel(text("videoconf.incoming_title"), button = CallButton.JOIN),
            // Nobody recorded: never "0 joined".
            call(VideoCallState.Ongoing, canJoin = true) to CardModel(text("videoconf.ongoing"), button = CallButton.JOIN),
            call(VideoCallState.Ongoing, canJoin = true, joined = 1, faces = faces.take(1)) to
                CardModel(text("videoconf.ongoing"), joined(1), button = CallButton.JOIN, faces = faces.take(1)),
            // The full count, not the faces'.
            call(VideoCallState.Ongoing, canJoin = true, joined = 1000, faces = faces) to
                CardModel(text("videoconf.ongoing"), joined(1000), button = CallButton.JOIN, faces = faces),
            // Not to be joined: the head alone.
            call(VideoCallState.Ongoing, joined = 2, faces = faces) to CardModel(text("videoconf.ongoing"), joined(2)),
            call(ended) to CardModel(text("videoconf.ended"), off = true),
            call(ended, joined = 3, faces = faces) to CardModel(text("videoconf.ended"), joined(3), off = true),
            call(missed) to CardModel(text("videoconf.ended"), text("videoconf.notice_no_answer"), off = true),
            // A button's card says no number.
            call(ended, again = VideoCallAgain.AGAIN, joined = 3) to CardModel(text("videoconf.ended"), off = true, button = CallButton.AGAIN),
            call(missed, again = VideoCallAgain.AGAIN) to
                CardModel(text("videoconf.ended"), text("videoconf.notice_no_answer"), off = true, button = CallButton.AGAIN),
            call(missed, again = VideoCallAgain.BACK) to
                CardModel(text("videoconf.ended"), text("videoconf.notice_no_answer"), off = true, button = CallButton.BACK),
        )
        for ((call, want) in table) {
            assertEquals("$want", want, CallRules.card(call, joining = false, online = true))
            val offline = if (call.state == VideoCallState.Loading) CardModel(text("videoconf.call")) else want
            assertEquals("$want", offline, CallRules.card(call, joining = false, online = false))
            // Only a Join is busy.
            assertEquals("$want", want.copy(busy = want.button == CallButton.JOIN), CallRules.card(call, joining = true, online = true))
            // The faces stand beside Join: a card without a button is its head alone.
            if (want.button != CallButton.JOIN) assertTrue(want.faces.isEmpty())
            assertResolvable(want.title)
            want.second?.let(::assertResolvable)
            assertResolvable(offline.title)
        }
        assertEquals(
            listOf(text("videoconf.join"), text("videoconf.call_again"), text("videoconf.call_back")),
            CallButton.entries.map(CallRules::label),
        )
        CallButton.entries.forEach { assertResolvable(CallRules.label(it)) }
        assertResolvable(text("mobile.call.joining"))
        // One height for every card without a button: the title's lines follow the font alone.
        assertEquals(listOf(1, 1, 2, 2), listOf(1.0f, 1.3f, 1.31f, 2.0f).map(CallRules::titleLines))
        val head = source("ui/Calls.kt").substringAfter("private fun CardHead(").substringBefore("private fun CardFooter(")
        assertTrue(head.contains("Text(\"\", style = MaterialTheme.typography.bodyMedium, minLines = lines)"))
        assertTrue(head.contains("Text(\"\", style = MaterialTheme.typography.labelSmall, minLines = if (second == null) 1 else lines)"))
        // In that place's middle, so that a title alone stands beside its icon.
        assertTrue(head.contains("Box(contentAlignment = Alignment.CenterStart"))
        assertTrue(head.contains("if (second != null) {"))
        assertFalse(head.contains("card.button"))
    }

    // Where a call can be started

    @Test
    fun theOfferDecidesTheButtonAndTheEntryAndSaysWhyThereIsNone() {
        assertTrue(CallRules.inBar(VideoCallOffer.AVAILABLE))
        assertFalse(CallRules.inBar(VideoCallOffer.UNAVAILABLE))
        assertFalse(CallRules.inBar(null))
        assertEquals(CallEntry(true, null), CallRules.entry(VideoCallOffer.AVAILABLE, SendAvailability.ReadOnly))
        assertNull(CallRules.entry(null, SendAvailability.Archived))
        val general = text("videoconf.call_unavailable")
        val reasons = mapOf(
            SendAvailability.Allowed to general,
            SendAvailability.EncryptionRequired(EncryptionBlock.UNAVAILABLE) to general,
            SendAvailability.AskUnencrypted(UnencryptedReason.ROOM_OFF, keyLocked = false) to general,
            SendAvailability.NotJoined to general,
            SendAvailability.Archived to text("room_composer.block.archived"),
            SendAvailability.Muted to general,
            SendAvailability.ReadOnly to text("room_composer.block.read_only"),
            SendAvailability.YouBlocked to text("room_composer.block.you_blocked"),
            SendAvailability.BlockedByPartner to text("room_composer.block.blocked"),
        )
        assertEquals(allSendAvailability.toSet(), reasons.keys)
        for ((send, reason) in reasons) {
            assertEquals("$send", CallEntry(false, reason), CallRules.entry(VideoCallOffer.UNAVAILABLE, send))
            assertResolvable(reason)
        }
        assertResolvable(text("videoconf.call"))
    }

    // The sheet

    @Test
    fun theSheetInEveryState() {
        val asking = CallSheetState(room, "general", direct = false)
        val hint = text("mobile.call.start_hint")
        val none = SheetModel(hint, null, null, null, null, null, null, listOf(SheetButton.CANCEL, SheetButton.START), canStart = false)
        assertEquals(none.copy(progress = text("admin.loading")), CallRules.sheet(asking))
        assertEquals(text("mobile.call.start_hint_direct"), CallRules.sheet(asking.copy(direct = true)).hint)
        fun with(mic: Boolean, cam: Boolean, embedded: Boolean = false) = asking.copy(asked = CallAsked.Options(VideoCallOptions(mic, cam, embedded)))
        assertEquals(none.copy(canStart = true), CallRules.sheet(with(mic = false, cam = false)))
        assertEquals(none.copy(mic = true, canStart = true), CallRules.sheet(with(mic = true, cam = false)))
        assertEquals(none.copy(cam = false, canStart = true), CallRules.sheet(with(mic = false, cam = true)))
        assertEquals(none.copy(embedded = text("videoconf.embedded_hint_body"), canStart = true), CallRules.sheet(with(false, false, embedded = true)))
        // Starting: busy, no tap; a line of a start that failed: the person may start again.
        assertEquals(none.copy(progress = text("mobile.call.starting")), CallRules.sheet(with(false, false).copy(busy = true)))
        assertEquals(none.copy(progress = text("mobile.call.joining")), CallRules.sheet(with(false, false).copy(busy = true, opening = true)))
        val said = text("mobile.call.maybe_started")
        assertEquals(none.copy(said = said, canStart = true), CallRules.sheet(with(false, false).copy(said = said)))
        // Nothing can be started: only "Close", and no word on what a start would do.
        val problem = CallProblem(null, text("mobile.status.unsupported"), retry = false)
        assertEquals(none.copy(hint = null, problem = problem, buttons = listOf(SheetButton.CLOSE)), CallRules.sheet(asking.copy(asked = CallAsked.Failed(problem))))
        val passing = problem.copy(retry = true)
        assertEquals(
            none.copy(problem = passing, buttons = listOf(SheetButton.CANCEL, SheetButton.RETRY)),
            CallRules.sheet(asking.copy(asked = CallAsked.Failed(passing))),
        )
        for (key in listOf("admin.loading", "mobile.call.starting", "mobile.call.start_hint", "mobile.call.start_hint_direct", "videoconf.embedded_hint_body", "videoconf.start_title", "videoconf.mic", "videoconf.cam", "videoconf.start", "videoconf.cancel", "videoconf.close")) {
            assertResolvable(text(key))
        }
    }

    // The errors

    private val noApp = FfiException.Refused(Refusal.CALLS_NO_PROVIDER)
    private val notEnabled = FfiException.Refused(Refusal.CALLS_NOT_ENABLED)
    private val noAppProblem = CallProblem(text("videoconf.no_provider_title"), text("videoconf.no_provider_body"), retry = false)
    private val notEnabledProblem = CallProblem(text("videoconf.not_configured_title"), text("videoconf.not_configured_body"), retry = false)
    private val offline = text("mobile.invite.not_connected")

    @Test
    fun whyTheOptionsCouldNotBeHad() {
        val table = listOf(
            noApp to noAppProblem,
            notEnabled to notEnabledProblem,
            FfiException.Unsupported("old") to CallProblem(null, text("mobile.status.unsupported"), retry = false),
            FfiException.Refused(Refusal.NOT_ALLOWED) to CallProblem(null, text("admin.not_allowed"), retry = false),
            FfiException.NotConnected() to CallProblem(null, offline, retry = true),
            FfiException.Network("x") to CallProblem(null, text("errors.network"), retry = true),
            FfiException.Server("x") to CallProblem(null, text("mobile.error.server_generic"), retry = true),
            FfiException.RateLimited(3000u) to CallProblem(null, text("mobile.error.rate_limited_seconds", "count" to 3), retry = true),
            IllegalStateException() to CallProblem(null, text("mobile.error.internal"), retry = true),
        )
        for ((e, want) in table) {
            assertEquals("$e", want, CallRules.optionsFailed(e))
            want.title?.let(::assertResolvable)
            assertResolvable(want.body)
        }
    }

    @Test
    fun whyAStartFailedInTheSheetAndWithoutIt() {
        val maybe = text("mobile.call.maybe_started")
        val nothing = text("mobile.admin.not_connected")
        val refused = failed("videoconf.start_failed", text("admin.not_allowed"))
        val limited = failed("videoconf.start_failed", text("mobile.error.rate_limited_seconds", "count" to 3))
        val table = listOf(
            Triple(noApp, StartEnd.Problem(noAppProblem), failed("videoconf.start_failed", text("videoconf.no_provider_body"))),
            Triple(notEnabled, StartEnd.Problem(notEnabledProblem), failed("videoconf.start_failed", text("videoconf.not_configured_body"))),
            Triple(FfiException.NotConnected(), StartEnd.Said(nothing), nothing),
            Triple(FfiException.Network("x"), StartEnd.Said(maybe), maybe),
            Triple(FfiException.Timeout(), StartEnd.Said(maybe), maybe),
            Triple(FfiException.Server("x"), StartEnd.Said(maybe), maybe),
            Triple(FfiException.Internal("x"), StartEnd.Said(maybe), maybe),
            // The server's bare 400, the account's task gone, this room's start still running.
            Triple(FfiException.Refused(Refusal.OTHER), StartEnd.Said(maybe), maybe),
            Triple(FfiException.AccountStopped(), StartEnd.Said(maybe), maybe),
            Triple(FfiException.InvalidArgument("x"), StartEnd.Said(maybe), maybe),
            Triple(IllegalStateException(), StartEnd.Said(maybe), maybe),
            Triple(FfiException.Refused(Refusal.NOT_ALLOWED), StartEnd.Said(refused), refused),
            Triple(FfiException.RateLimited(3000u), StartEnd.Said(limited), limited),
        )
        for ((e, sheet, notice) in table) {
            assertEquals("$e", sheet, CallRules.startFailed(e))
            assertEquals("$e", notice, CallRules.startFailedNotice(e))
            assertResolvable(notice)
        }
    }

    @Test
    fun whyAJoinFailedFromACardAndAfterAStart() {
        val over = text("mobile.refusal.call_over")
        fun after(why: LocalizedText) = text("mobile.call.started_failed", "why" to why)
        fun again(why: LocalizedText) = text("mobile.call.started_not_joined", "why" to why)
        val table = listOf(
            Triple(FfiException.Refused(Refusal.CALL_OVER), over, after(over)),
            Triple(noApp, text("videoconf.no_provider_title"), after(text("videoconf.no_provider_body"))),
            Triple(notEnabled, text("videoconf.not_configured_title"), after(text("videoconf.not_configured_body"))),
            Triple(FfiException.NotConnected(), offline, again(offline)),
            Triple(FfiException.Network("x"), failed("videoconf.join_failed", text("errors.network")), again(text("errors.network"))),
            Triple(FfiException.Timeout(), failed("videoconf.join_failed", text("errors.timeout")), again(text("errors.timeout"))),
            Triple(
                FfiException.RateLimited(3000u),
                failed("videoconf.join_failed", text("mobile.error.rate_limited_seconds", "count" to 3)),
                again(text("mobile.error.rate_limited_seconds", "count" to 3)),
            ),
            // The provider made no address: the call goes on, no word that it is over.
            Triple(
                FfiException.Refused(Refusal.OTHER),
                failed("videoconf.join_failed", text("mobile.refusal.other")),
                after(text("mobile.refusal.other")),
            ),
            Triple(
                FfiException.Refused(Refusal.CALL_LINK_REFUSED),
                failed("videoconf.join_failed", text("videoconf.bad_url")),
                after(text("videoconf.bad_url")),
            ),
            Triple(IllegalStateException(), failed("videoconf.join_failed", text("mobile.error.internal")), after(text("mobile.error.internal"))),
        )
        for ((e, card, started) in table) {
            assertEquals("$e", card, CallRules.joinFailed(e))
            assertEquals("$e", started, CallRules.startedNotJoined(e))
            assertResolvable(card)
            assertResolvable(started)
        }
    }

    // Opening

    @Test
    fun onlyAFreshWebAddressOpens() {
        assertTrue(CallRules.opens("https://meet.example.com/a?jwt=x"))
        assertTrue(CallRules.opens("http://10.0.2.2:3000/conference/c1"))
        for (bad in listOf("", " ", "javascript:alert(1)", "intent://x", "file:///etc/passwd", "mailto:a@example.com", "https://a b", "meet.example.com")) {
            assertFalse(bad, CallRules.opens(bad))
        }
        assertEquals(60_000L, CallRules.OPEN_MS)
        assertEquals(3_000L, CallRules.HANDED_MS)
        val open = CallOpen(room, ADDRESS, embedded = false, started = false, CallTap(1, 1_000))
        assertFalse(CallRules.expired(open, 1_000 + CallRules.OPEN_MS))
        assertTrue(CallRules.expired(open, 1_001 + CallRules.OPEN_MS))
        val started = CallOpen(room, ADDRESS, embedded = false, started = true, CallTap(2, 1_000))
        // A start and its join, one after the other: twice as long.
        assertEquals(2 * CallRules.OPEN_MS, CallRules.START_OPEN_MS)
        assertFalse(CallRules.expired(started, 1_000 + CallRules.START_OPEN_MS))
        assertTrue(CallRules.expired(started, 1_001 + CallRules.START_OPEN_MS))
        val nobody = text("mobile.room.no_app_for_link")
        assertEquals(nobody, CallRules.noApp(open))
        assertEquals(text("mobile.call.started_failed", "why" to nobody), CallRules.noApp(started))
        assertEquals(failed("videoconf.join_failed", text("videoconf.bad_url")), CallRules.refused(open))
        assertEquals(text("mobile.call.started_failed", "why" to text("videoconf.bad_url")), CallRules.refused(started))
        for (t in listOf(CallRules.noApp(started), CallRules.refused(open), text("mobile.call.expired"), text("mobile.call.started"))) assertResolvable(t)
    }

    // The model: joining

    @Test
    fun aCallIsJoinedOnceAtATimeAndTwoCallsAtOnce() = runBlocking<Unit> {
        val gates = mapOf("a" to CompletableDeferred<Unit>(), "b" to CompletableDeferred())
        join = { id -> gates.getValue(id).await(); VideoCallLink("$ADDRESS/$id", embedded = id == "b") }
        val m = model()
        m.join(room, "a")
        assertEquals(setOf("a"), m.joining.value)
        m.join(room, "a")
        m.join(other, "b")
        assertEquals(setOf("a", "b"), m.joining.value)
        waitUntil("both asked") { asked.size == 2 }
        gates.getValue("b").complete(Unit)
        m.joining.await("b done") { it == setOf("a") }
        val b = opened.single()
        assertEquals(listOf(other, "$ADDRESS/b", true, false, 3L, 7L), listOf(b.room, b.url, b.embedded, b.started, b.tap.no, b.tap.at))
        gates.getValue("a").complete(Unit)
        m.joining.await("a done") { it.isEmpty() }
        // Its second tap sent nothing and is the one its address carries.
        assertEquals(listOf(room, 2L), opened.last().let { listOf(it.room, it.tap.no) })
        // Joined again: asked again, a new address. The double tap was never sent.
        m.join(room, "a")
        waitUntil("three") { opened.size == 3 }
        assertEquals(listOf("join:a:true:false", "join:a:true:false", "join:b:true:false"), asked.sorted())
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aJoinThatFailedIsSaidForItsRoomAndCanBeTappedAgain() = runBlocking<Unit> {
        join = { throw FfiException.Refused(Refusal.CALL_OVER) }
        val m = model()
        m.join(other, "a")
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(other to text("mobile.refusal.call_over")), posted.toList())
        assertTrue(m.joining.value.isEmpty())
        assertTrue(opened.isEmpty())
        join = { VideoCallLink(ADDRESS, false) }
        m.join(other, "a")
        waitUntil("opened") { opened.size == 1 }
    }

    /** Until the browser covers the app, Join still takes taps. */
    @Test
    fun joinStaysBusyForAPauseAfterItsAddress() = runBlocking<Unit> {
        val m = model(handedMs = 3_600_000)
        m.join(room, "a")
        waitUntil("opened") { opened.size == 1 }
        m.join(room, "a")
        assertEquals(setOf("a"), m.joining.value)
        m.join(room, "b")
        waitUntil("the other one") { opened.size == 2 }
        assertEquals(listOf("join:a:true:false", "join:b:true:false"), asked.toList())
        // The tap during the pause had no number: it would have voided the address that waits.
        assertEquals(listOf(1L, 2L), opened.map { it.tap.no })
        // One that failed is free at once.
        join = { throw FfiException.Timeout() }
        m.join(room, "c")
        m.joining.await("free") { "c" !in it }
        // After the pause it is joined again.
        join = { VideoCallLink(ADDRESS, false) }
        val short = model()
        short.join(room, "d")
        waitUntil("opened d") { opened.size == 3 }
        short.joining.await("the pause") { it.isEmpty() }
        short.join(room, "d")
        waitUntil("opened d again") { opened.size == 4 }
    }

    /** Handed over, but another card was tapped since: the tap asks again, and the old pause's end leaves that join alone. */
    @Test
    fun aTapInThePauseAfterAnotherCallsTapAsksAgain() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val m = model(handedMs = 300)
        m.join(room, "a")
        waitUntil("opened") { opened.size == 1 }
        join = { gate.await(); VideoCallLink("$ADDRESS/$it", false) }
        m.join(room, "b")
        m.join(room, "a")
        waitUntil("asked again") { asked.count { it.startsWith("join:a") } == 2 }
        // The old pause ends in this window.
        delay(900)
        assertEquals(setOf("a", "b"), m.joining.value)
        gate.complete(Unit)
        waitUntil("opened again") { opened.any { it.url == "$ADDRESS/a" && it.tap.no == 3L } }
        m.joining.await("free") { it.isEmpty() }
        assertEquals(3, asked.size)
        assertTrue(posted.isEmpty())
    }

    /** Every way a tap ends without an address: the one before it is the newest again. */
    @Test
    fun aTapThatEndedWithoutAnAddressStopsCounting() = runBlocking<Unit> {
        val first = taps.tap()
        val m = model()
        // A join that failed, tapped twice.
        val failing = CompletableDeferred<Unit>()
        join = { failing.await(); throw FfiException.Timeout() }
        m.join(room, "a")
        m.join(room, "a")
        assertFalse(taps.newest(first))
        failing.complete(Unit)
        m.joining.await("failed") { it.isEmpty() }
        assertTrue(taps.newest(first))
        // A start that failed, its sheet opened again meanwhile.
        val refused = CompletableDeferred<String>()
        start = { refused.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        m.openSheet(room, "general", direct = false, over = over)
        assertFalse(taps.newest(first))
        refused.completeExceptionally(FfiException.Timeout())
        m.sheet.await("said") { it.said != null }
        assertTrue(taps.newest(first))
        // A start without its sheet joins nothing: not from the moment the sheet went.
        val left = CompletableDeferred<String>()
        start = { left.await() }
        m.start()
        assertFalse(taps.newest(first))
        m.closeUnless { false }
        assertTrue(taps.newest(first))
        left.complete("left")
        waitUntil("started") { said().contains(text("mobile.call.started")) }
        assertTrue(taps.newest(first))
        // A start whose call's card was tapped later: both go with the join's failure.
        val answer = CompletableDeferred<String>()
        val card = CompletableDeferred<Unit>()
        start = { answer.await() }
        join = { card.await(); throw FfiException.Timeout() }
        m.ready()
        m.start()
        m.join(room, "new")
        answer.complete("new")
        m.sheet.await("closed") { !it.open }
        card.complete(Unit)
        m.joining.await("failed") { it.isEmpty() }
        assertTrue(taps.newest(first))
        // A sign-out, with a join and a start under way.
        join = { CompletableDeferred<VideoCallLink>().await() }
        start = { CompletableDeferred<String>().await() }
        m.join(room, "b")
        m.ready()
        m.start()
        assertFalse(taps.newest(first))
        m.signedOut()
        assertTrue(taps.newest(first))
        // One whose address was handed over goes on counting.
        join = { VideoCallLink(ADDRESS, false) }
        m.join(room, "c")
        m.joining.await("joined") { it.isEmpty() }
        assertFalse(taps.newest(first))
    }

    /** Nothing opens for it, so there is no browser to wait for: Join, and "Video call" after a start, take a tap again. */
    @Test
    fun aJoinWhoseAddressWasDroppedIsFreeAtOnce() = runBlocking<Unit> {
        val m = model(handedMs = 3_600_000)
        holds = { false }
        m.join(room, "a")
        waitUntil("asked") { asked.size == 1 }
        m.joining.await("free") { it.isEmpty() }
        m.ready()
        m.start()
        m.sheet.await("closed") { !it.open }
        m.joining.await("free after a start") { it.isEmpty() }
        assertFalse(m.ready().busy)
        holds = { true }
        m.join(room, "a")
        waitUntil("opened") { opened.size == 1 }
        assertEquals(setOf("a"), m.joining.value)
        assertTrue(posted.isEmpty())
    }

    /** The facade answers so only an account that is signed out: the sign-out itself is on its way to the model. */
    @Test
    fun aJoinAndAStartEndedByASignOutSayNothing() = runBlocking<Unit> {
        val m = model()
        join = { throw FfiException.NotSignedIn() }
        m.join(room, "a")
        m.joining.await("free") { it.isEmpty() }
        start = { throw FfiException.NotSignedIn() }
        m.ready()
        m.start()
        val s = m.sheet.await("not busy") { !it.busy }
        assertNull(s.said)
        assertTrue(s.asked is CallAsked.Options)
        // Without its sheet too.
        val gate = CompletableDeferred<String>()
        start = { gate.await() }
        m.start()
        m.closeUnless { false }
        gate.completeExceptionally(FfiException.NotSignedIn())
        waitUntil("ended") { logged.size == 3 }
        // The join of a call that was started.
        start = { "new" }
        m.ready(other)
        m.start()
        waitUntil("asked") { asked.count { it.startsWith("join") } == 2 }
        m.joining.await("free again") { it.isEmpty() }
        assertFalse(m.sheet.value.open)
        // The next one speaks, alone.
        join = { throw FfiException.Refused(Refusal.CALL_OVER) }
        m.join(room, "a")
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("mobile.refusal.call_over")), said())
        join = { VideoCallLink(ADDRESS, false) }
        m.join(room, "a")
        waitUntil("opened") { opened.size == 1 }
    }

    /** A tap on the busy Join counts ([CallsModel.join]): the button is never disabled. */
    @Test
    fun theBusyJoinTakesTaps() {
        val footer = source("ui/Calls.kt").substringAfter("private fun CardFooter(")
        val join = footer.substringAfter("if (button == CallButton.JOIN) {").substringBefore("OutlinedButton(")
        assertTrue("Button(onClick = onClick" in join)
        assertFalse("enabled" in join)
    }

    // The model: starting

    @Test
    fun aStartIsSentOnceThenItsCallIsJoinedWithTheSheetsSwitches() = runBlocking<Unit> {
        val m = model()
        val starting = CompletableDeferred<String>()
        val joining = CompletableDeferred<Unit>()
        start = { starting.await() }
        join = { joining.await(); VideoCallLink(ADDRESS, true) }
        val capable = CompletableDeferred<VideoCallOptions>()
        options = { capable.await() }
        m.openSheet(room, "general", direct = true, over = over)
        // Not before the options are in.
        m.start()
        capable.complete(VideoCallOptions(mic = true, cam = true, embedded = false))
        val s = m.sheet.await("options") { it.asked is CallAsked.Options }
        assertEquals(listOf(true, false), listOf(s.mic, s.cam))
        assertFalse(s.busy)
        m.mic(false)
        m.cam(true)
        m.start()
        m.start()
        assertTrue(m.sheet.value.busy)
        // Until it is answered: no switch, no dismissal, no other sheet.
        m.mic(true)
        m.dismiss()
        m.openSheet(other, "x", direct = false, over = null)
        assertEquals(room, m.sheet.value.room)
        assertFalse(m.sheet.value.mic)
        starting.complete("new")
        // The sheet stays until the join has ended, the new call's Join busy already.
        assertTrue(m.sheet.await("opening") { it.opening }.busy)
        assertEquals(setOf("new"), m.joining.value)
        assertTrue(opened.isEmpty())
        m.join(room, "new")
        assertTrue(m.sheet.value.open)
        joining.complete(Unit)
        m.sheet.await("closed") { !it.open }
        m.joining.await("joined") { it.isEmpty() }
        assertEquals(listOf("options:R", "start:R", "join:new:false:true"), asked.toList())
        assertTrue(opened.single().started)
        assertTrue(posted.isEmpty())
        // The choice is kept for the next sheet; a card's Join does not use it.
        val next = m.ready(other)
        assertEquals(listOf(false, true), listOf(next.mic, next.cam))
        m.join(other, "c")
        waitUntil("joined the card's") { opened.size == 2 }
        assertEquals("join:c:true:false", asked.last())
        assertFalse(opened.last().started)
    }

    @Test
    fun aSwitchTheProviderHasNotIsNotSent() = runBlocking<Unit> {
        val choice = CallChoice().apply { mic = false; cam = true }
        options = { VideoCallOptions(mic = true, cam = false, embedded = false) }
        val m = model(choice)
        m.ready()
        m.start()
        waitUntil("opened") { opened.size == 1 }
        assertEquals("join:new:false:false", asked.last())
    }

    @Test
    fun aStartThatFailedStaysInTheSheetAndOnlyThePersonStartsAgain() = runBlocking<Unit> {
        val m = model()
        m.ready()
        start = { throw FfiException.Timeout() }
        m.start()
        val maybe = m.sheet.await("said") { it.said != null }
        assertEquals(text("mobile.call.maybe_started"), maybe.said)
        assertFalse(maybe.busy)
        start = { throw FfiException.NotConnected() }
        m.start()
        assertEquals(text("mobile.admin.not_connected"), m.sheet.await("not connected") { !it.busy && it.said != null }.said)
        start = { throw noApp }
        m.start()
        val problem = m.sheet.await("no app") { it.asked is CallAsked.Failed }
        assertEquals(CallAsked.Failed(noAppProblem), problem.asked)
        assertNull(problem.said)
        assertFalse(problem.busy)
        // Nothing left to start.
        m.start()
        m.dismiss()
        assertFalse(m.sheet.value.open)
        // Said in the sheet, never as a notice; three taps, three starts.
        start = { "new" }
        m.ready()
        m.start()
        waitUntil("opened") { opened.size == 1 }
        assertEquals(4, asked.count { it == "start:R" })
        assertEquals(1, asked.count { it.startsWith("join") })
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aStartedCallThatCouldNotBeJoinedIsSaidByANotice() = runBlocking<Unit> {
        val m = model()
        m.ready()
        join = { throw FfiException.Network("x") }
        val openWhenSaid = CopyOnWriteArrayList<Boolean>()
        saying = { openWhenSaid += m.sheet.value.open }
        m.start()
        waitUntil("said") { posted.size == 1 }
        assertEquals(listOf(false), openWhenSaid.toList())
        assertEquals(text("mobile.call.started_not_joined", "why" to text("errors.network")), said().last())
        assertFalse(m.sheet.value.open)
        assertTrue(m.joining.value.isEmpty())
        join = { throw FfiException.Refused(Refusal.OTHER) }
        m.ready()
        m.start()
        waitUntil("said again") { posted.size == 2 }
        assertEquals(text("mobile.call.started_failed", "why" to text("mobile.refusal.other")), said().last())
        assertTrue(opened.isEmpty())
    }

    /** Quick taps on "Start call" that the server answers at once with a failure must not start a call each. */
    @Test
    fun theNextStartWaitsAfterOneThatFailed() = runBlocking<Unit> {
        val m = model()
        m.ready()
        val gate = ConfirmGate(1_000)
        // The first start waits for nothing.
        gate.shown(0uL, 0)
        assertTrue(CallRules.waited(m.sheet.value, gate, 0))
        // Not while a start runs, which may fail at any moment.
        assertFalse(CallRules.waited(m.sheet.value.copy(busy = true), gate, 0))
        start = { throw FfiException.Timeout() }
        m.start()
        val one = m.sheet.await("failed") { !it.busy && it.said != null }
        assertFalse(CallRules.waited(one, gate, 5_000))
        gate.shown(one.waits.toULong(), 5_000)
        assertFalse(CallRules.waited(one, gate, 5_999))
        assertTrue(CallRules.waited(one, gate, 6_000))
        // The same failure again, too quick to be drawn between: the wait begins anew.
        m.start()
        val two = m.sheet.await("failed again") { !it.busy && it.waits == 2 }
        assertEquals(one.said, two.said)
        assertFalse(CallRules.waited(two, gate, 7_000))
        // A new sheet starts from nothing.
        m.dismiss()
        m.ready()
        assertTrue(CallRules.waited(m.sheet.value, gate, 7_000))
        // "Retry" stood where "Start call" comes when the options are there: its second tap starts nothing.
        m.dismiss()
        options = { throw FfiException.Timeout() }
        m.openSheet(room, "general", direct = false, over = over)
        m.sheet.await("no options") { it.asked is CallAsked.Failed }
        options = { VideoCallOptions(mic = true, cam = true, embedded = false) }
        m.retry()
        val asked = m.sheet.await("options") { it.asked is CallAsked.Options }
        val next = ConfirmGate(1_000)
        assertFalse(CallRules.waited(asked, next, 7_000))
        next.shown(asked.waits.toULong(), 7_000)
        assertFalse(CallRules.waited(asked, next, 7_999))
        assertTrue(CallRules.waited(asked, next, 8_000))
    }

    @Test
    fun aStartJoinedFromItsCardBeforeItsAnswerSaysNothing() = runBlocking<Unit> {
        val m = model()
        m.ready()
        val first = CompletableDeferred<String>()
        start = { first.await() }
        m.start()
        m.closeUnless { false }
        // Its card came before the start's answer; the join is over when the answer comes.
        m.join(room, "mine")
        waitUntil("opened") { opened.size == 1 && m.joining.value.isEmpty() }
        first.complete("mine")
        waitUntil("the start is over") { appScope.coroutineContext.job.children.none() }
        assertTrue(posted.isEmpty())
        assertEquals(1, opened.size)
        // Another call's Join does not silence it.
        val second = CompletableDeferred<String>()
        start = { second.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        m.join(room, "another")
        waitUntil("the other opened") { opened.size == 2 }
        second.complete("next")
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(room to text("mobile.call.started")), posted.toList())
    }

    @Test
    fun aSheetTheNavigationClosedLetsItsStartEndAndJoinsNothing() = runBlocking<Unit> {
        val m = model()
        m.ready()
        m.closeUnless { it == over }
        assertTrue(m.sheet.value.open)
        val first = CompletableDeferred<String>()
        start = { first.await() }
        m.start()
        m.closeUnless { false }
        assertFalse(m.sheet.value.open)
        first.complete("left")
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(room to text("mobile.call.started")), posted.toList())
        // One that fails is said too.
        val second = CompletableDeferred<String>()
        start = { second.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        second.completeExceptionally(FfiException.Timeout())
        waitUntil("the failure") { posted.size == 2 }
        assertEquals(text("mobile.call.maybe_started"), said().last())
        // The next start is joined: only that one.
        start = { "next" }
        m.ready()
        m.start()
        waitUntil("opened") { opened.size == 1 }
        assertEquals(listOf("join:next:true:false"), asked.filter { it.startsWith("join") })
        assertEquals(2, posted.size)
    }

    /** As a sheet the navigation closed: the join goes on and opens, or says why not. */
    @Test
    fun theSheetCanBeLeftWhileItsCallIsBeingJoinedAndNotBefore() = runBlocking<Unit> {
        val m = model()
        assertTrue(CallRules.canLeave(m.ready()))
        val starting = CompletableDeferred<String>()
        val joining = CompletableDeferred<Unit>()
        start = { starting.await() }
        join = { joining.await(); VideoCallLink("$ADDRESS/$it", false) }
        m.start()
        assertFalse(CallRules.canLeave(m.sheet.value))
        m.dismiss()
        assertTrue(m.sheet.value.open)
        starting.complete("new")
        assertTrue(CallRules.canLeave(m.sheet.await("opening") { it.opening }))
        m.dismiss()
        assertFalse(m.sheet.value.open)
        assertEquals(setOf("new"), m.joining.value)
        joining.complete(Unit)
        waitUntil("opened") { opened.size == 1 }
        assertTrue(opened.single().started)
        assertTrue(posted.isEmpty())
        // One that fails.
        val failing = CompletableDeferred<Unit>()
        start = { "bad" }
        join = { failing.await(); throw FfiException.Refused(Refusal.OTHER) }
        m.ready()
        m.start()
        m.sheet.await("opening again") { it.opening }
        m.dismiss()
        failing.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(room to text("mobile.call.started_failed", "why" to text("mobile.refusal.other"))), posted.toList())
    }

    /** Another room's sheet, opened meanwhile, is not the join's to close. */
    @Test
    fun theEndOfAJoinClosesOnlyItsOwnSheet() = runBlocking<Unit> {
        val m = model()
        val joining = CompletableDeferred<Unit>()
        join = { joining.await(); VideoCallLink("$ADDRESS/$it", false) }
        m.ready()
        m.start()
        m.sheet.await("opening") { it.opening }
        m.closeUnless { false }
        m.ready(other)
        joining.complete(Unit)
        // Free after the join's end and its pause.
        m.joining.await("ended") { it.isEmpty() }
        assertEquals(1, opened.size)
        assertEquals(other, m.sheet.value.room)
    }

    /** The end of a join from before a sign-out does not forget the start that runs after it. */
    @Test
    fun aJoinFromBeforeASignOutLeavesTheNextStartAlone() = runBlocking<Unit> {
        val m = model()
        val joining = CompletableDeferred<Unit>()
        join = { joining.await(); throw FfiException.Timeout() }
        m.ready()
        m.start()
        m.sheet.await("opening") { it.opening }
        m.signedOut()
        val second = CompletableDeferred<String>()
        start = { second.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        joining.complete(Unit)
        waitUntil("the old one ended") { logged.size == 1 }
        // Its end takes the lock after the log line: let it have it.
        delay(50)
        m.openSheet(room, "general", direct = false, over = over)
        assertTrue(m.sheet.value.busy)
        assertTrue(posted.isEmpty())
        // The start is still the sheet's: joined and opened.
        join = { VideoCallLink("$ADDRESS/$it", false) }
        second.complete("second")
        waitUntil("opened") { opened.size == 1 }
        assertEquals("$ADDRESS/second", opened.single().url)
    }

    /** The sheet closes when the address is handed over, not after Join's pause. */
    @Test
    fun theSheetDoesNotWaitForTheBrowser() = runBlocking<Unit> {
        val m = model(handedMs = 3_600_000)
        m.ready()
        m.start()
        waitUntil("opened") { opened.size == 1 }
        m.sheet.await("closed") { !it.open }
        assertEquals(setOf("new"), m.joining.value)
    }

    /** What was switched off for a call stays off in the Join its notices advise. */
    @Test
    fun aCallStartedHereIsJoinedFromItsCardWithItsSheetsSwitches() = runBlocking<Unit> {
        fun joins() = asked.filter { it.startsWith("join") }
        val m = model()
        m.ready()
        m.mic(false)
        join = { throw FfiException.Network("x") }
        m.start()
        waitUntil("said") { posted.size == 1 }
        join = { VideoCallLink(ADDRESS, false) }
        m.join(room, "new")
        waitUntil("opened") { opened.size == 1 }
        assertFalse(opened.single().started)
        // A sheet the navigation closed.
        val gate = CompletableDeferred<String>()
        start = { gate.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        gate.complete("left")
        waitUntil("said again") { posted.size == 2 }
        m.join(room, "left")
        waitUntil("opened again") { opened.size == 2 }
        // Another's call; and the same id after a sign-out.
        m.join(room, "c")
        waitUntil("another's") { opened.size == 3 }
        m.signedOut()
        m.join(room, "new")
        waitUntil("after the sign-out") { opened.size == 4 }
        assertEquals(listOf("join:new:false:false", "join:new:false:false", "join:left:false:false", "join:c:true:false", "join:new:true:false"), joins())
    }

    @Test
    fun aSheetOpenedAgainShowsTheRunningStartAndTakesItsEnd() = runBlocking<Unit> {
        val m = model()
        val first = CompletableDeferred<String>()
        val joining = CompletableDeferred<Unit>()
        start = { first.await() }
        join = { joining.await(); VideoCallLink("$ADDRESS/$it", false) }
        m.ready()
        m.mic(false)
        m.start()
        m.closeUnless { false }
        m.openSheet(room, "renamed", direct = false, over = null)
        val again = m.sheet.value
        assertEquals(listOf(room, "renamed", true, false, false, null), listOf(again.room, again.name, again.busy, again.opening, again.mic, again.over))
        m.start()
        first.complete("new")
        m.sheet.await("opening") { it.opening }
        // The same while the call is being joined.
        m.closeUnless { false }
        m.openSheet(room, "general", direct = false, over = over)
        assertTrue(m.sheet.value.busy && m.sheet.value.opening)
        joining.complete(Unit)
        m.sheet.await("closed") { !it.open }
        assertEquals(listOf("options:R", "start:R", "join:new:false:false"), asked.toList())
        // The start's tap was the first; each sheet opened again is a newer one.
        assertEquals(listOf(true, 3L), opened.single().let { listOf(it.started, it.tap.no) })
        assertTrue(posted.isEmpty())
        // The next sheet of the room is a fresh one.
        assertFalse(m.ready().busy)
        m.dismiss()

        // One that fails: said in the sheet, and it can be started again.
        val second = CompletableDeferred<String>()
        start = { second.await() }
        m.ready()
        m.start()
        m.closeUnless { false }
        m.openSheet(room, "general", direct = false, over = over)
        second.completeExceptionally(FfiException.Timeout())
        val failed = m.sheet.await("said") { it.said != null }
        assertEquals(text("mobile.call.maybe_started"), failed.said)
        assertTrue(CallRules.canStart(failed))
        assertTrue(posted.isEmpty())
        m.dismiss()
        assertFalse(m.ready().busy)

        // Another room's sheet: the notice.
        val third = CompletableDeferred<String>()
        start = { third.await() }
        m.start()
        m.closeUnless { false }
        m.ready(other)
        third.complete("late")
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(room to text("mobile.call.started")), posted.toList())
        assertEquals(other, m.sheet.value.room)
        assertFalse(m.sheet.value.busy)
        // That start is over: the room's next sheet is a fresh one.
        m.dismiss()
        assertFalse(m.ready().busy)
    }

    /** After a sign-out no old start shows in the room's sheet. */
    @Test
    fun aSignOutForgetsTheRunningStart() = runBlocking<Unit> {
        val m = model()
        start = { CompletableDeferred<String>().await() }
        m.ready()
        m.start()
        m.signedOut()
        m.openSheet(room, "general", direct = false, over = over)
        assertFalse(m.sheet.value.busy)
    }

    @Test
    fun aSignOutEndsTheSheetAndEveryAnswerUnheard() = runBlocking<Unit> {
        val m = model()
        val starting = CompletableDeferred<String>()
        val joining = CompletableDeferred<Unit>()
        start = { starting.await() }
        join = { joining.await(); VideoCallLink("$ADDRESS/old", false) }
        m.join(room, "a")
        m.ready()
        m.start()
        waitUntil("both under way") { asked.size == 3 }
        m.signedOut()
        assertFalse(m.sheet.value.open)
        assertTrue(m.joining.value.isEmpty())
        // Signed in again: the same call is joined anew; the old answers change nothing of it.
        val second = CompletableDeferred<Unit>()
        join = { second.await(); VideoCallLink("$ADDRESS/new", false) }
        m.join(room, "a")
        waitUntil("asked anew") { asked.size == 4 }
        joining.complete(Unit)
        starting.complete("late")
        // Another call from start to end, after the old answers were let go.
        start = { throw FfiException.NotConnected() }
        m.ready()
        m.start()
        m.sheet.await("said") { it.said != null }
        assertEquals(setOf("a"), m.joining.value)
        second.complete(Unit)
        m.joining.await("joined") { it.isEmpty() }
        assertEquals(listOf("$ADDRESS/new"), opened.map { it.url })
        assertTrue(posted.isEmpty())
        assertFalse(asked.any { it.startsWith("join:late") })
    }

    @Test
    fun aStartThatFailsAfterASignOutSaysNothing() = runBlocking<Unit> {
        val m = model()
        val first = CompletableDeferred<String>()
        start = { first.await() }
        m.ready()
        m.start()
        waitUntil("asked") { "start:R" in asked }
        m.signedOut()
        // The next one, closed by the navigation, speaks.
        val second = CompletableDeferred<String>()
        start = { second.await() }
        m.ready(other)
        m.start()
        waitUntil("asked again") { "start:Q" in asked }
        first.completeExceptionally(FfiException.Timeout())
        waitUntil("the first ended") { logged.size == 1 }
        m.closeUnless { false }
        second.completeExceptionally(FfiException.NotConnected())
        waitUntil("said") { posted.any { it.first == other } }
        assertEquals(listOf(other to text("mobile.admin.not_connected")), posted.toList())
    }

    /** The new call's card can come, and be tapped, before the start's answer. */
    @Test
    fun aCallAlreadyJoinedFromItsCardIsNotJoinedAgainByItsStart() = runBlocking<Unit> {
        val m = model()
        val starting = CompletableDeferred<String>()
        val joining = CompletableDeferred<Unit>()
        start = { starting.await() }
        join = { joining.await(); VideoCallLink("$ADDRESS/$it", false) }
        m.ready()
        m.start()
        m.join(room, "new")
        starting.complete("new")
        m.sheet.await("closed") { !it.open }
        joining.complete(Unit)
        m.joining.await("joined") { it.isEmpty() }
        m.join(room, "c")
        waitUntil("the next one") { opened.any { it.url == "$ADDRESS/c" } }
        // The card's tap was newer than the start's: it stays.
        assertEquals(2L, opened.first().tap.no)
        assertEquals(listOf("join:new:true:false", "join:c:true:false"), asked.filter { it.startsWith("join") })
        assertEquals(2, opened.size)
        assertFalse(m.ready().busy)
    }

    @Test
    fun theOptionsAreAskedAgainOnlyWhereThatMayHelp() = runBlocking<Unit> {
        val m = model()
        options = { throw FfiException.NotConnected() }
        m.openSheet(room, "general", direct = false, over = over)
        m.sheet.await("failed") { it.asked is CallAsked.Failed }
        // The same room's button again (a double tap): the sheet as it is.
        m.openSheet(room, "general", direct = false, over = over)
        options = { throw notEnabled }
        m.retry()
        m.sheet.await("not enabled") { it.asked == CallAsked.Failed(notEnabledProblem) }
        m.retry()
        assertEquals(CallAsked.Failed(notEnabledProblem), m.sheet.value.asked)
        m.dismiss()
        // A sheet closed while it asks: its late answer does not reach the next one.
        val slow = CompletableDeferred<VideoCallOptions>()
        options = { slow.await() }
        m.openSheet(room, "general", direct = false, over = over)
        waitUntil("asked") { asked.size == 3 }
        m.dismiss()
        options = { VideoCallOptions(mic = false, cam = false, embedded = true) }
        m.ready(other)
        slow.complete(VideoCallOptions(mic = true, cam = true, embedded = false))
        assertEquals(CallAsked.Options(VideoCallOptions(false, false, true)), m.sheet.value.asked)
        assertEquals(listOf("options:R", "options:R", "options:R", "options:Q"), asked.toList())
    }

    @Test
    fun noAddressAndNoIdIsWrittenOut() = runBlocking<Unit> {
        val m = model()
        join = { id -> if (id == "secret-id") throw FfiException.Network("secret-reason") else VideoCallLink("$ADDRESS/token", false) }
        m.join(room, "secret-id")
        waitUntil("failed") { posted.size == 1 }
        m.join(room, "b")
        waitUntil("opened") { opened.size == 1 }
        m.openSheet(room, "secret-name", direct = false, over = over)
        for (out in logged + listOf(m.toString(), m.sheet.value.toString(), opened.single().toString(), said().toString())) {
            for (secret in listOf("secret", "meet.example.com", "token")) assertFalse(out, out.contains(secret))
        }
        assertEquals(listOf("call join failed: Network"), logged.toList())
    }

    // The rows

    /** A call's row is a system row: reported on screen as any other, in a room and in a thread; the report is what loads its card. */
    @Test
    fun aCallsRowIsReportedAsAnyOther() = runBlocking<Unit> {
        val row = message("call", 2, body = MessageBody.System(text("room_render.sys.uj")), call = call(VideoCallState.Loading))
        for (thread in listOf(null, OpenThread("S", "R", "call", "call"))) {
            val fake = FakeRoom()
            val s = RoomSession(
                key = OpenRoom("S", "R"),
                scope = CoroutineScope(appScope.coroutineContext + SupervisorJob()),
                appScope = appScope,
                open = { fake.observer = it; fake },
                zone = { ZoneId.of("UTC") },
                post = {},
                log = {},
                composer = Composer(),
                thread = thread,
            )
            s.start { true }
            s.phase.await("open") { it == RoomPhase.Open }
            s.screen(true)
            fake.publish(timeline(message("a", 1), row))
            val view = s.view.await("view") { it.messages == 2 }
            val item = view.items.filterIsInstance<TimelineItem.Message>().single { it.row.id == "call" }
            assertEquals(row.call, item.row.call)
            s.layout(VisibleRows.of(listOf(LaidOut(item.key, 0, 100)), 0, 1000) { false }, view.epoch, view.viewing)
            assertTrue("$thread", "shown:call" in fake.calls)
            s.close()
        }
    }

    // Wiring the unit tests cannot see

    private fun file(path: String): java.io.File =
        listOf(java.io.File("src/main/$path"), java.io.File("app/src/main/$path")).firstOrNull { it.exists() } ?: error("$path not found")

    private fun source(path: String): String = SourceGuard.stripComments(file("$MAIN/$path").readText())

    @Test
    fun nothingOfACallIsSaved() {
        val ui = file("$MAIN/ui/Calls.kt")
        val (saving, target) = SourceGuard.savingFunctions(file(MAIN))
        val functions = Regex("""\bfun (?:\w+\.)?(\w+)\(""").findAll(source("ui/Calls.kt")).map { it.groupValues[1] }.toList()
        assertTrue(functions.toString(), listOf("CallCardView", "CallSheetHost", "CallSwitch", "CallAction", "openCall").all { it in functions })
        for (fn in functions) assertFalse("$fn saves state", target(ui, fn) in saving)
        for (code in listOf(source("ui/Calls.kt"), source("app/Calls.kt"))) {
            for (banned in listOf("rememberSaveable", "Saver", "SavedStateHandle", "SharedPreferences", "writeText", "ClipData", "Log.", "print(", "println(")) {
                assertFalse(banned, code.contains(banned))
            }
        }
        // The activity's saved state holds nothing of it.
        assertFalse(source("MainActivity.kt").substringAfter("override fun onSaveInstanceState").substringBefore("private fun readNav").contains("call", ignoreCase = true))
        // Each log line of the model names the error's class alone.
        val lines = source("app/Calls.kt").lines().filter { Regex("""\blog\(""").containsMatchIn(it) }
        assertEquals(3, lines.size)
        for (line in lines) assertTrue(line, Regex("""log\("call \w+ failed: \$\{(e|error)\.javaClass\.simpleName}"\)""").containsMatchIn(line))
        assertFalse(Regex("""data class CallOpen""").containsMatchIn(source("app/Calls.kt")))
    }

    @Test
    fun theCallOpensInATaskOfItsOwnAndItsExceptionsAreNotNamed() {
        val open = source("ui/Calls.kt").substringAfter("fun Activity.openCall(")
        for (part in listOf("Intent.ACTION_VIEW", "Intent.CATEGORY_BROWSABLE", "Intent.FLAG_ACTIVITY_NEW_TASK", "Browser.EXTRA_APPLICATION_ID, packageName")) {
            assertTrue(part, open.contains(part))
        }
        val whole = source("ui/Calls.kt")
        for (banned in listOf("CustomTabs", "rememberLinkOpener", "resolveActivity", "WebView")) assertFalse(banned, whole.contains(banned))
        assertEquals(listOf("_: ActivityNotFoundException", "_: SecurityException"), Regex("""catch \(([^)]*)\)""").findAll(open).map { it.groupValues[1] }.toList())
        // The hint's words come from the activity, before the browser is in front.
        assertTrue(open.contains("Toast.makeText(this, getString(R.string.videoconf_embedded_hint_body), Toast.LENGTH_LONG)"))
        assertTrue(open.indexOf("Toast.makeText") < open.indexOf("startActivity("))
        // Taken only while resumed.
        val activity = source("MainActivity.kt")
        val taken = "core.callOpen.filterNotNull().collect { open -> core.awaitAgeOpen(); core.takeCall(open)?.let { openCall(core, it) } }"
        assertTrue(activity.contains("repeatOnLifecycle(Lifecycle.State.RESUMED) {\n                $taken"))
        assertEquals(1, Regex("""\bcallOpen\b""").findAll(activity).count())
    }

    @Test
    fun theAppAsksForNoCameraAndNoMicrophone() {
        val manifest = file("AndroidManifest.xml").readText()
        assertTrue(manifest.contains("android.permission.INTERNET"))
        assertFalse(manifest.contains("CAMERA"))
        assertFalse(manifest.contains("RECORD_AUDIO"))
    }

    /** The card in the row, the button first in the room's bar alone, the entry, the sheet's host. */
    @Test
    fun theCardTheButtonTheEntryAndTheSheetAreWired() {
        assertTrue(source("ui/MessageRow.kt").contains("CallCardView(serverId, call, calls, which, openMenu, menuLabel, toRow, core.clock, Modifier.menuKey(openMenu))"))
        val room = source("ui/RoomScreen.kt")
        assertTrue(room.contains("rememberCallContext(core, entry, session.key, StatusText.online(timed.snapshot))"))
        assertTrue(room.contains("                        calls = calls,\n"))
        val shell = source("ui/AppShell.kt")
        assertTrue(shell.contains("actions = {\n                CallAction(core, screen)\n                SearchMessagesAction(core, screen)\n                ThreadsAction(core, screen)"))
        assertEquals(1, Regex("""CallAction\(""").findAll(shell).count())
        assertTrue(shell.contains("if (entry != null) key(entry) { CallSheetHost(entry, core.clock) }"))
        val details = source("ui/RoomDetails.kt")
        assertTrue(details.contains("e == DetailsEntry.CALL -> core.openCall(screen.room)"))
        assertTrue(details.contains(".clickable(enabled = enabled, role = Role.Button, onClick = onClick)"))
        assertTrue(details.contains("enabled = off == null, below = off?.reason?.let { tr(it) }"))
        val calls = source("ui/Calls.kt")
        for (part in listOf(
            "confirmValueChange = { it != SheetValue.Hidden || CallRules.canLeave(model.sheet.value) },",
            // It would not cancel the call that is being joined.
            "SheetButton.CANCEL -> TextButton(onClick = model::dismiss, enabled = !busy,",
            // The wait after a start that failed, asked at the tap; the button keeps the focus meanwhile.
            "if (SubmitRules.takesTap(busy, shown.canStart) && CallRules.waited(model.sheet.value, gate, clock())) model.start()",
            "enabled = SubmitRules.enabled(busy, shown.canStart),",
            "gateClock(gate, state.waits.toULong(), clock)",
            "modifier = Modifier.fillMaxWidth().touchesRestart(gate, clock).focusGoesOn(shown.buttons)",
            "if (!CallRules.inBar(header?.videoCall) || !LayoutRules.callInBar(pane, LocalDensity.current.fontScale)) return",
            "CallButton.JOIN -> cx.join(call.callId)",
            "CallButton.AGAIN, CallButton.BACK -> cx.start()",
            "if (card.busy) stateDescription = joining",
            "contentDescription = spoken",
            "onLongClick(label = menuLabel)",
            "if (open.embedded && core.takeCallHint()) Toast.makeText(",
        )) assertTrue(part, calls.contains(part))
        // A notice waits until the sheet that would cover it is closed.
        assertTrue(shell.contains("e.calls.sheet.collectAsStateWithLifecycle().value.open"))
        assertTrue(shell.contains("Messages(core, snackbar, hold = calling)"))
        assertTrue(shell.contains("LaunchedEffect(first?.id, hold) {\n        if (first == null || hold) return@LaunchedEffect"))
    }

    private companion object {
        const val ADDRESS = "https://meet.example.com/r"
        const val MAIN = "kotlin/io/github/sokolcloud/rustket"
    }
}
