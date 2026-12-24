package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** Opening what was found: a target's session, its sentences, the room screen it leads to, mentions and links. */
class TargetsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val room = FakeRoom()
    private val opened = CopyOnWriteArrayList<AppTarget>()
    private val opening = OpenTarget("S", AppTarget.User("ann"), "Ann", 1)

    @After
    fun stop() = scope.cancel()

    /** A target session over [room]; its open waits for [gate] when given (not cancellable: a late answer), or throws [refuse]. */
    private fun target(gate: CompletableDeferred<Unit>? = null, refuse: FfiException? = null): TargetSession =
        TargetSession(opening, CoroutineScope(scope.coroutineContext + SupervisorJob()), { t, observer ->
            opened += t
            gate?.let { g -> withContext(NonCancellable) { g.await() } }
            refuse?.let { throw it }
            room.observer = observer
            room.roomId = "R7"
            room
        }, {}).also { it.start() }

    @Test
    fun aTargetIsTheFacadesTarget() {
        assertEquals(RoomTarget.Room("R"), AppTarget.Room("R").ffi())
        assertEquals(RoomTarget.Name("general"), AppTarget.Name("general").ffi())
        assertEquals(RoomTarget.User("ann"), AppTarget.User("ann").ffi())
        assertEquals(RoomTarget.Users(listOf("ann", "bob")), AppTarget.Users(listOf("ann", "bob")).ffi())
    }

    @Test
    fun theRoomIdIsLearnedFromTheHandleWhichTheRoomTakesOnce() = runBlocking<Unit> {
        val t = target()
        assertEquals(TargetState.Opened("R7"), t.state.await("opened") { it is TargetState.Opened })
        assertEquals(listOf<AppTarget>(AppTarget.User("ann")), opened.toList())
        assertNull(t.take("R1"))
        val h = t.take("R7")!!
        assertSame(room, h.handle)
        assertNull(t.take("R7"))
        // Taken: ending the open leaves the handle to the room.
        t.close()
        assertFalse(room.calls.contains("detach"))
    }

    @Test
    fun aHandleNobodyTookIsDetachedAlsoOneThatArrivesAfterTheScreenWasLeft() = runBlocking<Unit> {
        val t = target()
        t.state.await("opened") { it is TargetState.Opened }
        t.close()
        assertEquals(listOf("detach"), room.calls.toList())
        val gate = CompletableDeferred<Unit>()
        val entered = CompletableDeferred<Unit>()
        val late = FakeRoom()
        val t2 = TargetSession(opening, CoroutineScope(scope.coroutineContext + SupervisorJob()), { _, _ ->
            entered.complete(Unit)
            withContext(NonCancellable) { gate.await() }
            late
        }, {}).also { it.start() }
        // Left while the call runs; its answer comes after.
        entered.await()
        t2.close()
        gate.complete(Unit)
        waitUntil("late handle detached") { late.calls.contains("detach") }
        assertEquals(TargetState.Opening, t2.state.value)
    }

    @Test
    fun eachFailureHasItsSentence() = runBlocking<Unit> {
        fun failed(e: FfiException): LocalizedText = runBlocking {
            (target(refuse = e).state.await("failed") { it is TargetState.Failed } as TargetState.Failed).why
        }
        assertEquals("mobile.find.unknown_room", failed(FfiException.UnknownRoom()).key)
        assertEquals("admin.not_allowed", failed(FfiException.Refused(Refusal.NOT_ALLOWED)).key)
        assertEquals("mobile.find.unknown_user", failed(FfiException.Refused(Refusal.OTHER)).key)
        assertEquals("errors.network", failed(FfiException.Network("down")).key)
        assertEquals("mobile.error.not_signed_in", failed(FfiException.NotSignedIn()).key)
        assertEquals("errors.rate_limited", failed(FfiException.RateLimited(null)).key)
        assertEquals("directory.open_failed", failed(FfiException.InvalidArgument("too many")).key)
        // Nothing was opened: no handle to give.
        assertFalse(room.calls.contains("detach"))
        // "No user with this name" only where a user was named; a room says it cannot be opened.
        val other = FfiException.Refused(Refusal.OTHER)
        assertEquals("mobile.find.unknown_user", TargetText.failure(other, AppTarget.Users(listOf("a", "b"))).key)
        assertEquals("directory.open_failed", TargetText.failure(other, AppTarget.Room("R")).key)
        assertEquals("directory.open_failed", TargetText.failure(other, AppTarget.Name("general")).key)
    }

    @Test
    fun aFailureThatMayPassOnASecondTryOffersRetryAfterItsWait() = runBlocking<Unit> {
        fun failed(e: FfiException): TargetState.Failed = runBlocking {
            target(refuse = e).state.await("failed") { it is TargetState.Failed } as TargetState.Failed
        }
        for (e in listOf(FfiException.Network("down"), FfiException.Timeout(), FfiException.NotConnected())) {
            val f = failed(e)
            assertTrue(e.javaClass.simpleName, f.retry && f.canRetry)
        }
        for (e in listOf(FfiException.UnknownRoom(), FfiException.Refused(Refusal.NOT_ALLOWED), FfiException.Refused(Refusal.OTHER))) {
            assertFalse(e.javaClass.simpleName, failed(e).retry)
        }
        // A rate limit: Retry takes a tap once its wait is over.
        val limited = target(refuse = FfiException.RateLimited(200u))
        val f = limited.state.await("failed") { it is TargetState.Failed } as TargetState.Failed
        assertTrue(f.retry)
        assertFalse(f.canRetry)
        limited.state.await("retry allowed") { it is TargetState.Failed && it.canRetry }
    }

    // The room's session from a target

    private fun roomSession(h: OpenedHandle) = RoomSession(
        OpenRoom("S", "R7"),
        CoroutineScope(scope.coroutineContext + SupervisorJob()),
        scope,
        { throw AssertionError("a target's room is not opened again") },
        { ZoneId.of("UTC") },
        {},
        {},
        opened = h,
    )

    @Test
    fun theRoomSessionUsesTheTargetsHandleAndSaysWhenItIsAPreview() = runBlocking<Unit> {
        val t = target()
        t.state.await("opened") { it is TargetState.Opened }
        val s = roomSession(t.take("R7")!!)
        assertTrue(s.fromTarget)
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(send = SendAvailability.NotJoined))
        s.timeline.await("timeline") { it != null }
        assertTrue(s.preview)
        room.publish(timeline(send = SendAvailability.Allowed))
        s.timeline.await("joined") { it?.header?.send == SendAvailability.Allowed }
        assertFalse(s.preview)
        s.close()
        assertEquals(1, room.calls.count { it == "detach" })
    }

    @Test
    fun aRoomSessionLeftBeforeItTookTheHandleDetachesIt() {
        val s = roomSession(OpenedHandle(io.github.sokolcloud.rustket.RoomFlows(), room))
        s.close()
        s.start { true }
        assertEquals(listOf("detach"), room.calls.toList())
    }

    @Test
    fun theRoomScreenOfATargetShowsWithoutARowUntilItCloses() {
        val list = RoomListView.of(snapshot(10u, "", section("channels", row("R1"))), emptySet())
        // A preview: not in the list, no row; shown while its session from the target is open.
        assertEquals(RoomScreenState.Shown(null), RoomScreenRules.state("R7", list, null, fromTarget = true))
        assertEquals(RoomScreenState.Shown(list.row("R1")), RoomScreenRules.state("R1", list, null, fromTarget = true))
        // Not from a target (or closed): as before.
        assertEquals(RoomScreenState.Gone, RoomScreenRules.state("R7", list, null, held = true))
    }

    // Navigation

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("S", "T"), AccountPhase.SignedIn, false)

    @Test
    fun openingIsAScreenOverTheListThatGivesWayToTheRoomAndIsNeverSaved() {
        val nav = NavState(selected = "S", opening = opening)
        assertEquals(Screen.Opening("S", opening), decide(nav))
        assertEquals(NavState(selected = "S"), ScreenRules.back(nav, Screen.Opening("S", opening)))
        // Another workspace's open is not shown here.
        assertEquals(Screen.Home("T"), decide(nav.copy(selected = "T")))
        // Opened: the room.
        assertEquals(Screen.Room("S", "R7"), decide(nav.copy(opening = null, room = OpenRoom("S", "R7"))))
        val saved = SavedNav.of(nav)
        assertNull(saved.room)
        assertEquals(NavState(selected = "S"), saved.applyTo(NavState()))
    }

    @Test
    fun aPreviewIsNotRestoredAfterAProcessDeathARoomOfTheAccountIs() {
        val room = OpenRoom("S", "R7")
        val nav = NavState(selected = "S", room = room, thread = OpenThread("S", "R7", "m1"), threadList = OpenThreadList("S", "R7"))
        val preview = SavedNav.of(nav, ThreadQuery(), preview = true)
        assertNull(preview.room)
        assertNull(preview.thread)
        assertNull(preview.threadList)
        assertEquals(Screen.Home("S"), decide(preview.applyTo(NavState())))
        val member = SavedNav.of(nav, ThreadQuery(), preview = false)
        assertEquals(room, member.room)
        assertEquals(Screen.Thread("S", "R7", "m1"), decide(member.applyTo(NavState())))
    }

    // Mentions and links

    @Test
    fun aMentionOpensItsUserOrRoomEveryoneOpensNothing() {
        assertEquals(AppTarget.User("bob"), MentionRules.target(MentionRef(MentionKind.USER, "bob")))
        // With its `#`: the facade looks for a mentioned room by its shown name too.
        assertEquals(AppTarget.Name("#general"), MentionRules.target(MentionRef(MentionKind.ROOM, "general")))
        assertNull(MentionRules.target(MentionRef(MentionKind.ALL, "all")))
        assertNull(MentionRules.target(MentionRef(MentionKind.HERE, "here")))
        // The signed-in user's own name opens nothing (never a direct room with oneself).
        assertNull(MentionRules.target(MentionRef(MentionKind.USER, "Alice"), "alice"))
        assertEquals(AppTarget.User("bob"), MentionRules.target(MentionRef(MentionKind.USER, "bob"), "alice"))
        val runs = RichRules.blocks(
            RichText(
                listOf(
                    block(
                        BlockKind.Paragraph,
                        0,
                        span("@bob", mention = MentionRef(MentionKind.USER, "bob")),
                        span(" "),
                        span("#general", mention = MentionRef(MentionKind.ROOM, "general")),
                        span("@all", mention = MentionRef(MentionKind.ALL, "all")),
                        span("@alice", mention = MentionRef(MentionKind.USER, "alice")),
                    ),
                ),
            ),
            "alice",
        ) { "T$it" }.single().runs
        assertEquals(listOf(AppTarget.User("bob"), null, AppTarget.Name("#general"), null, null), runs.map { it.target })
    }

    @Test
    fun aLinkWhoseRoomTheListLacksOpensByIdOrByAChannelsName() {
        assertEquals(AppTarget.Room("R9"), RoomRequestRules.target(RoomRequest("S", "R9", "channel/x")))
        assertEquals(AppTarget.Name("dev team"), RoomRequestRules.target(RoomRequest("S", null, "channel/dev%20team?msg=1")))
        assertEquals(AppTarget.Name("ops"), RoomRequestRules.target(RoomRequest("S", null, "/group/ops")))
        // A direct message's path and a path without a name ask nothing: "not in your list".
        assertNull(RoomRequestRules.target(RoomRequest("S", null, "direct/bob")))
        assertNull(RoomRequestRules.target(RoomRequest("S", null, "channel")))
        // Read as a mention it could mean a shown name.
        assertNull(RoomRequestRules.target(RoomRequest("S", null, "channel/%23ops")))
        assertNull(RoomRequestRules.target(RoomRequest("S", null, "group/%20%23ops")))
        assertNull(RoomRequestRules.target(RoomRequest("S", "", null)))
    }
}
