package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.BlockIgnore
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.Blocking
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.IgnoreAction
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MuteAction
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RoleAction
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s reports over a real `Rustket` and the REST stub, with the rooms and threads on fake
 * handles: a message's report on the handle of the timeline it was shown in (a thread's row on the
 * thread's, a room's row on the room's), `UnknownRoom` for a room no longer open, a user's on the
 * account; the card's "Report user"; the sheet closed (its text dropped) by a change of the
 * navigation, a sign-out and the account's removal; the direct message details' partner card
 * offering only blocking, run on that room's handle; a block from another room's card, run by the
 * account.
 */
class ReportsCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    /** Every `report_user`: "<user id>|<description>". */
    private val userReports = CopyOnWriteArrayList<String>()
    /** Every `block_person`: "<user id>|<user name>|<room>|<block>". */
    private val blocks = CopyOnWriteArrayList<String>()
    @Volatile private var cardAnswer: suspend (UserRef, String?) -> UserCard = { _, _ -> userCard() }
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            room("$rid/$tmid").also { it.observer = observer }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun userCard(account: Account, who: UserRef, rid: String?): UserCard = cardAnswer(who, rid)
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
        core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = {},
            searchPauseMs = 20,
            messageSearchPauseMs = 20,
            startCalls = calls,
            reportUser = { _, userId, description -> userReports += "$userId|$description" },
            blockPerson = { _, userId, username, rid, on ->
                blocks += "$userId|$username|$rid|$on"
                BlockOutcome(BlockIgnore.IGNORED, null)
            },
            reportMax = { 2000 },
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        return entry.serverId
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    private fun report(): ReportModel = core.accounts.value.single().report

    /** Opens the sheet for [target], types and sends; returns the state once the call ended. */
    private suspend fun send(id: String, target: ReportTarget): ReportState {
        core.openReport(id, target)
        val m = report()
        assertEquals(target, m.state.value.target)
        assertTrue(m.type("spam"))
        m.send()
        return m.state.await("ended") { !it.busy }
    }

    private fun reports(rid: String) = room(rid).calls.filter { it.startsWith("report") }

    @Test
    fun aMessagesReportRunsOnTheHandleOfTheTimelineItWasShownIn() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val thread = OpenThread(id, "A", "t1")
        core.openThread(key, "t1")
        val t = core.threadSession.await("the thread") { it?.thread == thread }!!
        t.phase.await("open") { it == RoomPhase.Open }

        // A thread's row: on the thread's handle, nothing on the room's.
        val sent = send(id, ReportTarget.Message(key, thread, "r1"))
        assertFalse(sent.open)
        assertEquals(listOf("report:r1"), reports("A/t1"))
        assertEquals(emptyList<String>(), reports("A"))
        core.messages.await("the notice") { m -> m.any { it.text == text("room_timeline.reported") } }
        // Its author: the same handle.
        send(id, ReportTarget.Author(key, thread, "r2", "bob"))
        assertEquals(listOf("report:r1", "report author:r2"), reports("A/t1"))
        assertEquals(emptyList<String>(), reports("A"))
        // A room's row (the room under its thread): on the room's handle.
        send(id, ReportTarget.Message(key, null, "m1"))
        send(id, ReportTarget.Author(key, null, "m2", "bob"))
        assertEquals(listOf("report:m1", "report author:m2"), reports("A"))
        assertEquals(listOf("report:r1", "report author:r2"), reports("A/t1"))
        // A thread of the room that is not the one open: not on any handle.
        val other = send(id, ReportTarget.Message(key, OpenThread(id, "A", "t2"), "r9"))
        assertTrue(other.open)
        assertEquals(text("mobile.report.failed_why", "failed" to text("room_timeline.report_failed"), "why" to text("mobile.room.closed_gone")), other.said!!.text)
        assertEquals(2, reports("A/t1").size)
        report().dismiss()
        // A room that is not open: `UnknownRoom`, said in the sheet, the text kept.
        val gone = send(id, ReportTarget.Author(OpenRoom(id, "Z"), null, "z1", "bob"))
        assertTrue(gone.open)
        assertEquals("spam", gone.text)
        assertEquals(text("mobile.report.failed_why", "failed" to text("moderation.report_user_failed"), "why" to text("mobile.room.closed_gone")), gone.said!!.text)
        assertFalse(rooms.containsKey("Z"))
        assertTrue(userReports.isEmpty())
    }

    @Test
    fun theCardsReportUserClosesTheCardAndReportsItsUserOnTheAccount() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        // One's own card: nothing opens, the card stays.
        cardAnswer = { _, _ -> userCard(userId = "u-me", username = "alice", isMe = true) }
        core.openCard(id, UserRef.Id("u-me"), "A")
        val own = core.card.await("own card") { it != null }!!
        own.state.await("shown") { it.card != null }
        core.reportFromCard(own)
        assertSame(own, core.card.value)
        assertFalse(report().state.value.open)

        cardAnswer = { _, _ -> userCard(userId = "u-2", username = "bob", name = "Bob") }
        core.openCard(id, UserRef.Id("u-2"), "A")
        val card = core.card.await("the card") { it != null && it !== own }!!
        card.state.await("shown") { it.card != null }
        core.reportFromCard(card)
        assertNull(core.card.value)
        assertEquals(ReportTarget.User("u-2", "bob"), report().state.value.target)
        assertTrue(report().type("spam"))
        report().send()
        report().state.await("sent") { !it.open }
        assertEquals(listOf("u-2|spam"), userReports.toList())
        core.messages.await("the notice") { m -> m.any { it.text == text("moderation.user_reported") } }
        assertTrue(rooms.values.none { r -> r.calls.any { it.startsWith("report") } })
    }

    @Test
    fun theSheetClosesWithItsTextOnANavigationChangeASignOutAndTheAccountsRemoval() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        val m = report()
        // The navigation stays: the sheet stays.
        core.openReport(id, ReportTarget.Message(key, null, "m1"))
        m.type("spam")
        core.closeCard()
        assertTrue(m.state.value.open)
        // The details open over the room: the sheet closes, its text goes.
        core.openDetails(key)
        m.state.await("closed by the navigation") { !it.open }
        assertEquals("", m.state.value.text)

        // Back to the room list (as the room list's search, where a card can be opened).
        while (core.nav.value.room != null) core.back(screen())
        assertEquals(Screen.Home(id), screen())
        // A sign-out (the navigation does not change on it here).
        core.openReport(id, ReportTarget.User("u-2", "Bob"))
        m.type("spam")
        val entry = core.accounts.value.single()
        val nav = core.nav.value
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        m.state.await("closed by the sign-out") { !it.open }
        assertEquals(nav, core.nav.value)
        assertEquals("", m.state.value.text)
        assertNull(m.state.value.target)
        assertTrue(userReports.isEmpty())

        // The account's removal.
        core.openReport(id, ReportTarget.User("u-2", "Bob"))
        m.type("spam")
        assertTrue(m.state.value.open)
        core.removeServer(id)
        waitUntil("removed") { core.accounts.value.isEmpty() }
        m.state.await("closed by the removal") { !it.open }
        assertEquals("", m.state.value.text)
    }

    @Test
    fun aDirectMessagesDetailsOfferOnlyBlockingThePartnerOnThatRoomsHandle() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "D")
        room("D").detailsAnswer = { roomDetails(name = "Bob", kind = RoomKind.Direct, dmUsername = "bob", memberCount = 2u) }
        core.openTarget(id, AppTarget.Room("D"), "D")
        onScreen(id, "D")
        core.openDetails(key)
        core.panels.await("details") { it[PanelKey(key, PanelKind.DETAILS)] != null }
        val everything = memberActions(RoleAction.SET, RoleAction.REMOVE, RoleAction.SET, MuteAction.MUTE, true, IgnoreAction.IGNORE)
        cardAnswer = { _, _ -> userCard(userId = "u-bob", username = "bob", directRid = "D", member = everything, block = BlockAction.BLOCK) }
        val card = core.partnerCard(key, "bob")!!
        card.state.await("shown") { it.card != null }
        assertEquals(listOf(MemberAction.BLOCK), card.actions())
        assertTrue(card.canReport())
        card.run(MemberAction.BLOCK)
        waitUntil("blocked") { "member answered:BLOCK" in room("D").calls }
        assertEquals(listOf("member:BLOCK|u-bob|bob", "member answered:BLOCK"), room("D").calls.filter { it.startsWith("member") })
        card.state.await("said") { it.said != null }
        assertEquals(CardLine(text("moderation.done_blocked", "user" to "Bob"), error = false), card.state.value.said)
    }

    @Test
    fun aBlockFromARoomsCardIsTheAccountsCallWithThatRoom() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        cardAnswer = { _, _ -> userCard(userId = "u-bob", username = "bob", blocking = Blocking(BlockAction.BLOCK, ignores = true)) }
        core.openCard(id, UserRef.Id("u-bob"), "A")
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        assertEquals(listOf(MemberAction.BLOCK), card.actions())
        card.run(MemberAction.BLOCK)
        card.state.await("said") { it.said != null }
        assertEquals(CardLine(text("mobile.block.done_here", "user" to "Bob"), error = false), card.state.value.said)
        assertEquals(listOf("u-bob|bob|A|true"), blocks.toList())
        assertTrue(room("A").calls.none { it.startsWith("member") })
        // Without a room (the directory, the search): blocking alone, with no room to collapse in.
        cardAnswer = { _, _ -> userCard(userId = "u-bob", username = "bob", blocking = Blocking(BlockAction.BLOCK, ignores = false)) }
        core.openCard(id, UserRef.Id("u-bob"), null)
        val directory = core.card.await("the other card") { it != null && it !== card }!!
        directory.state.await("shown") { it.card != null }
        assertEquals(listOf(MemberAction.BLOCK), directory.actions())
        directory.run(MemberAction.BLOCK)
        waitUntil("blocked") { blocks.size == 2 }
        assertEquals("u-bob|bob|null|true", blocks.last())
    }
}
