package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionsPage
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.NewDiscussion
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomsQuery
import io.github.sokolcloud.rustket.ffi.StartedDiscussion
import io.github.sokolcloud.rustket.ffi.TeamChannelRow
import io.github.sokolcloud.rustket.ffi.TeamChannelsPage
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A room's discussions and a team's rooms: the lists' pages, search and failures; the form of a
 * new discussion: the name from the draft or the person's own, one call per tap, a first message
 * only where the draft offers one, the outcome said on the form or, once it was left, as a notice;
 * its place on the navigation and in the saved state.
 */
class DiscussionsTest {
    private val room = OpenRoom("S", "A")
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private fun own() = CoroutineScope(scope.coroutineContext + SupervisorJob())

    // The lists

    @Test
    fun theDiscussionsComeInPagesEachOnceAndByTheNameTyped() = runBlocking<Unit> {
        val asked = CopyOnWriteArrayList<RoomsQuery>()
        val m = Discussions(room, own(), 0, { q ->
            asked += q
            when {
                q.text == "x" -> DiscussionsPage(listOf(discussionRow("x")), 1u, null)
                q.offset == 0u -> DiscussionsPage(listOf(discussionRow("a"), discussionRow("b")), 3u, 25u)
                // One started meanwhile moved "b" on to this page.
                else -> DiscussionsPage(listOf(discussionRow("b"), discussionRow("c")), 4u, null)
            }
        }, {})
        m.state.await("the first page") { it.loaded && !it.loading }
        m.reachedEnd()
        val all = m.state.await("the second") { it.nextOffset == null && !it.loading }
        assertEquals(listOf("a", "b", "c"), all.hits.map { it.rid })
        assertEquals(4uL, all.total)
        m.type("x")
        val found = m.state.await("found") { it.asked == "x" && it.loaded }
        assertEquals(listOf("x"), found.hits.map { it.rid })
        assertEquals(listOf("" to 0u, "" to 25u, "x" to 0u), asked.map { it.text to it.offset })
    }

    @Test
    fun aTeamsRoomsAreListedAndAFailureSaysWhyAndIsAskedAgain() = runBlocking<Unit> {
        var fail: FfiException? = FfiException.NotConnected()
        val m = TeamChannels(room, own(), 0, { fail?.let { throw it }; TeamChannelsPage(listOf(channel("a")), 1u, null) }, {})
        val down = m.state.await("failed") { it.error != null }
        assertEquals(MessageSearchRules.failure(FfiException.NotConnected()), down.error)
        assertTrue(down.error!!.retry)
        fail = FfiException.Refused(Refusal.NOT_ALLOWED)
        m.retry()
        assertEquals(text("room_panel.err_not_allowed"), m.state.await("refused") { it.error != null && it.error != down.error }.error!!.text)
        fail = null
        m.refresh()
        assertEquals(listOf("a"), m.state.await("listed") { it.loaded }.hits.map { it.rid })
    }

    private fun channel(rid: String, private: Boolean = false, joined: Boolean = true, members: ULong? = null) =
        TeamChannelRow(rid, "name $rid", private, joined, members, "")

    @Test
    fun theRowsSayWhatTheyAre() {
        assertEquals(text("teams.discussion_empty"), DiscussionRules.messages(0u))
        assertEquals(text("teams.messages_count", "count" to 3L), DiscussionRules.messages(3u))
        // Without a message its time is the start's: not said as one of a message.
        assertNull(DiscussionRules.time(0u, 5) { "t$it" })
        assertEquals("t5", DiscussionRules.time(1u, 5) { "t$it" })
        assertNull(DiscussionRules.time(1u, null) { "t$it" })
        assertNull(DiscussionRules.notJoined(true))
        assertEquals(text("teams.not_joined"), DiscussionRules.notJoined(false))
        assertEquals(text("teams.discussion"), DiscussionRules.title(" "))
        assertNull(DiscussionRules.title("name"))
        assertEquals(RoomKind.Private, DiscussionRules.kind(channel("a", private = true)))
        assertEquals(RoomKind.Channel, DiscussionRules.kind(channel("a")))
        assertNull(DiscussionRules.members(channel("a")))
        assertEquals(text("room_panel.members_count", "count" to 7L), DiscussionRules.members(channel("a", members = 7u)))
        assertEquals(text("teams.no_discussions"), DiscussionRules.nothing(PanelKind.DISCUSSIONS, PagedState<Any>()))
        assertEquals(text("teams.no_rooms"), DiscussionRules.nothing(PanelKind.CHANNELS, PagedState<Any>()))
        assertEquals(text("directory.empty"), DiscussionRules.nothing(PanelKind.CHANNELS, PagedState<Any>(asked = "x")))
    }

