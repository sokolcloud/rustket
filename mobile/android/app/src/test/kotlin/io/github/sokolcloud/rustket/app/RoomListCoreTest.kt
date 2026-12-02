package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Rustket
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s room-list state over a real `Rustket` and the REST stub: the search's filter
 * and its end, the folded sections, a room opened and left, a room link waiting for the list,
 * the avatars dropped at a sign-out. The stub's WebSocket answers 404, so the list stays empty
 * and never finishes its first load.
 */
class RoomListCoreTest {
    private var stub: RestStub? = null
    private var rustket: Rustket? = null
    private lateinit var core: AppCore
    private lateinit var entry: AccountEntry
    private val s get() = checkNotNull(stub)
    private val dropped = CopyOnWriteArrayList<String>()
    private val retried = CopyOnWriteArrayList<String>()

    @Before
    fun start() = runBlocking<Unit> {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        stub = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs())
        rustket = r
        val events = object : AvatarEvents {
            override fun dropAccount(serverId: String) {
                dropped += serverId
            }

            override fun changed(serverId: String, username: String?, userId: String?, rid: String?) = Unit

            override fun retry(serverId: String) {
                retried += serverId
            }
        }
        core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, avatarEvents = events, searchPauseMs = 100)
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        entry = core.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.inFlight.await("idle") { it == 0 }
    }

    @After
    fun stop() {
        try {
            rustket?.close()
        } finally {
            stub?.close()
        }
    }

    @Test
    fun theSearchSetsTheFilterAndClosingItClearsIt() = runBlocking<Unit> {
        val id = entry.serverId
        entry.view.await("the unfiltered list") { it.revision > 0u && it.filter == "" }
        core.typeSearch(id, "ignored") // not open: nothing happens
        core.openSearch(id)
        core.typeSearch(id, " gen")
        assertEquals(SearchState(" gen"), entry.search.value)
        entry.view.await("the list of the search") { it.filter == "gen" }
        assertEquals(ListContent.NothingFound, ListRules.content(entry.view.value, entry.search.value!!.filter, false))
        core.closeSearch(id)
        assertNull(entry.search.value)
        entry.view.await("the list without a filter") { it.filter == "" }
    }

    @Test
    fun aSignOutEndsTheSearchTheOpenRoomAndTheAvatars() = runBlocking<Unit> {
        val id = entry.serverId
        core.openSearch(id)
        core.typeSearch(id, "abc")
        entry.view.await("filtered") { it.filter == "abc" }
        core.openRoom(id, row("R1"))
        assertEquals(OpenRoom(id, "R1"), core.nav.value.room)
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        entry.search.await("search closed") { it == null }
        entry.view.await("the filter cleared") { it.filter == "" }
        core.nav.await("room closed") { it.room == null }
        assertNull(entry.openRow.value)
        waitFor { id in dropped }
    }

    @Test
    fun aRoomOpensOverTheListAndBackReturns() = runBlocking<Unit> {
        val id = entry.serverId
        val r = row("R1", name = "general")
        core.openRoom(id, r)
        assertEquals(r, entry.openRow.value)
        val nav = core.nav.value
        val screen = ScreenRules.decide(StartState.Started, nav, listOf(id), AccountPhase.SignedIn, false)
        assertEquals(Screen.Room(id, "R1"), screen)
        // The list does not hold it (the stub has no rooms): the tapped row shows until the first load.
        assertEquals(RoomScreenState.Shown(r), RoomScreenRules.state("R1", entry.view.value, entry.openRow.value, false))
        core.back(screen)
        assertEquals(Screen.Home(id), ScreenRules.decide(StartState.Started, core.nav.value, listOf(id), AccountPhase.SignedIn, false))
        core.openAccountScreen(id)
        assertEquals(id, core.nav.value.accountScreen)
    }

    @Test
    fun sectionsFoldAndUnfoldPerAccount() {
        val id = entry.serverId
        core.toggleSection(id, "channels")
        core.toggleSection(id, "favorites")
        assertEquals(setOf("channels", "favorites"), entry.folded.value)
        core.toggleSection(id, "channels")
        assertEquals(setOf("favorites"), entry.folded.value)
    }

    @Test
    fun aSearchFoldsOnlyForItselfAndStartsUnfolded() {
        val id = entry.serverId
        core.toggleSection(id, "channels")
        core.openSearch(id)
        // The search's list starts with every section open.
        assertEquals(emptySet<String>(), entry.searchFoldedFlow.value)
        core.toggleSection(id, "direct")
        assertEquals(setOf("direct"), entry.searchFoldedFlow.value)
        assertEquals(setOf("channels"), entry.folded.value)
        core.closeSearch(id)
        assertEquals(emptySet<String>(), entry.searchFoldedFlow.value)
        core.openSearch(id)
        assertEquals(emptySet<String>(), entry.searchFoldedFlow.value)
        assertEquals(setOf("channels"), entry.folded.value)
    }

    @Test
    fun aUserGetsTheirFoldedSectionsBackAfterSigningInAgain() = runBlocking<Unit> {
        val id = entry.serverId
        core.toggleSection(id, "channels")
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        entry.inFlight.await("idle") { it == 0 }
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.folded.await("alice's folds") { it == setOf("channels") }
        // Signed in twice: the avatars that failed meanwhile were asked again each time.
        waitFor { retried.count { it == id } >= 2 }
    }

    @Test
    fun aRoomLinkWaitsForTheListAndAnotherWorkspaceDropsIt() = runBlocking<Unit> {
        val id = entry.serverId
        core.openSearch(id)
        core.typeSearch(id, "abc")
        core.handleLink("rocketchat://room?host=${s.url}&rid=R1")
        core.roomRequest.await("the request kept") { it == RoomRequest(id, "R1", null) }
        assertEquals(id, core.nav.value.selected)
        // The search is closed so that the whole list is searched.
        assertNull(entry.search.value)
        // Nothing to tell yet; the list has not loaded.
        assertTrue(core.messages.value.isEmpty())
        assertNull(core.nav.value.room)
        core.select("another")
        assertNull(core.roomRequest.value)
    }

    @Test
    fun aWaitingRoomLinkIsDroppedWhenTheUserGoesElsewhere() = runBlocking<Unit> {
        val id = entry.serverId
        core.handleLink("rocketchat://room?host=${s.url}&rid=R1")
        core.roomRequest.await("the request kept") { it == RoomRequest(id, "R1", null) }
        core.openAccountScreen(id)
        assertNull(core.roomRequest.value)
        core.back(Screen.Account(id))
        core.handleLink("rocketchat://room?host=${s.url}&rid=R2")
        core.roomRequest.await("the second request kept") { it == RoomRequest(id, "R2", null) }
        core.openAddServer()
        assertNull(core.roomRequest.value)
    }

    @Test
    fun theSavedNavigationIsRestoredOnlyIntoAFreshStart() = runBlocking<Unit> {
        val id = entry.serverId
        // This core has been navigated: a restore does not override it.
        core.restoreNav(SavedNav(id, OpenRoom(id, "R1"), null))
        assertNull(core.nav.value.room)
        val fresh = Rustket.withMemorySecrets(HostLibrary.tempDirs())
        try {
            val other = AppCore(fresh, debug = false, clock = { 0L }, log = {})
            other.restoreNav(SavedNav("x", OpenRoom("x", "R1"), null))
            assertEquals(NavState(selected = "x", room = OpenRoom("x", "R1")), other.nav.value)
        } finally {
            fresh.close()
        }
    }

    private fun waitFor(condition: () -> Boolean) = io.github.sokolcloud.rustket.waitUntil("condition", condition = condition)
}
