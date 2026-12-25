package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LinkTarget
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Showing a message where it lives: a screen's `reveal` request (its states, which answer
 * belongs to which request, the scroll once and the mark), the chain that finds where a message
 * lives, a tap on a link, a quote's tap, and "Load older messages" after a page that showed
 * nothing.
 */
class ShowTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun opened(): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            {
                room.observer = it
                room
            },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        return s
    }

    // The screen's request

    @Test
    fun aShownMessageIsScrolledToOnceAndMarkedUntilTheMarkEnds() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1), message("b", 2), more = true))
        s.view.await("view") { it.messages == 2 }
        val gate = CompletableDeferred<Reveal>()
        room.revealAnswer = { _, _ -> gate.await() }
        s.show("a", 1)
        // While it runs: the loading line, nothing scrolled to or marked yet.
        s.revealing.await("revealing") { it }
        waitUntil("asked") { "reveal:a|1" in room.calls }
        assertNull(s.scroll.value)
        assertNull(s.highlight.value)
        gate.complete(Reveal.SHOWN)
        val request = s.scroll.await("asked to scroll") { it != null }!!
        assertEquals(ScrollTarget.Row("a", newViewing = true), request.target)
        s.revealing.await("done") { !it }
        // The screen went there: marked, announced once; a second report of the same request
        // (a rotation meanwhile) neither scrolls nor marks again.
        s.scrolled(request)
        assertNull(s.scroll.value)
        assertEquals("a", s.highlight.value)
        assertTrue(s.takeAnnouncement("a"))
        assertFalse("announced once", s.takeAnnouncement("a"))
        s.scrolled(request)
        assertFalse(s.takeAnnouncement("a"))
        assertTrue(posted.isEmpty())
        // The mark ends by itself.
        s.highlight.await("the mark ends") { it == null }
    }

    @Test
    fun notLoadedAndGoneSayWhyAndScrollNowhere() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1)))
        room.revealAnswer = { _, _ -> Reveal.NOT_LOADED }
        s.show("x", null)
        waitUntil("told") { posted.size == 1 }
        assertEquals(text("room_timeline.jump_not_loaded"), posted.single())
        assertEquals("reveal:x|-", room.calls.single { it.startsWith("reveal:") })
        room.revealAnswer = { _, _ -> Reveal.GONE }
        s.show("y", 5)
        waitUntil("told again") { posted.size == 2 }
        assertEquals(text("mobile.show.gone"), posted[1])
        s.revealing.await("done") { !it }
        assertNull(s.scroll.value)
        assertNull(s.highlight.value)
        posted.forEach(::assertResolvable)
    }

    @Test
    fun aCancelledSeekIsSilentAndAnotherErrorSaysItsSentence() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1)))
        for (quiet in listOf(FfiException.Cancelled(), FfiException.UnknownRoom(), FfiException.NotConnected())) {
            room.revealAnswer = { _, _ -> throw quiet }
            val before = room.calls.size
            s.show("a", 1)
            waitUntil("asked") { room.calls.size > before }
            s.revealing.await("done") { !it }
        }
        assertTrue("silent", posted.isEmpty())
        room.revealAnswer = { _, _ -> throw FfiException.Network("down") }
        s.show("a", 1)
        waitUntil("told") { posted.isNotEmpty() }
        assertEquals(ErrorText.room(ErrorInfo(ErrorKind.Network, null)), posted.single())
        assertNull(s.scroll.value)
    }

    /** An account that is suspended until [over]. */
    private class Paused : Suspension {
        val over = CompletableDeferred<Unit>()
        val waited = CompletableDeferred<Unit>()

        override fun lasts() = !over.isCompleted

        override suspend fun ended() {
            waited.complete(Unit)
            over.await()
        }
    }

    private fun paused(suspension: Suspension, clock: () -> Long = { System.nanoTime() / 1_000_000 }): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            {
                room.observer = it
                room
            },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            clock = clock,
            suspension = suspension,
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        room.publish(timeline(message("a", 1)))
        return s
    }

    private fun reveals() = room.calls.count { it.startsWith("reveal:") }

    @Test
    fun aMessageAskedForDuringASuspensionIsShownAfterIt() = runBlocking<Unit> {
        val paused = Paused()
        val s = paused(paused)
        room.revealAnswer = { _, _ -> if (paused.lasts()) throw FfiException.NotConnected() else Reveal.SHOWN }
        s.show("a", 1)
        withTimeout(20_000) { paused.waited.await() }
        assertTrue(s.revealing.value)
        assertNull(s.scroll.value)
        paused.over.complete(Unit)
        assertEquals(ScrollTarget.Row("a", newViewing = true), s.scroll.await("shown") { it != null }!!.target)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aRevealThatASuspensionCutsIsAskedAgain() = runBlocking<Unit> {
        // The core knows of the suspension before the app; it is over when the app looks.
        val s = paused(Suspension.NONE)
        room.revealAnswer = { _, _ -> if (reveals() == 1) throw FfiException.NotConnected() else Reveal.SHOWN }
        s.show("a", 1)
        s.scroll.await("shown") { it != null }
        assertEquals(2, reveals())
    }

    @Test
    fun aRevealThatWaitsIsDroppedWhenThePersonGoesElsewhere() = runBlocking<Unit> {
        for (leave in listOf<(RoomSession) -> Unit>({ it.hidden() }, { it.close() })) {
            val paused = Paused()
            val s = paused(paused)
            s.show("a", 1)
            withTimeout(20_000) { paused.waited.await() }
            leave(s)
            paused.over.complete(Unit)
            s.revealing.await("dropped") { !it }
            assertEquals(0, reveals())
            assertNull(s.scroll.value)
        }
    }

    @Test
    fun aSuspensionThatLastsIsWaitedForOnlySoLong() = runBlocking<Unit> {
        // Nearly all of the time has gone when the wait begins.
        var now = 0L
        val paused = object : Suspension {
            override fun lasts() = true

            override suspend fun ended() {
                now += ShowRules.SUSPENDED_WAIT_MS
            }
        }
        val s = paused(paused) { now }
        room.revealAnswer = { _, _ -> throw FfiException.NotConnected() }
        s.show("a", 1)
        waitUntil("asked") { reveals() > 0 }
        s.revealing.await("given up") { !it }
        assertEquals(1, reveals())
        assertTrue("silent", posted.isEmpty())
    }

    @Test
    fun aNewerRequestReplacesTheRunningOneWhoseLateAnswerIsIgnored() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1), message("b", 2)))
        val first = CompletableDeferred<Reveal>()
        val firstCancelled = CompletableDeferred<Unit>()
        room.revealAnswer = { id, _ ->
            if (id == "a") {
                // As the facade may: the answer comes although the caller stopped waiting.
                try {
                    withContext(NonCancellable) { first.await() }
                } finally {
                    firstCancelled.complete(Unit)
                }
            } else {
                Reveal.SHOWN
            }
        }
        s.show("a", 1)
        waitUntil("first asked") { "reveal:a|1" in room.calls }
        s.show("b", 2)
        val request = s.scroll.await("the newer one") { it != null }!!
        assertEquals(ScrollTarget.Row("b", newViewing = true), request.target)
        s.scrolled(request)
        // The older one answers late: nothing of it shows.
        first.complete(Reveal.SHOWN)
        firstCancelled.await()
        s.revealing.await("done") { !it }
        assertNull("no second scroll", s.scroll.value)
        assertEquals("b", s.highlight.value)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun theSessionsEndCancelsTheSeekAndNothingFollows() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1)))
        val asked = CompletableDeferred<Unit>()
        val ended = CompletableDeferred<Unit>()
        room.revealAnswer = { _, _ ->
            asked.complete(Unit)
            try {
                CompletableDeferred<Reveal>().await()
            } finally {
                ended.complete(Unit)
            }
        }
        s.show("a", 1)
        asked.await()
        s.close()
        ended.await()
        s.show("a", 1)
        assertEquals(1, room.calls.count { it.startsWith("reveal:") })
        assertNull(s.scroll.value)
    }

    @Test
    fun eachRevealOutcomeHasItsStep() {
        assertEquals(ShowStep.Scroll, ShowRules.after(ShowRules.Outcome.Answer(Reveal.SHOWN)))
        assertEquals(ShowStep.Tell(text("room_timeline.jump_not_loaded")), ShowRules.after(ShowRules.Outcome.Answer(Reveal.NOT_LOADED)))
        assertEquals(ShowStep.Tell(text("mobile.show.gone")), ShowRules.after(ShowRules.Outcome.Answer(Reveal.GONE)))
        for (kind in listOf(ErrorKind.Cancelled, ErrorKind.UnknownRoom, ErrorKind.NotConnected)) {
            assertEquals(ShowStep.Quiet, ShowRules.after(ShowRules.Outcome.Failed(ErrorInfo(kind, null))))
        }
        // The network's, a time-out's and the server's failures offer Retry; others do not.
        for (kind in listOf(ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server)) {
            val error = ErrorInfo(kind, null)
            assertEquals(ShowStep.Tell(ErrorText.room(error), retry = true), ShowRules.after(ShowRules.Outcome.Failed(error)))
        }
        val limited = ErrorInfo(ErrorKind.RateLimited(null), null)
        assertEquals(ShowStep.Tell(ErrorText.room(limited)), ShowRules.after(ShowRules.Outcome.Failed(limited)))
    }

    @Test
    fun aRevealTheNetworkFailedOffersTheSameRevealAgain() = runBlocking<Unit> {
        val actions = CopyOnWriteArrayList<Triple<LocalizedText, UserAction, LocalizedText>>()
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            {
                room.observer = it
                room
            },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            postAction = { t, action, label -> actions += Triple(t, action, label) },
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("a", 1)))
        s.view.await("view") { it.messages == 1 }
        room.revealAnswer = { _, _ -> throw FfiException.Network("down") }
        s.show("a", 4)
        waitUntil("told") { actions.isNotEmpty() }
        val (sentence, action, label) = actions.single()
        assertEquals(ErrorText.room(ErrorInfo(ErrorKind.Network, null)), sentence)
        assertEquals(UserAction.Show(OpenRoom("S", "R"), null, "a", 4), action)
        assertEquals(text("room_panel.retry"), label)
        assertResolvable(label)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aShownRowKeepsWhatPrecedesItInView() {
        // A quarter of the list above the row.
        assertEquals(250, RevealPlace.gapAbove(1000, 100))
        assertEquals(250, RevealPlace.gapAbove(1000, 750))
        // A taller row: as much as lets it fit, none when it does not fit at all.
        assertEquals(200, RevealPlace.gapAbove(1000, 800))
        assertEquals(0, RevealPlace.gapAbove(1000, 1000))
        assertEquals(0, RevealPlace.gapAbove(1000, 1500))
    }

    @Test
    fun aTallRowShowsItsStartAndTheDividerCountsInTheGap() {
        // An ordinary row: a quarter of the list above it, with or without the divider in it.
        assertEquals(250, RevealPlace.rowTop(1000, 100, 0))
        assertEquals(250, RevealPlace.rowTop(1000, 100, 40))
        // A tall row under the divider: the gap shrinks so that the whole row shows (it used to be
        // measured on the divider: a quarter above the divider, the row's end cut).
        assertEquals(100, RevealPlace.rowTop(1000, 900, 40))
        assertEquals(0, RevealPlace.rowTop(1000, 1000, 40))
        // Taller than the list: its start at the list's top, never its end at the bottom.
        assertEquals(0, RevealPlace.rowTop(1000, 2500, 40))
        // A short list: the divider whole above the row when the row still fits under it.
        assertEquals(48, RevealPlace.rowTop(160, 60, 48))
        assertEquals(20, RevealPlace.rowTop(160, 140, 48))
        // The scroll: a row whose top is 1500 px above the list's top (laid out from the bottom,
        // its end at the bottom) moves down by as much; one below its place moves up.
        assertEquals(1500, RevealPlace.scroll(1000, -1500, 2500, 0))
        assertEquals(-650, RevealPlace.scroll(1000, 900, 100, 0))
        assertEquals(0, RevealPlace.scroll(1000, 250, 100, 30))
    }

    // The chain

    private class Steps(var here: OpenRoom?) : ShowSteps {
        val calls = CopyOnWriteArrayList<String>()
        val posted = CopyOnWriteArrayList<LocalizedText>()
        var opens: suspend (String, AppTarget) -> OpenRoom? = { s, t -> (t as? AppTarget.Room)?.let { OpenRoom(s, it.rid) } }
        var places: suspend (OpenRoom, String) -> MessagePlace = { _, _ -> MessagePlace(null, 7) }

        override fun onScreen(): OpenRoom? = here

        override suspend fun open(serverId: String, target: AppTarget, title: String): OpenRoom? {
            calls += "open:$target"
            return opens(serverId, target).also { here = it ?: here }
        }

        override suspend fun locate(room: OpenRoom, messageId: String): MessagePlace {
            calls += "locate:${room.rid}|$messageId"
            return places(room, messageId)
        }

        override suspend fun reveal(room: OpenRoom, threadId: String?, messageId: String, tsMs: Long?) {
            calls += "reveal:${room.rid}|${threadId ?: "-"}|$messageId|${tsMs ?: "-"}"
        }

        override fun post(text: LocalizedText) {
            posted += text
        }
    }

    private val a = OpenRoom("S", "A")

    @Test
    fun aMessageOfTheRoomOnScreenIsLocatedThenRevealedThereWithoutAnotherScreen() = runBlocking<Unit> {
        // A quote's tap: the room on screen, its thread not known.
        val steps = Steps(a)
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        assertEquals(listOf("locate:A|m", "reveal:A|-|m|7"), steps.calls.toList())
        // A link whose target is the room on screen opens no second room screen.
        steps.calls.clear()
        ShowChain(steps) {}.run(ShowRoom.Target("S", AppTarget.Room("A")), "m")
        assertEquals(listOf("locate:A|m", "reveal:A|-|m|7"), steps.calls.toList())
    }

    @Test
    fun aKnownPlaceNeedsNoLocateAndAThreadsMessageIsRevealedInItsThread() = runBlocking<Unit> {
        val steps = Steps(a)
        // A search hit: thread and time known.
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m", MessagePlace("T", 9))
        assertEquals(listOf("reveal:A|T|m|9"), steps.calls.toList())
        steps.calls.clear()
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m", MessagePlace(null, 9))
        assertEquals(listOf("reveal:A|-|m|9"), steps.calls.toList())
        // Located in a thread.
        steps.calls.clear()
        steps.places = { _, _ -> MessagePlace("T", 3) }
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        assertEquals(listOf("locate:A|m", "reveal:A|T|m|3"), steps.calls.toList())
    }

    @Test
    fun anotherRoomIsOpenedFirstThenLocatedInIt() = runBlocking<Unit> {
        val steps = Steps(a)
        steps.opens = { s, _ -> OpenRoom(s, "B") }
        ShowChain(steps) {}.run(ShowRoom.Target("S", AppTarget.Name("general")), "m")
        assertEquals(listOf("open:${AppTarget.Name("general")}", "locate:B|m", "reveal:B|-|m|7"), steps.calls.toList())
        // A room by id that is not on screen.
        steps.calls.clear()
        steps.here = a
        steps.opens = { s, t -> OpenRoom(s, (t as AppTarget.Room).rid) }
        ShowChain(steps) {}.run(ShowRoom.Id(OpenRoom("S", "C")), "m", MessagePlace(null, 1))
        assertEquals(listOf("open:${AppTarget.Room("C")}", "reveal:C|-|m|1"), steps.calls.toList())
    }

    @Test
    fun eachStepsFailureEndsTheChainWhereTheUserIs() = runBlocking<Unit> {
        // The room could not be opened: its "Opening…" screen says why; nothing more.
        val steps = Steps(a)
        steps.opens = { _, _ -> null }
        ShowChain(steps) {}.run(ShowRoom.Target("S", AppTarget.Name("gone")), "m")
        assertEquals(listOf("open:${AppTarget.Name("gone")}"), steps.calls.toList())
        assertTrue(steps.posted.isEmpty())
        // MessageGone: its sentence, the user stays in the room.
        steps.calls.clear()
        steps.places = { _, _ -> throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        assertEquals(listOf("locate:A|m"), steps.calls.toList())
        assertEquals(listOf(text("mobile.show.not_found")), steps.posted.toList())
        assertResolvable(steps.posted.single())
        // A quote's message (maybe another room's): a sentence that claims no deletion.
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m", quote = true)
        assertEquals(text("mobile.show.quote_not_found"), steps.posted.last())
        assertResolvable(steps.posted.last())
        // Another error: the room's sentence; the room left or ended: nothing.
        steps.places = { _, _ -> throw FfiException.RateLimited(null) }
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        assertEquals(ErrorText.room(ErrorInfo(ErrorKind.RateLimited(null), null)), steps.posted.last())
        val before = steps.posted.size
        for (quiet in listOf(FfiException.UnknownRoom(), FfiException.Cancelled())) {
            steps.places = { _, _ -> throw quiet }
            ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        }
        assertEquals(before, steps.posted.size)
        // The user went elsewhere while it was located: no reveal.
        steps.calls.clear()
        steps.places = { _, _ ->
            steps.here = null
            MessagePlace(null, 1)
        }
        ShowChain(steps) {}.run(ShowRoom.Id(a), "m")
        assertEquals(listOf("locate:A|m"), steps.calls.toList())
    }

    // A tap on a link

    @Test
    fun aLinkToAMessageRunsTheChainAndAnyOtherGoesToTheBrowser() = runBlocking<Unit> {
        val shown = CopyOnWriteArrayList<String>()
        val browsed = AtomicInteger()
        val asked = CopyOnWriteArrayList<String>()
        val taps = LinkTaps(
            scope,
            target = { _, url ->
                asked += url
                if (url.contains("msg=")) LinkTarget(RoomTarget.Room("A"), "m1") else null
            },
            show = { serverId, t -> shown += "$serverId|${t.target}|${t.messageId}" },
            log = {},
        )
        taps.tap("S", "https://chat.example.com/channel/a?msg=m1") { browsed.incrementAndGet() }!!.join()
        assertEquals(listOf("S|${RoomTarget.Room("A")}|m1"), shown.toList())
        assertEquals(0, browsed.get())
        taps.tap("S", "https://example.com/page") { browsed.incrementAndGet() }!!.join()
        assertEquals(1, browsed.get())
        assertEquals(1, shown.size)
        // A link the app does not open asks nothing.
        assertNull(taps.tap("S", "javascript:alert(1)") { browsed.incrementAndGet() })
        assertEquals(2, asked.size)
        assertEquals(RoomTarget.Room("A").app(), AppTarget.Room("A"))
        assertEquals(RoomTarget.Name("n").app(), AppTarget.Name("n"))
    }

    @Test
    fun aSecondTapOnTheSameLinkWhileItIsAnsweredStartsNothing() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val asked = AtomicInteger()
        val shown = AtomicInteger()
        val taps = LinkTaps(
            scope,
            target = { _, _ ->
                asked.incrementAndGet()
                LinkTarget(RoomTarget.Room("A"), "m1")
            },
            // The chain runs (the room opens, locate) until the gate opens.
            show = { _, _ ->
                gate.await()
                shown.incrementAndGet()
            },
            log = {},
        )
        val url = "https://chat.example.com/channel/a?msg=m1"
        val first = taps.tap("S", url) {}
        assertNotNull(first)
        waitUntil("asked") { asked.get() == 1 }
        assertNull("the same link again", taps.tap("S", url) {})
        gate.complete(Unit)
        first!!.join()
        assertEquals(1, asked.get())
        assertEquals(1, shown.get())
        // Done: a new tap works again.
        taps.tap("S", url) {}!!.join()
        assertEquals(2, shown.get())
    }

    @Test
    fun aFailedTargetGoesToTheBrowserAsBefore() = runBlocking<Unit> {
        val browsed = AtomicInteger()
        val taps = LinkTaps(scope, target = { _, _ -> throw FfiException.NotSignedIn() }, show = { _, _ -> error("no chain") }, log = {})
        taps.tap("S", "https://chat.example.com/channel/a?msg=m1") { browsed.incrementAndGet() }!!.join()
        assertEquals(1, browsed.get())
    }

    // Older messages after a page that showed nothing

    @Test
    fun aTrueThatMovedNothingOffersLoadOlderMessagesAtThatPlace() {
        val before = timeline(message("a", 1), more = true)
        assertEquals("1:a", LoadMoreRules.stalled(before, timeline(message("a", 1), more = true)))
        assertNull("a page came", LoadMoreRules.stalled(before, timeline(message("0", 0), message("a", 1), more = true)))
        assertNull("the start", LoadMoreRules.stalled(before, timeline(message("a", 1))))
        assertNull("a new timeline", LoadMoreRules.stalled(before, timeline(message("a", 1), more = true, epoch = 2u)))
        // No row at all: a room whose newest messages are all hidden.
        val empty = timeline(more = true)
        val stalled = LoadMoreRules.stalled(empty, empty)
        assertNotNull(stalled)
        assertTrue(LoadMoreRules.offer(empty, stalled))
        assertFalse("loading", LoadMoreRules.offer(timeline(more = true, loading = true, loaded = true), stalled))
        assertFalse("failed", LoadMoreRules.offer(timeline(more = true, error = ErrorInfo(ErrorKind.Network, null)), stalled))
        assertFalse("elsewhere", LoadMoreRules.offer(timeline(message("z", 1), more = true), stalled))
        assertFalse("nothing stalled", LoadMoreRules.offer(empty, null))
        // Up on the oldest message: asks while older ones remain, goes on to a button or at the start.
        assertTrue(LoadMoreRules.upAsks(empty, null))
        assertTrue("loading", LoadMoreRules.upAsks(timeline(more = true, loading = true, loaded = true), stalled))
        assertFalse("offered", LoadMoreRules.upAsks(empty, stalled))
        assertFalse("failed", LoadMoreRules.upAsks(timeline(more = true, error = ErrorInfo(ErrorKind.Network, null)), null))
        assertFalse("the start", LoadMoreRules.upAsks(timeline(more = false), null))
        assertFalse(LoadMoreRules.upAsks(null, null))
    }

    @Test
    fun theSessionOffersTheRowAfterSuchAnAnswerAndItsTapAsksAgain() = runBlocking<Unit> {
        val s = opened()
        val page = timeline(message("a", 1), more = true)
        room.publish(page)
        s.timeline.await("in") { it == page }
        // The facade answers true with nothing new shown.
        s.pageIfNeeded(true, page)
        waitUntil("asked") { room.calls.count { it == "older" } == 1 }
        s.stalled.await("offered") { it != null }
        assertTrue(LoadMoreRules.offer(page, s.stalled.value))
        // The automatic trigger asks only once per oldest row; the row's tap asks again, and a page
        // that moves the oldest row ends the offer. One call at a time, as the facade answers `true`:
        // of two at once the later one finds the row moved already, which offers it anew.
        s.pageIfNeeded(true, page)
        room.older = { room.publish(timeline(message("0", 0), message("a", 1), more = true)) }
        s.loadOlder()
        s.stalled.await("no longer") { it == null }
        assertEquals(2, room.calls.count { it == "older" })
    }

    @Test
    fun theJumpGoesOnAfterATrueAtOnceAndEndsByHasMoreBefore() = runBlocking<Unit> {
        val s = opened()
        val pages = AtomicInteger()
        // Each page shows nothing; the third reaches the start.
        room.older = {
            if (pages.incrementAndGet() == 3) {
                room.publish(timeline(message("a", 1), reading = RoomReading.OLDER_MESSAGES, more = false))
            }
        }
        room.publish(timeline(message("a", 1), reading = RoomReading.OLDER_MESSAGES, more = true))
        s.timeline.await("in") { it != null }
        s.jumpToFirstUnread()
        // Without waiting for the list to move after each `true` (no page shows anything).
        val request = s.scroll.await("at the end") { it != null }!!
        assertEquals(ScrollTarget.Oldest, request.target)
        assertEquals(3, room.calls.count { it == "older" })
    }
}