    // The form

    private val sent = CopyOnWriteArrayList<NewDiscussion>()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val started = CopyOnWriteArrayList<Pair<String, String>>()
    private val changed = AtomicInteger()
    @Volatile private var draft: () -> DiscussionDraft = { discussionDraft("from the message") }
    @Volatile private var answer: suspend () -> StartedDiscussion = { started("D") }

    private val kept = CopyOnWriteArrayList<Triple<String, String, Boolean>>()
    private val reads = AtomicInteger()
    private val waits = AtomicInteger()

    /** Done: the account is loaded. */
    private val loaded = CompletableDeferred<Unit>()

    private fun started(rid: String, unsent: String? = null, notAdded: List<String> = emptyList()) = StartedDiscussion(rid, unsent, notAdded)

    private fun form(start: DiscussionFields? = null, from: String? = "m") = DiscussionForm(
        room,
        from,
        own(),
        PeoplePicker(own(), 0, { results() }, {}, NewRules.MAX_MEMBERS, start?.members.orEmpty()),
        read = { reads.incrementAndGet(); draft() },
        loaded = { waits.incrementAndGet(); loaded.await() },
        make = { sent += it; answer() },
        log = {},
        actionScope = appScope,
        post = { posted += it },
        keep = { rid, words, left -> kept += Triple(rid, words, left) },
        started = { rid, name -> started += rid to name },
        changed = { changed.incrementAndGet() },
        start = start,
    )

    private suspend fun DiscussionForm.ready() = state.await("the draft") { it.draft != null }

