package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The details screen's model and rules: the details read when it opens and again only for
 * another digest, a failed read's Retry, the entries and the actions by the record (a
 * one-to-one room, a preview, each mark), each action's states (busy, a second tap, done by the
 * facade, each refusal, the unknown outcome), a failure said in the sheet itself, an action that
 * outlives its screen and runs once per room, the addresses of a room's texts.
 */
class RoomDetailsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** Every digest reaches the model, also the same one twice (a state flow would merge them). */
    private val digests = MutableSharedFlow<ULong?>(replay = 1, extraBufferCapacity = 16).apply { tryEmit(null) }
    private val reads = AtomicInteger()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val done = CopyOnWriteArrayList<RoomAction>()
    private val acted = CopyOnWriteArrayList<RoomAction>()

    @Volatile private var record: RoomDetails = roomDetails()

    @Volatile private var readAnswer: suspend () -> RoomDetails = { record }

    @Volatile private var actAnswer: suspend (RoomAction) -> Unit = {}

    @After
    fun stop() = scope.cancel()

    private fun child() = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[kotlinx.coroutines.Job]))

    private fun model(gate: RoomActionGate = RoomActionGate(), inPlace: Boolean = false) = RoomDetailsModel(
        OpenRoom("s", "R"),
        child(),
        digests,
        read = {
            reads.incrementAndGet()
            readAnswer()
        },
        act = { a ->
            acted += a
            actAnswer(a)
        },
        post = { posted += it },
        done = { done += it },
        log = {},
        // The app's scope: an action outlives the model.
        actionScope = scope,
        gate = gate,
        failureInPlace = inPlace,
    )

    @Test
    fun theDetailsAreReadWhenTheyOpenAndAgainOnlyForAnotherDigest() = runBlocking<Unit> {
        digests.tryEmit(7u)
        val m = model()
        m.state.await("read") { it.details != null }
        assertEquals(1, reads.get())
        // The same digest again (a timeline that changed something else): nothing asked (a
        // fixed wait bounds the window).
        digests.tryEmit(null)
        digests.tryEmit(7u)
        Thread.sleep(200)
        assertEquals(1, reads.get())
        record = roomDetails(topic = "new")
        digests.tryEmit(8u)
        m.state.await("read again") { it.details?.topic == "new" }
        assertEquals(2, reads.get())
        // A later read wins; an older answer is never shown over it.
        val slow = CompletableDeferred<Unit>()
        readAnswer = {
            slow.await()
            roomDetails(topic = "old")
        }
        digests.tryEmit(9u)
        waitUntil("asked") { reads.get() == 3 }
        readAnswer = { roomDetails(topic = "newest") }
        digests.tryEmit(10u)
        m.state.await("the newest") { it.details?.topic == "newest" }
        slow.complete(Unit)
        // The older call was cancelled with its job: its answer never shows.
        waitUntil("four reads") { reads.get() == 4 }
        assertEquals("newest", m.state.value.details?.topic)
    }

    @Test
    fun aFailedReadSaysSoAndRetryReadsAgain() = runBlocking<Unit> {
        readAnswer = { throw FfiException.Network("down") }
        val m = model()
        val failed = m.state.await("failed") { it.error != null }
        assertNull(failed.details)
        readAnswer = { record }
        m.reload()
        m.state.await("read") { it.details != null && it.error == null }
    }

    @Test
    fun theEntriesFollowTheRecord() {
        val all = listOf(
            DetailsEntry.MEMBERS, DetailsEntry.PINNED, DetailsEntry.STARRED, DetailsEntry.MENTIONS, DetailsEntry.FILES,
            DetailsEntry.THREADS, DetailsEntry.SEARCH,
        )
        assertEquals(all, DetailsRules.entries(roomDetails(), threads = true, search = true, call = null))
        // Threads and search only where the room's bar has them.
        assertEquals(all.take(5), DetailsRules.entries(roomDetails(), threads = false, search = false, call = null))
        // A one-to-one direct message: no members (its partner's card), no mentions (as the desktop).
        val dm = roomDetails(kind = RoomKind.Direct, dmUsername = "bob")
        assertEquals(all - DetailsEntry.MEMBERS - DetailsEntry.MENTIONS, DetailsRules.entries(dm, threads = true, search = true, call = null))
        assertEquals("bob", DetailsRules.partner(dm))
        // A direct message of two or more: its members, no mentions.
        val group = roomDetails(kind = RoomKind.GroupDirect)
        assertNull(DetailsRules.partner(group))
        assertEquals(all - DetailsEntry.MENTIONS, DetailsRules.entries(group, threads = true, search = true, call = null))
        // A preview: the stars and mentions too (a public room's exist), as the desktop.
        assertEquals(all - DetailsEntry.THREADS, DetailsRules.entries(roomDetails(joined = false), threads = false, search = true, call = null))
        // The discussions and a team's rooms where the facade says the room has them, after the threads.
        val with = all.flatMap { if (it == DetailsEntry.THREADS) listOf(it, DetailsEntry.DISCUSSIONS, DetailsEntry.CHANNELS) else listOf(it) }
        assertEquals(with, DetailsRules.entries(roomDetails(discussions = true, teamChannels = true), threads = true, search = true, call = null))
        assertEquals(with - DetailsEntry.CHANNELS, DetailsRules.entries(roomDetails(discussions = true), threads = true, search = true, call = null))
        assertEquals(PanelKind.DISCUSSIONS, DetailsRules.panel(DetailsEntry.DISCUSSIONS))
        assertEquals(PanelKind.CHANNELS, DetailsRules.panel(DetailsEntry.CHANNELS))
        // The video call first, where the room's header has one, also one that is not available now.
        for (offer in VideoCallOffer.entries) {
            assertEquals(listOf(DetailsEntry.CALL) + all, DetailsRules.entries(roomDetails(), threads = true, search = true, call = offer))
        }
        assertNull(DetailsRules.panel(DetailsEntry.CALL))
        assertEquals(PanelKind.FILES, DetailsRules.panel(DetailsEntry.FILES))
        assertNull(DetailsRules.panel(DetailsEntry.SEARCH))
    }

    @Test
    fun theActionsAreTheFacadesAndTheMarksAndTextsTheRecords() {
        assertEquals(listOf(RoomAction.FAVORITE, RoomAction.HIDE, RoomAction.LEAVE), DetailsRules.actions(roomDetails()))
        assertEquals(RoomAction.UNFAVORITE, DetailsRules.actions(roomDetails(favorite = true)).first())
        assertEquals(listOf(RoomAction.HIDE), DetailsRules.actions(roomDetails(actions = roomActions(favorite = false, hide = true, leave = false))))
        // A preview: the facade offers nothing.
        assertTrue(DetailsRules.actions(roomDetails(joined = false, actions = roomActions(false, false, false))).isEmpty())
        assertTrue(DetailsRules.confirms(RoomAction.LEAVE) && DetailsRules.confirms(RoomAction.HIDE))
        assertFalse(DetailsRules.confirms(RoomAction.FAVORITE))
        assertEquals(text("room_panel.confirm_leave", "room" to "general"), DetailsRules.question(RoomAction.LEAVE, "general"))
        assertNull(DetailsRules.question(RoomAction.FAVORITE, "general"))

        assertTrue(DetailsRules.marks(roomDetails()).isEmpty())
        assertEquals(listOf(text("room_panel.read_only")), DetailsRules.marks(roomDetails(readOnly = true)))
        assertEquals(listOf(text("room_panel.archived")), DetailsRules.marks(roomDetails(archived = true)))
        assertEquals(listOf(text("room_panel.encrypted")), DetailsRules.marks(roomDetails(encrypted = true)))
        assertEquals(listOf(text("create_room.broadcast")), DetailsRules.marks(roomDetails(broadcast = true)))
        assertEquals(text("room_panel.type_private"), DetailsRules.kind(RoomKind.Private))
        assertEquals(text("room_panel.type_team"), DetailsRules.kind(RoomKind.Team(true)))
        assertEquals(text("room_panel.members_count", "count" to 3L), DetailsRules.members(roomDetails()))
        assertNull(DetailsRules.members(roomDetails(memberCount = null)))
    }

    @Test
    fun anActionRunsOncePerTapAndIsDoneOnlyWhenTheFacadeSays() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        val gate = CompletableDeferred<Unit>()
        actAnswer = { gate.await() }
        m.run(RoomAction.FAVORITE)
        m.state.await("busy") { it.busy == RoomAction.FAVORITE }
        waitUntil("asked") { acted.size == 1 }
        // A second tap meanwhile, also of another action: nothing.
        m.run(RoomAction.FAVORITE)
        m.run(RoomAction.HIDE)
        // Not favourited before the facade answers.
        assertFalse(m.state.value.details!!.favorite)
        record = roomDetails(favorite = true)
        gate.complete(Unit)
        val after = m.state.await("the new details") { it.busy == null && it.details?.favorite == true }
        assertEquals(listOf(RoomAction.FAVORITE), acted.toList())
        assertEquals(RoomAction.UNFAVORITE, DetailsRules.actions(after.details!!).first())
        assertEquals(listOf(RoomAction.FAVORITE), done.toList())
        // The favourite says nothing: its row shows it.
        assertTrue(posted.isEmpty())
    }

    @Test
    fun hideAndLeaveAreDoneWithTheirSentence() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        m.run(RoomAction.HIDE)
        waitUntil("hidden") { done.size == 1 }
        assertEquals(listOf(text("room_panel.hidden_ok")), posted.toList())
        m.state.await("idle") { it.busy == null }
        m.run(RoomAction.LEAVE)
        waitUntil("left") { done.size == 2 }
        assertEquals(listOf(RoomAction.HIDE, RoomAction.LEAVE), done.toList())
        assertEquals(text("room_panel.left_ok"), posted.last())
    }

    @Test
    fun eachFailureHasItsSentenceAndNothingIsDone() = runBlocking<Unit> {
        val m = model()
        m.state.await("read") { it.details != null }
        val cases = listOf(
            FfiException.Refused(Refusal.LAST_OWNER) to text("mobile.refusal.last_owner"),
            FfiException.Refused(Refusal.NOT_ALLOWED) to text("admin.not_allowed"),
            FfiException.Network("down") to text("mobile.details.unknown_outcome"),
            FfiException.Timeout() to text("mobile.details.unknown_outcome"),
            FfiException.Server("500") to text("mobile.details.unknown_outcome"),
            FfiException.RateLimited(1000u) to text("mobile.details.unknown_outcome"),
        )
        for ((i, case) in cases.withIndex()) {
            val (e, sentence) = case
            actAnswer = { throw e }
            m.run(RoomAction.LEAVE)
            waitUntil("said $i") { posted.size == i + 1 }
            assertEquals(sentence, posted.last())
            m.state.await("idle $i") { it.busy == null }
        }
        assertTrue(done.isEmpty())
        // The state tells what happened: the details are read again after each.
        waitUntil("read again") { reads.get() >= 1 + cases.size }
    }

    @Test
    fun theSheetSaysAFailureItselfUntilItCloses() = runBlocking<Unit> {
        val m = model(inPlace = true)
        m.state.await("read") { it.details != null }
        actAnswer = { throw FfiException.Refused(Refusal.LAST_OWNER) }
        m.run(RoomAction.LEAVE)
        // In the sheet, the actions usable again; no notice under it.
        m.state.await("its line") { it.failure == text("mobile.refusal.last_owner") && it.busy == null }
        waitUntil("read again") { reads.get() == 2 }
        assertTrue(posted.isEmpty())
        // The next action clears it.
        val gate = CompletableDeferred<Unit>()
        actAnswer = {
            gate.await()
            throw FfiException.Network("down")
        }
        m.run(RoomAction.HIDE)
        m.state.await("cleared") { it.failure == null && it.busy == RoomAction.HIDE }
        // Closed meanwhile (the user closed the sheet): the failure is a notice.
        m.close()
        gate.complete(Unit)
        waitUntil("said") { posted.size == 1 }
        assertEquals(text("mobile.details.unknown_outcome"), posted.single())
        assertTrue(done.isEmpty())
    }

    @Test
    fun anActionOutlivesItsScreenAndRunsOncePerRoom() = runBlocking<Unit> {
        val gate = RoomActionGate()
        val m = model(gate)
        m.state.await("read") { it.details != null }
        val answer = CompletableDeferred<Unit>()
        actAnswer = { answer.await() }
        m.run(RoomAction.LEAVE)
        waitUntil("asked") { acted.size == 1 }
        // The screen closes (Back, the room's end); another screen of the room shows it busy and
        // does not run a second.
        m.close()
        val again = model(gate)
        again.state.await("busy elsewhere") { it.details != null && it.busy == RoomAction.LEAVE }
        again.run(RoomAction.LEAVE)
        again.run(RoomAction.HIDE)
        answer.complete(Unit)
        // The action ends and does its follow-up all the same.
        waitUntil("done") { done.size == 1 }
        assertEquals(listOf(text("room_panel.left_ok")), posted.toList())
        assertEquals(listOf(RoomAction.LEAVE), acted.toList())
        again.state.await("idle") { it.busy == null }
        again.close()
    }

    @Test
    fun theTextsAddressesAreTappable() {
        val body = "See https://example.com/a?b=1, and (mailto:x@example.com). Not ftp://x or http:// alone.\nhttp://y.example/z"
        val links = DetailsRules.links(body)
        assertEquals(listOf("https://example.com/a?b=1", "mailto:x@example.com", "http://y.example/z"), links.map { it.second })
        for ((range, url) in links) assertEquals(url, body.substring(range.first, range.last + 1))
        assertTrue(DetailsRules.links("no address").isEmpty())
    }

    @Test
    fun anAddressWithUserInfoNamesItsHost() {
        for ((url, host) in listOf(
            "https://bank.example@evil.example/x" to "evil.example",
            "https://bank.example:80@Evil.example:81?a@b" to "evil.example:81",
            "https:\\\\bank.example@evil.example\\@c" to "evil.example",
            "https://bank.example/@x" to null,
            "https://bank.example?a@b" to null,
            "mailto:bob@corp.example" to null,
        )) assertEquals(url, host, DetailsRules.hostBehindUser(url))
    }

    @Test
    fun theStateNamesNoText() {
        val s = DetailsState(roomDetails(name = "secret room", topic = "secret topic"))
        assertFalse(s.toString().contains("secret"))
    }
}
