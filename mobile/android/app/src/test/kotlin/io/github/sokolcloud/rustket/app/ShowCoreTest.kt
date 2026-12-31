package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LinkTarget
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s stack of rooms and its chain that shows a message, over a real `Rustket` and the
 * REST stub, with `open_target` answered by fake handles: the room under another keeps its
 * session (Back finds it as it was), a room that leaves the stack is detached once, a room of the
 * stack comes to the front without a second open, and a quote's or a link's message is located
 * and revealed on the right handle.
 */
class ShowCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val targets = CopyOnWriteArrayList<RoomTarget>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            targets += target.ffi()
            val rid = when (target) {
                is AppTarget.Room -> target.rid
                is AppTarget.Name -> "N-${target.name}"
                else -> throw FfiException.UnknownRoom()
            }
            return room(rid).also { it.observer = observer }
        }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            room("$rid/$tmid").also { it.observer = observer }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    private suspend fun signedIn(): String {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }.also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, searchPauseMs = 20, startCalls = calls)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.infoFlow.await("the user's name") { it.username == "alice" }
        return entry.serverId
    }

    /** Waits until [rid] is the room on screen with its session open; that session. */
    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    @Test
    fun theRoomUnderAnotherKeepsItsSessionAndEachRoomLeavingTheStackIsDetachedOnce() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        // A mention in A opens B over it: A's handle stays, hidden.
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        onScreen(id, "B")
        assertFalse(room("A").calls.contains("detach"))
        assertEquals(listOf(RoomLayer(OpenRoom(id, "A"))), core.nav.value.below)
        // Back: B goes once, A is the same session as before (its place, its handle).
        core.back(Screen.Room(id, "B"))
        val again = onScreen(id, "A")
        assertSame(a, again)
        waitUntil("B detached") { room("B").calls.contains("detach") }
        assertEquals(1, room("B").calls.count { it == "detach" })
        assertFalse(room("A").calls.contains("detach"))
        // Back again: the list; A goes once.
        core.back(Screen.Room(id, "A"))
        waitUntil("A detached") { room("A").calls.contains("detach") }
        assertEquals(1, room("A").calls.count { it == "detach" })
        assertEquals(listOf<RoomTarget>(RoomTarget.Room("A"), RoomTarget.Room("B")), targets.toList())
    }

    @Test
    fun theOldestRoomsLeaveABoundedStackAndARoomOfTheStackComesToTheFront() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("R0"), "R0")
        onScreen(id, "R0")
        for (i in 1..9) {
            core.openTarget(id, AppTarget.Room("R$i"), "R$i", over = true)
            onScreen(id, "R$i")
        }
        // Ten rooms opened, eight kept: the two oldest were detached, the others not.
        waitUntil("the oldest detached") { room("R0").calls.contains("detach") && room("R1").calls.contains("detach") }
        assertTrue((2..9).none { room("R$it").calls.contains("detach") })
        // A mention of a room of the stack brings it to the front, without a second open.
        val r5 = rooms.getValue("R5")
        core.openTarget(id, AppTarget.Room("R5"), "R5", over = true)
        onScreen(id, "R5")
        assertEquals(10, targets.size)
        assertFalse(r5.calls.contains("detach"))
        assertEquals(OpenRoom(id, "R9"), core.nav.value.below.last().room)
    }

    /** A room's session and a thread's, each made with the suspension of their account. */
    @Test
    fun aMessageAskedForWhileTheAccountIsSuspendedIsShownAfterTheResume() = runBlocking<Unit> {
        val id = signedIn()
        val entry = core.accounts.value.single()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val answer: suspend (String, Long?) -> Reveal = { _, _ ->
            if (entry.account.state().phase == AccountPhase.Suspended) throw FfiException.NotConnected() else Reveal.SHOWN
        }
        for ((fake, place) in listOf(room("A") to MessagePlace(null, 5), room("A/t") to MessagePlace("t", 5))) {
            fake.revealAnswer = answer
            core.toBackground()
            entry.timed.await("suspended") { it.snapshot.phase == AccountPhase.Suspended }
            core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m", place).join()
            val s = if (place.threadId == null) a else core.threadSession.await("the thread") { it != null }!!
            s.phase.await("open") { it == RoomPhase.Open }
            fake.publish(timeline(message("m", 5), message("n", 6)))
            s.revealing.await("waits") { it }
            // Without the wait it is asked and refused now, and given up.
            withTimeoutOrNull(500) { s.revealing.first { !it } }
            core.toForeground()
            assertEquals(ScrollTarget.Row("m", newViewing = true), s.scroll.await("shown") { it != null }!!.target)
            assertTrue(core.messages.value.isEmpty())
        }
    }

    @Test
    fun aQuotesMessageIsLocatedAndRevealedOnTheRoomOnScreen() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5), message("n", 6)))
        a.view.await("view") { it.messages == 2 }
        fake.locateAnswer = { MessagePlace(null, 5) }
        fake.revealAnswer = { _, _ -> Reveal.SHOWN }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m").join()
        val request = a.scroll.await("scrolled to") { it != null }!!
        assertEquals(ScrollTarget.Row("m", newViewing = true), request.target)
        assertEquals(listOf("locate:m", "reveal:m|5"), fake.calls.filter { it.startsWith("locate:") || it.startsWith("reveal:") })
        // A quote of a message the room does not hold (another room's, deleted): its sentence.
        fake.locateAnswer = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "zzz").join()
        assertTrue(core.messages.value.any { it.text == text("mobile.show.not_found") })
        assertEquals(1, fake.calls.count { it.startsWith("reveal:") })
        assertEquals(OpenRoom(id, "A"), core.nav.value.room)
    }

    /** Catches: a reply whose thread cannot open because threads are switched off. */
    @Test
    fun aReplyIsShownInTheRoomWhileThreadsAreOff() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fun publish(threads: Boolean) = fake.publish(timeline(message("m", 5)).copy(header = header(threads = threads)))
        publish(threads = false)
        a.view.await("view") { it.messages == 1 }
        fake.locateAnswer = { MessagePlace("p", 5) }
        fake.revealAnswer = { _, _ -> Reveal.SHOWN }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m").join()
        a.scroll.await("scrolled to") { it != null }
        assertEquals(listOf("reveal:m|5"), fake.calls.filter { it.startsWith("reveal:") })
        assertNull(core.nav.value.thread)
        // Its thread alone has it; "Retry" after a failure still knows that.
        fake.revealAnswer = { _, _ -> throw FfiException.Network("down") }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "n").join()
        val retry = core.messages.await("failed") { all -> all.any { it.action != null } }.first { it.action != null }.action!!
        assertEquals(UserAction.Show(OpenRoom(id, "A"), "p", "n", 5), retry)
        fake.revealAnswer = { _, _ -> Reveal.NOT_LOADED }
        core.act(retry)
        core.messages.await("told") { all -> all.any { it.text == text("mobile.refusal.threads_off") } }
        // It was sent to the room too, and was deleted.
        fake.revealAnswer = { _, _ -> Reveal.GONE }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "n").join()
        core.messages.await("deleted") { all -> all.any { it.text == text("mobile.show.gone") } }
        publish(threads = true)
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m")
        core.nav.await("its thread") { it.thread?.tmid == "p" }
        // On screen already: the reply is shown there, whatever the header says now.
        waitUntil("shown there") { "reveal:m|5" in room("A/p").calls }
        publish(threads = false)
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m").join()
        waitUntil("shown there again") { room("A/p").calls.count { it == "reveal:m|5" } == 2 }
        assertEquals("p", core.nav.value.thread?.tmid)
    }

    @Test
    fun aLinksRoomOpensOverTheRoomOnScreenAndTheMessageIsRevealedThere() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val gate = CompletableDeferred<MessagePlace>()
        room("N-general").locateAnswer = { gate.await() }
        val job = core.showMessage(ShowRoom.Target(id, AppTarget.Name("general")), "m")
        val n = onScreen(id, "N-general")
        waitUntil("located") { "locate:m" in room("N-general").calls }
        gate.complete(MessagePlace(null, 3))
        job.join()
        n.scroll.await("scrolled to") { it != null }
        assertEquals(listOf("reveal:m|3"), room("N-general").calls.filter { it.startsWith("reveal:") })
        // Back returns to the room the link was tapped in.
        core.back(Screen.Room(id, "N-general"))
        onScreen(id, "A")
    }

    @Test
    fun aRoomPutUnderAnotherStopsItsRevealAndKeepsNoScrollForBack() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5), message("n", 6)))
        a.view.await("view") { it.messages == 2 }
        val gate = CompletableDeferred<Reveal>()
        val cancelled = CompletableDeferred<Unit>()
        fake.revealAnswer = { _, _ ->
            try {
                gate.await()
            } catch (e: CancellationException) {
                cancelled.complete(Unit)
                throw e
            }
        }
        core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m", MessagePlace(null, 5)).join()
        waitUntil("revealing") { "reveal:m|5" in fake.calls }
        // A mention in A opens B over it: A's reveal ends.
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        onScreen(id, "B")
        withTimeout(10_000) { cancelled.await() }
        gate.complete(Reveal.SHOWN)
        // Back: A as it was left, no jump to the message and no loading line.
        core.back(Screen.Room(id, "B"))
        assertSame(a, onScreen(id, "A"))
        a.revealing.await("no loading line") { !it }
        assertNull(a.scroll.value)
        assertNull(a.highlight.value)
    }

    @Test
    fun aRoomBackFromUnderAnotherStartsWhereItWasLeft() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        room("A").publish(timeline(message("m", 5), message("n", 6), epoch = 1u))
        val viewA = a.view.await("A's view") { it.messages == 2 }
        // The user scrolled up: m is the list's bottom line, 30 px scrolled.
        val key = TimelineItem.messageKey("m")
        val index = viewA.indexOfKey(key)!!
        a.listMemory(viewA.epoch).place(key, index, 30)
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        val b = onScreen(id, "B")
        room("B").publish(timeline(message("x", 7), epoch = 2u))
        val viewB = b.view.await("B's view") { it.messages == 1 }
        core.back(Screen.Room(id, "B"))
        val again = onScreen(id, "A")
        assertSame(a, again)
        // The returned screen's first frame may still be drawn with B's view (the state of the
        // flow it collected before): that frame does not replace A's place.
        again.listMemory(viewB.epoch)
        val view = again.view.value
        assertEquals(index to 30, again.listMemory(view.epoch).start(view))
        // A room opened fresh starts at its newest, as before.
        core.back(Screen.Room(id, "A"))
        core.nav.await("the list") { it.room == null }
        core.openTarget(id, AppTarget.Room("A"), "A")
        val fresh = onScreen(id, "A")
        assertTrue(fresh !== a)
        room("A").publish(timeline(message("m", 5), message("n", 6), epoch = 3u))
        val freshView = fresh.view.await("fresh view") { it.epoch == 3uL }
        assertEquals(0 to 0, fresh.listMemory(freshView.epoch).start(freshView))
    }

    @Test
    fun aSignOutWithRoomsOnTheStackSaysSoOnce() = runBlocking<Unit> {
        val id = signedIn()
        for ((i, rid) in listOf("A", "B", "C").withIndex()) {
            core.openTarget(id, AppTarget.Room(rid), rid, over = i > 0)
            onScreen(id, rid)
        }
        // The facade closes every handle, the room on screen first, the next one once it shows.
        room("C").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("B back") { it.room == OpenRoom(id, "B") }
        room("B").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("A back") { it.room == OpenRoom(id, "A") }
        room("A").observer!!.onClosed(RoomClosedReason.SIGNED_OUT)
        core.nav.await("the list") { it.room == null }
        assertEquals(1, core.messages.value.count { it.text == text("mobile.room.closed_signed_out") })
    }

    @Test
    fun aPreviewUnderAnotherRoomIsNotSaved() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("P"), "P")
        val p = onScreen(id, "P")
        room("P").publish(timeline(message("m", 5), send = SendAvailability.NotJoined))
        p.view.await("preview") { it.snapshot?.header?.send == SendAvailability.NotJoined }
        core.openTarget(id, AppTarget.Room("B"), "B", over = true)
        onScreen(id, "B")
        assertEquals(listOf(RoomLayer(OpenRoom(id, "P"))), core.nav.value.below)
        val saved = core.savedNav()
        assertEquals(OpenRoom(id, "B"), saved.room)
        assertEquals(emptyList<OpenRoom>(), saved.below)
    }

    @Test
    fun leavingTheRoomWhileItsMessageIsLocatedEndsTheChain() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val fake = room("A")
        val gate = CompletableDeferred<MessagePlace>()
        val cancelled = CompletableDeferred<Unit>()
        fake.locateAnswer = {
            try {
                gate.await()
            } catch (e: CancellationException) {
                cancelled.complete(Unit)
                throw e
            }
        }
        val job = core.showMessage(ShowRoom.Id(OpenRoom(id, "A")), "m")
        waitUntil("locating") { "locate:m" in fake.calls }
        core.back(Screen.Room(id, "A"))
        withTimeout(10_000) { cancelled.await() }
        gate.complete(MessagePlace(null, 5))
        job.join()
        assertTrue(fake.calls.none { it.startsWith("reveal:") })
        assertNull(core.nav.value.room)
    }

    @Test
    fun aQuoteOfAnotherRoomsMessageOpensThatRoomAndShowsItThere() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5)))
        a.view.await("view") { it.messages == 1 }
        // The facade says where the quoted message lives: room B.
        val gate = CompletableDeferred<LinkTarget?>()
        fake.quoteTargetAnswer = { _, _ -> gate.await() }
        room("B").locateAnswer = { MessagePlace(null, 7) }
        val job = core.showQuote(a, "m", "q")
        waitUntil("asked the row's handle") { "quote target:m|q" in fake.calls }
        gate.complete(LinkTarget(RoomTarget.Room("B"), "q"))
        val b = onScreen(id, "B")
        job.join()
        b.scroll.await("scrolled to") { it != null }
        waitUntil("revealed") { "reveal:q|7" in room("B").calls }
        assertEquals(listOf("locate:q", "reveal:q|7"), room("B").calls.filter { it.startsWith("locate:") || it.startsWith("reveal:") })
        // Over A: Back returns there; A was never asked to locate the quote.
        assertEquals(listOf(RoomLayer(OpenRoom(id, "A"))), core.nav.value.below)
        assertTrue(fake.calls.none { it.startsWith("locate:") })
    }

    @Test
    fun aQuoteWithoutATargetIsLookedForInItsRoomWithItsOwnSentence() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        val fake = room("A")
        fake.publish(timeline(message("m", 5), message("q", 4)))
        a.view.await("view") { it.messages == 2 }
        fake.locateAnswer = { MessagePlace(null, 4) }
        core.showQuote(a, "m", "q").join()
        a.scroll.await("scrolled to") { it != null }
        waitUntil("revealed") { "reveal:q|4" in fake.calls }
        assertEquals(listOf("quote target:m|q", "locate:q", "reveal:q|4"), fake.calls.filter { it.startsWith("quote target:") || it.startsWith("locate:") || it.startsWith("reveal:") })
        // Not found here: the quote's own sentence (the target's case says the link's).
        fake.locateAnswer = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        core.showQuote(a, "m", "z").join()
        assertTrue(core.messages.value.any { it.text == text("mobile.show.quote_not_found") })
        assertEquals(OpenRoom(id, "A"), core.nav.value.room)
    }

    @Test
    fun aRoomLinksMessageIsShownOnceItsRoomIsOpen() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val gate = CompletableDeferred<MessagePlace>()
        room("B").locateAnswer = { gate.await() }
        // A rocketchat://room link whose room the list lacks, naming message x.
        core.openLinkTarget(id, AppTarget.Room("B"), "x")
        val b = onScreen(id, "B")
        // A link replaces what was over the list.
        assertTrue(core.nav.value.below.isEmpty())
        waitUntil("located") { "locate:x" in room("B").calls }
        gate.complete(MessagePlace(null, 9))
        b.scroll.await("scrolled to") { it != null }
        waitUntil("revealed") { "reveal:x|9" in room("B").calls }
        assertEquals(listOf("reveal:x|9"), room("B").calls.filter { it.startsWith("reveal:") })
        // Without a message: the room only.
        core.openLinkTarget(id, AppTarget.Room("C"), null)
        onScreen(id, "C")
        assertTrue(room("C").calls.none { it.startsWith("locate:") || it.startsWith("reveal:") })
    }
}
