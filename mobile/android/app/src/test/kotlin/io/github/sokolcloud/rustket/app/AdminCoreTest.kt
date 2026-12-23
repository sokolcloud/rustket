package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.InviteLink
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RoleAction
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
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
 * [AppCore]'s administration of a room's people over a real `Rustket` and the REST stub, with the
 * rooms on fake handles: a member's action on the room's handle that goes on when the card closes
 * (its failure then said by the room's screen), "Add users" over the members on the room's
 * handle (left before its end: it goes on, the members are asked again), and the invite link that
 * lives only in its sheet (never in the saved state or a `toString`).
 */
class AdminCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    @Volatile private var cardAnswer: suspend (UserRef, String?) -> UserCard = { _, _ -> userCard() }
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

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
        )
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        return entry.serverId
    }

    private fun screen(): Screen = ScreenRules.decide(StartState.Started, core.nav.value, core.accounts.value.map { it.serverId }, AccountPhase.SignedIn, false)

    /** Room [rid] on screen with its details (adding people and the link offered) and its members over them. */
    private suspend fun membersOf(id: String, rid: String) {
        val key = OpenRoom(id, rid)
        room(rid).detailsAnswer = { roomDetails(actions = roomActions(invite = true, inviteLink = true)) }
        room(rid).membersAnswer = { MembersPage(listOf(memberRow("u-1")), 1u, null) }
        core.openTarget(id, AppTarget.Room(rid), rid)
        core.nav.await("room") { it.room == key && it.opening == null }
        core.session.await("its session") { it?.key == key }!!.phase.await("open") { it == RoomPhase.Open }
        core.openDetails(key)
        core.openPanel(key, PanelKind.MEMBERS)
        core.panels.await("the members") { it[PanelKey(key, PanelKind.MEMBERS)] != null }
        waitUntil("members asked") { room(rid).calls.count { it == "members:0" } == 1 }
    }

    @Test
    fun aMemberActionRunsOnTheRoomsHandleAndGoesOnWhenTheCardCloses() = runBlocking<Unit> {
        val id = signedIn()
        membersOf(id, "A")
        cardAnswer = { _, _ -> userCard(userId = "u-1", username = "bob", member = memberActions(owner = RoleAction.SET)) }
        core.openCard(id, UserRef.Id("u-1"), "A")
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null && !it.loading }
        assertEquals(listOf(MemberAction.SET_OWNER), card.actions())
        val gate = CompletableDeferred<Unit>()
        room("A").memberAnswer = { gate.await(); throw FfiException.Network("lost") }
        card.run(MemberAction.SET_OWNER)
        waitUntil("sent on the room's handle") { "member:SET_OWNER|u-1|bob" in room("A").calls }
        // The navigation changes: the card closes; the call is not stopped.
        core.back(screen())
        core.card.await("closed") { it == null }
        gate.complete(Unit)
        core.messages.await("said by the room's screen") { list -> list.any { it.text == text("mobile.member.may_have_happened") } }
        assertEquals(1, room("A").calls.count { it.startsWith("member:") })
    }

    @Test
    fun aMemberActionDoneHasTheRoomsMembersReadAgain() = runBlocking<Unit> {
        val id = signedIn()
        membersOf(id, "A")
        cardAnswer = { _, _ -> userCard(userId = "u-1", username = "bob", member = memberActions(remove = true)) }
        core.openCard(id, UserRef.Id("u-1"), "A")
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null && !it.loading }
        card.run(MemberAction.REMOVE)
        card.state.await("done") { it.said != null }
        // The list under the card no longer shows what it showed before the removal.
        waitUntil("members asked again") { room("A").calls.count { it == "members:0" } == 2 }
        assertEquals(1, room("A").calls.count { it.startsWith("member:") })
    }

    @Test
    fun aCardOpenedWithoutARoomOffersNoAction() = runBlocking<Unit> {
        val id = signedIn()
        cardAnswer = { _, _ -> userCard(member = memberActions(owner = RoleAction.SET)) }
        core.openCard(id, UserRef.Id("u-1"), null)
        val card = core.card.await("the card") { it != null }!!
        card.state.await("shown") { it.card != null }
        assertTrue(card.actions().isEmpty())
    }

    @Test
    fun addingPeopleRunsOnTheRoomsHandleGoesOnWhenLeftAndTheMembersAreAskedAgain() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        membersOf(id, "A")
        core.openPanel(key, PanelKind.ADD_PEOPLE)
        assertEquals(Screen.Panel(id, "A", PanelKind.ADD_PEOPLE), screen())
        val m = core.panels.await("add") { it[PanelKey(key, PanelKind.ADD_PEOPLE)] != null }[PanelKey(key, PanelKind.ADD_PEOPLE)] as AddPeopleModel
        // Done while the screen is on: shown in it; the members (under it) asked again.
        m.picker.choose(Chosen("bob", "Bob"))
        m.add()
        m.state.await("added") { !it.busy && it.report != null }
        assertEquals(listOf("invite:bob"), room("A").calls.filter { it.startsWith("invite:") })
        waitUntil("members asked again") { room("A").calls.count { it == "members:0" } == 2 }
        // Left while it runs: it goes on and the room's screen says how it ended.
        val gate = CompletableDeferred<Unit>()
        room("A").inviteAnswer = { names -> gate.await(); InviteOutcome(names, emptyList(), null) }
        m.picker.choose(Chosen("carol", "Carol"))
        m.add()
        waitUntil("sent") { "invite:carol" in room("A").calls }
        core.back(screen())
        core.panels.await("left") { PanelKey(key, PanelKind.ADD_PEOPLE) !in it }
        gate.complete(Unit)
        core.messages.await("said") { list -> list.any { it.text == text("room_panel.users_added") } }
        assertEquals(2, room("A").calls.count { it.startsWith("invite:") })
    }

    @Test
    fun aDoubleTapOnInviteLinkAsksOnce() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        membersOf(id, "A")
        val gate = CompletableDeferred<Unit>()
        room("A").inviteLinkAnswer = {
            gate.await()
            InviteLink("https://go.rocket.chat/invite?host=chat.example.com&path=invite%2Fx", null, null)
        }
        core.openInviteLink(key)
        val sheet = core.inviteLink.await("the sheet") { it != null }!!
        waitUntil("asked") { room("A").calls.count { it == "invite link" } == 1 }
        // A second tap while it asks, and one while it shows: the same sheet, nothing asked.
        core.openInviteLink(key)
        gate.complete(Unit)
        val s = core.inviteLink.value!!.state.await("the link") { it.link != null }
        core.openInviteLink(key)
        assertSame(sheet, core.inviteLink.value)
        assertTrue(s.link != null)
        assertEquals(1, room("A").calls.count { it == "invite link" })
    }

    @Test
    fun theInviteLinkLivesOnlyInItsSheet() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        membersOf(id, "A")
        val secret = "https://go.rocket.chat/invite?host=chat.example.com&path=invite%2FSeCrEt42"
        room("A").inviteLinkAnswer = { InviteLink(secret, 1_800_000_000_000L, null) }
        core.openInviteLink(key)
        val sheet = core.inviteLink.await("the sheet") { it != null }!!
        val shown = sheet.state.await("the link") { it.link != null }
        assertEquals(secret, shown.link!!.url)
        assertEquals(1, room("A").calls.count { it == "invite link" })
        // What is saved (the navigation, the drafts) and what is written out never hold it.
        val saved = listOf(
            core.savedNav().toString(),
            core.nav.value.toString(),
            core.draft(key).toString(),
            sheet.toString(),
            shown.toString(),
            shown.link.toString(),
            core.panels.value.values.joinToString { it.toString() },
            core.messages.value.toString(),
        )
        for ((i, s) in saved.withIndex()) assertFalse("the link in written-out item $i", s.contains("SeCrEt42"))
        // Any change of the navigation closes the sheet; the link is dropped with it.
        core.back(screen())
        core.inviteLink.await("closed") { it == null }
        sheet.state.await("the link dropped") { it.link == null }
        // Opened again: asked again (a tap), once.
        core.openPanel(key, PanelKind.MEMBERS)
        core.openInviteLink(key)
        val again = core.inviteLink.await("again") { it != null && it !== sheet }!!
        again.state.await("the link") { it.link != null }
        assertEquals(2, room("A").calls.count { it == "invite link" })
        core.closeInviteLink()
        assertNull(core.inviteLink.value)
        assertSame(null, again.state.value.link)
    }
}