    @Test
    fun theFormStartsWithTheDraftAndSendsWhatItHoldsOnce() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        answer = { gate.await(); started("D") }
        val f = form()
        assertEquals("from the message", f.ready().name)
        f.name(" plan ")
        f.first("hello")
        f.members.choose(Chosen("bob", "Bob"))
        f.create()
        f.create()
        waitUntil("sent") { sent.size == 1 }
        f.create()
        gate.complete(Unit)
        waitUntil("started") { started.isNotEmpty() }
        // Made: another tap makes no second one.
        f.create()
        assertEquals(listOf(NewDiscussion("m", "plan", listOf("bob"), "hello", false)), sent.toList())
        assertEquals(listOf("D" to "plan"), started.toList())
        assertEquals(1, changed.get())
        assertTrue(posted.isEmpty())
    }

    @Test
    fun noFirstMessageGoesWhereTheDraftOffersNone() = runBlocking<Unit> {
        // The room is encrypted: no name from the message, no first message, and the form says why.
        draft = { discussionDraft(encrypted = true) }
        val f = form(DiscussionFields("plan", first = "words typed before"))
        val s = f.ready()
        assertEquals(text("create_room.first_message_encrypted"), DiscussionRules.noFirstMessage(s.draft!!))
        assertEquals(text("create_room.first_message_unknown"), DiscussionRules.noFirstMessage(discussionDraft(firstMessage = false)))
        assertNull(DiscussionRules.noFirstMessage(discussionDraft()))
        f.create()
        waitUntil("sent") { sent.size == 1 }
        assertNull(sent[0].firstMessage)
        // Nor are the words kept in the saved state.
        assertEquals("", f.fields()!!.first)
    }

    @Test
    fun aRoomEncryptedMeanwhileTakesTheFirstMessageAway() = runBlocking<Unit> {
        val f = form()
        f.ready()
        f.first("hello")
        draft = { discussionDraft(encrypted = true) }
        answer = { throw FfiException.EncryptionRequired() }
        f.create()
        val s = f.state.await("read again") { it.draft?.encrypted == true && !it.busy }
        assertEquals(text("create_room.first_message_encrypted"), s.error)
        // The person's name stays.
        assertEquals("from the message", s.name)
    }

    @Test
    fun aFailureIsSaidAndTheSameCallMayGoAgain() = runBlocking<Unit> {
        val sentences = listOf(
            FfiException.Network("down") to text("mobile.discussion.maybe_started"),
            FfiException.Timeout() to text("mobile.discussion.maybe_started"),
            FfiException.NotConnected() to text("mobile.admin.not_connected"),
            FfiException.Refused(Refusal.NOT_ALLOWED) to text("create_room.parent_not_allowed"),
            FfiException.Refused(Refusal.MESSAGE_GONE) to ErrorText.refusal(Refusal.MESSAGE_GONE, null),
            FfiException.MessageTooLong(5u) to text("room_composer.too_long", "count" to 5L),
            IllegalStateException("panic") to text("mobile.discussion.maybe_started"),
        )
        val f = form()
        f.ready()
        for ((i, s) in sentences.withIndex()) {
            answer = { throw s.first }
            f.create()
            assertEquals(s.second, f.state.await("answer $i") { it.tries == i + 1 && !it.busy }.error)
        }
        // Only what may have been made reads the list again, a moment after its state shows.
        waitUntil("read again") { changed.get() == 3 }
        answer = { started("D") }
        f.create()
        waitUntil("started") { started.isNotEmpty() }
        assertEquals(1, sent.map { it.copy(again = false) }.toSet().size)
        // From the first call on that may have made it each one says that it asks again.
        assertEquals(listOf(false, true, true, true, true, true, true, true), sent.map { it.again })
    }

    @Test
    fun aFormLeftWhileItRunsGoesOnAndOpensNothing() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        answer = { gate.await(); started("D") }
        val f = form()
        f.ready()
        f.create()
        waitUntil("sent") { sent.size == 1 }
        f.close()
        gate.complete(Unit)
        waitUntil("the list is read again") { changed.get() == 1 }
        // Its failure is a notice.
        answer = { throw FfiException.NotConnected() }
        val second = CompletableDeferred<Unit>()
        answer = { second.await(); throw FfiException.NotConnected() }
        val g = form()
        g.ready()
        g.create()
        waitUntil("sent") { sent.size == 2 }
        g.close()
        second.complete(Unit)
        waitUntil("said") { posted.toList() == listOf(text("mobile.admin.not_connected")) }
        // There is no form to try again in.
        val third = CompletableDeferred<Unit>()
        answer = { third.await(); throw FfiException.Timeout() }
        val h = form()
        h.ready()
        h.create()
        waitUntil("sent") { sent.size == 3 }
        h.close()
        third.complete(Unit)
        waitUntil("said") { posted.lastOrNull() == text("mobile.discussion.maybe_started_left") }
        assertTrue(started.isEmpty())
    }

    @Test
    fun whatADiscussionThatWasThereLacksIsKeptAndSaid() = runBlocking<Unit> {
        answer = { started("D", unsent = "hello", notAdded = listOf("bob", "eve")) }
        val f = form()
        f.ready()
        f.first("hello")
        f.members.choose(Chosen("bob", "Bob"))
        f.create()
        waitUntil("started") { started.isNotEmpty() }
        assertEquals(listOf(Triple("D", "hello", false)), kept.toList())
        val said = text("mobile.discussion.not_added", "names" to "Bob, eve")
        assertEquals(listOf(said), posted.toList())
        // Also from a form left meanwhile, which opens nothing: a notice says where they are.
        val gate = CompletableDeferred<Unit>()
        answer = { gate.await(); started("E", unsent = "hello") }
        val g = form()
        g.ready()
        g.create()
        waitUntil("sent") { sent.size == 2 }
        g.close()
        gate.complete(Unit)
        waitUntil("kept") { kept.toList() == listOf(Triple("D", "hello", false), Triple("E", "hello", true)) }
        waitUntil("the list is read again") { changed.get() == 2 }
        assertEquals(1, started.size)
        assertEquals(listOf(said, text("mobile.discussion.first_unsent")), posted.toList())
    }

    @Test
    fun aFormBeforeItsAccountIsLoadedWaitsAndAsksAgain() = runBlocking<Unit> {
        draft = { throw FfiException.NotConnected() }
        val own = DiscussionFields("mine", listOf(Chosen("bob", "Bob")), "hello")
        val f = form(own)
        waitUntil("it waits") { waits.get() == 1 }
        assertNull("the ring stays", f.state.value.draftError)
        assertEquals(own, f.fields())
        draft = { discussionDraft("from the message") }
        loaded.complete(Unit)
        val s = f.ready()
        assertEquals("mine" to "hello", s.name to s.first)
        assertEquals(own, f.fields())
        assertEquals(2, reads.get())
    }

    /** Restored behind another room, whose messages are not there yet: what failed there is asked again in front. */
    @Test
    fun aReadThatFailedBehindAnotherRoomIsDoneAgainInFront() = runBlocking<Unit> {
        draft = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        val f = form(DiscussionFields("", first = "hello"))
        f.state.await("failed") { it.draftError != null }
        draft = { discussionDraft("from the message") }
        f.toFront()
        assertEquals("hello", f.ready().first)
        assertEquals(2, reads.get())
        f.toFront()
        assertEquals("nothing failed", 2, reads.get())
    }

    @Test
    fun aRetryAtTheMomentTheFailureShowsAsksAgain() = runBlocking<Unit> {
        val gate = CountDownLatch(1)
        draft = { gate.await(); throw FfiException.NotSignedIn() }
        val f = form(from = null)
        // On the thread that publishes the failure, before anything after it runs.
        scope.launch(Dispatchers.Unconfined) {
            f.state.first { it.draftError != null }
            draft = { discussionDraft("again") }
            f.load()
        }
        gate.countDown()
        assertEquals("again", f.ready().name)
    }

    @Test
    fun theAnnouncementNamesItsDiscussion() {
        val line = text("room_render.sys.discussion_created", "user" to "Bob", "name" to "Plans")
        assertEquals("Plans", DiscussionRules.named(MessageBody.System(line)))
        assertNull(DiscussionRules.named(MessageBody.System(text("room_render.sys.discussion_created", "user" to "Bob", "name" to " "))))
        assertNull(DiscussionRules.named(MessageBody.System(text("room_render.sys.command", "user" to "Bob", "name" to "x"))))
    }

    @Test
    fun aDraftThatFailsIsAskedAgainAndNoBlankNameGoes() = runBlocking<Unit> {
        // A read that failed is no write of which nothing was changed.
        assertEquals(text("mobile.invite.not_connected"), DiscussionRules.readFailure(FfiException.NotConnected()))
        assertEquals(text("create_room.parent_not_allowed"), DiscussionRules.readFailure(FfiException.Refused(Refusal.NOT_ALLOWED)))
        draft = { throw FfiException.NotSignedIn() }
        val f = form(from = null)
        assertEquals(text("mobile.error.not_signed_in"), f.state.await("failed") { it.draftError != null }.draftError)
        f.name("x")
        f.create()
        draft = { discussionDraft() }
        f.load()
        assertNull(f.ready().draftError)
        assertEquals("the person's own name stays", "x", f.state.value.name)
        f.name("  ")
        f.create()
        assertFalse(f.state.value.busy)
        assertTrue(sent.isEmpty())
        assertFalse(f.state.value.toString() + f.fields(), (f.state.value.toString() + f.fields()).contains("general"))
    }

    @Test
    fun theFieldsStayWithinTheirLimits() = runBlocking<Unit> {
        draft = { discussionDraft("n".repeat(300)) }
        val f = form()
        assertEquals(DiscussionRules.MAX_NAME, f.ready().name.length)
        f.first("w".repeat(DraftRules.MAX_SAVED + 5))
        assertEquals(DraftRules.MAX_SAVED, f.state.value.first.length)
    }

    // The navigation

    private val inRoom = NavState(selected = "S", room = room)

    private fun screen(nav: NavState): Screen = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)

    private fun back(nav: NavState): NavState = ScreenRules.normal(ScreenRules.back(nav, screen(nav))!!)

    @Test
    fun theFormOfAMessageOpensOverTheRoomAndBackReturnsToIt() {
        val form = ScreenRules.normal(ScreenRules.startDiscussion(inRoom, room, "m"))
        assertEquals(Screen.Panel("S", "A", PanelKind.START_DISCUSSION, "m"), screen(form))
        assertEquals(PanelKey(room, PanelKind.START_DISCUSSION, "m"), PanelRules.frontKey(form))
        assertEquals(setOf(PanelKey(room, PanelKind.START_DISCUSSION, "m")), PanelRules.liveKeys(form))
        assertEquals(inRoom, back(form))
        // Not over another room, a thread or a list of the room.
        assertEquals(inRoom, ScreenRules.startDiscussion(inRoom, OpenRoom("S", "B"), "m"))
        val inThread = inRoom.copy(thread = OpenThread("S", "A", "P", "P"))
        assertEquals(inThread, ScreenRules.startDiscussion(inThread, room, "m"))
        // Another message's form is another screen with a model of its own.
        assertFalse(PanelRules.liveKeys(form) == PanelRules.liveKeys(ScreenRules.startDiscussion(inRoom, room, "n")))
    }

    @Test
    fun theFormOverTheListClosesToTheList() {
        val list = ScreenRules.openPanel(ScreenRules.openDetails(inRoom, room), room, PanelKind.DISCUSSIONS)
        val form = ScreenRules.normal(ScreenRules.openPanel(list, room, PanelKind.START_DISCUSSION))
        assertEquals(Screen.Panel("S", "A", PanelKind.START_DISCUSSION), screen(form))
        assertEquals(Screen.Panel("S", "A", PanelKind.DISCUSSIONS), screen(back(form)))
        // Done: the form goes, and the discussion opens over the list.
        val done = ScreenRules.normal(ScreenRules.closePanel(form, room, PanelKind.START_DISCUSSION))
        val opening = ScreenRules.normal(ScreenRules.opening(done, OpenTarget("S", AppTarget.Room("D"), "plan", 1), over = true))
        assertEquals(Screen.Panel("S", "A", PanelKind.DISCUSSIONS), screen(back(opening)))
        // Done, started from a message: over the room.
        val ofMessage = ScreenRules.normal(ScreenRules.closePanel(ScreenRules.startDiscussion(inRoom, room, "m"), room, PanelKind.START_DISCUSSION))
        assertEquals(inRoom, ofMessage)
    }

    @Test
    fun theSavedStateKeepsTheFormWithItsMessageAndFields() {
        val fields = DiscussionFields("plan", listOf(Chosen("bob", "Bob")), "hello")
        val form = ScreenRules.startDiscussion(inRoom, room, "m")
        val saved = SavedNav.of(form, discussion = fields)
        assertEquals(fields, saved.discussion)
        assertEquals(screen(form), screen(saved.applyTo(NavState())))
        // Not once it is no longer on top.
        assertNull(SavedNav.of(inRoom, discussion = fields).discussion)
        val written = listOf(fields.toString(), saved.toString())
        for (w in written) assertFalse(w, w.contains("hello") || w.contains("plan") || w.contains("bob"))
    }
}
