package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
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
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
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
        // The stub never sends the rooms: nobody knows yet that nothing matches.
        assertFalse(entry.view.value.loaded)
        assertEquals(ListContent.Searching, ListRules.content(entry.view.value, entry.search.value!!.filter))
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
        // The stub has no such room: its failed open may close it on another thread before a nav
        // collector of the test runs (AppCore's own are resumed first). The room's session is set
        // before it opens and is recorded in the setter's call (see
        // aRoomScreenHasOneSessionEndedWhenTheScreenIsLeft).
        val sessions = CopyOnWriteArrayList<RoomSession>()
        val recorder = launch(Dispatchers.Unconfined) { core.session.collect { s -> if (s != null) sessions += s } }
        core.openRoom(id, row("R1"))
        waitUntil("the room's session") { sessions.isNotEmpty() }
        recorder.cancel()
        assertEquals(OpenRoom(id, "R1"), sessions.first().key)
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        entry.search.await("search closed") { it == null }
        entry.view.await("the filter cleared") { it.filter == "" }
        core.nav.await("room closed") { it.room == null }
        // The sign-out clears it after the search and the filter; the room may already have
        // been closed by its failed open, so the wait above does not order this.
        entry.openRow.await("the room's row dropped") { it == null }
        waitFor { id in dropped }
    }

    @Test
    fun aRoomOpensOverTheListAndBackReturns() = runBlocking<Unit> {
        val id = entry.serverId
        val r = row("R1", name = "general")
        // As above; the navigation is read in the session's setter, before the room opens.
        val navs = CopyOnWriteArrayList<NavState>()
        val recorder = launch(Dispatchers.Unconfined) { core.session.collect { s -> if (s != null) navs += core.nav.value } }
        core.openRoom(id, r)
        waitUntil("the room's session") { navs.isNotEmpty() }
        recorder.cancel()
        assertEquals(r, entry.openRow.value)
        val nav = navs.first()
        val screen = ScreenRules.decide(StartState.Started, nav, listOf(id), AccountPhase.SignedIn, false)
        assertEquals(Screen.Room(id, "R1"), screen)
        // The list does not hold it (the stub has no rooms): the tapped row shows until the first load.
        assertEquals(RoomScreenState.Shown(r), RoomScreenRules.state("R1", entry.view.value, entry.openRow.value, false))
        core.back(screen)
        assertEquals(Screen.Home(id), ScreenRules.decide(StartState.Started, core.nav.value, listOf(id), AccountPhase.SignedIn, false))
        core.openAccountScreen(id)
        assertEquals(id, core.nav.value.accountScreen)
        core.back(Screen.Account(id))
        assertNull(core.nav.value.accountScreen)
    }

    @Test
    fun theNoticesOpenOverTheAccountScreenAndGoWithIt() = runBlocking<Unit> {
        val id = entry.serverId
        fun screen() = ScreenRules.decide(StartState.Started, core.nav.value, listOf(id), entry.timed.value.snapshot.phase, false)
        core.openNotices(id) // no account screen: nothing opens
        assertNull(core.nav.value.notices)
        core.openAccountScreen(id)
        core.openNotices(id)
        assertEquals(Screen.Notices(id), screen())
        // The top bar's arrow and the system's back both go through back.
        core.backFrom(Screen.Notices(id))
        assertEquals(Screen.Account(id), screen())
        core.openNotices(id)
        // Opening the account screen again starts without them.
        core.openAccountScreen(id)
        assertEquals(Screen.Account(id), screen())
        core.openNotices(id)
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.nav.await("the notices closed with the account screen") { it.notices == null && it.accountScreen == null }
    }

    @Test
    fun removingTheWorkspaceClosesItsNotices() = runBlocking<Unit> {
        val id = entry.serverId
        core.openAccountScreen(id)
        core.openNotices(id)
        assertEquals(id, core.nav.value.notices)
        core.removeServer(id)
        core.accounts.await("removed") { it.isEmpty() }
        core.nav.await("the notices closed") { it.notices == null }
    }

    @Test
    fun theTextTypedIsKeptPerRoomAndDroppedAtSignOut() = runBlocking<Unit> {
        val id = entry.serverId
        val r1 = OpenRoom(id, "R1")
        val r2 = OpenRoom(id, "R2")
        core.composer(r1).type("draft one")
        assertEquals("draft one", core.composer(r1).state.value.text)
        assertEquals("", core.composer(r2).state.value.text)
        // Leaving the room and coming back keeps it; the activity saves it for a process death.
        core.openRoom(id, row("R1"))
        core.back(Screen.Room(id, "R1"))
        assertEquals("draft one", core.draft(r1))
        assertNull(core.draft(r2))
        core.restoreDraft(r2, "saved")
        assertEquals("saved", core.composer(r2).state.value.text)
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        waitFor { core.draft(r1) == null && core.draft(r2) == null }
    }

    /** A saved state's drafts of a user who is not the one signed in: gone from the screen's composers too. */
    @Test
    fun anotherUsersSavedDraftsGo() = runBlocking<Unit> {
        val id = entry.serverId
        waitFor { core.draftsOwner(id) != null }
        val mine = core.draftsOwner(id)!!
        assertTrue(core.restoresDrafts(id, mine))
        assertFalse(core.restoresDrafts(id, "someone-else"))
        assertFalse(core.restoresDrafts(id, null))
        // The state is read before the account's own came: the restored user's draft stands at first.
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        waitFor { core.draftsOwner(id) == null }
        entry.inFlight.await("idle") { it == 0 }
        assertTrue(core.restoresDrafts(id, "someone-else"))
        val r1 = OpenRoom(id, "R1")
        core.restoreDraft(r1, "not yours", told = true)
        val held = core.composer(r1)
        assertEquals(1, core.draftsHeld(id))
        core.loginPassword(id, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        waitFor { core.draft(r1) == null }
        assertEquals("", held.state.value.text)
        assertTrue("the screen's composer is still the room's", held === core.composer(r1))
        assertEquals(mine, core.draftsOwner(id))
        assertEquals(0, core.draftsHeld(id))
    }

    @Test
    fun aThreadHasOneComposerHoweverItIsOpened() = runBlocking<Unit> {
        val id = entry.serverId
        // Opened by a reply's "Replied in a thread" and by the parent's summary: one composer.
        val byReply = OpenThread(id, "R1", "r1", tmid = "P")
        val byParent = OpenThread(id, "R1", "P")
        assertSame(core.threadComposer(byReply), core.threadComposer(byParent))
        core.threadComposer(byReply).type("hello")
        assertEquals("hello", core.threadDraft(byParent))
        assertNull("the room's own draft is apart", core.draft(OpenRoom(id, "R1")))
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        waitFor { core.threadDraft(byParent) == null }
    }

    @Test
    fun aThreadsTextQuotesAndEditComeBackAfterAProcessDeath() = runBlocking<Unit> {
        val id = entry.serverId
        // The activity's saved state of a thread, put back: the draft and its quotes, then the edit.
        val saved = OpenThread(id, "R2", "r9", tmid = "Q")
        val quote = QuoteDraft("q", "bob", "quoted", 5)
        val edit = SavedEdit("e", "edited text", true, "edited")
        core.restoreThread(saved, "typed", listOf(quote), edit)
        val c = core.threadComposer(OpenThread(id, "R2", "Q")).state.value
        assertEquals("edited text", c.text)
        assertEquals("e", c.editing?.id)
        assertEquals("typed", c.draftText)
        assertEquals(listOf(quote), c.draftQuotes)
        assertEquals("typed", core.threadDraft(saved))
        assertEquals(listOf(quote), core.threadQuotes(saved))
        assertEquals(edit, core.threadEdit(saved))
        // Signed out: they go.
        core.logout(id)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        waitFor { core.threadDraft(saved) == null && core.threadEdit(saved) == null }
    }

    @Test
    fun aRoomScreenHasOneSessionEndedWhenTheScreenIsLeft() = runBlocking<Unit> {
        val id = entry.serverId
        // The stub has no such room: its session may end by itself as soon as its open fails,
        // so every session is recorded as it is set (an unconfined collector runs in the
        // setter's call), not awaited as the flow's current value.
        val sessions = CopyOnWriteArrayList<RoomSession>()
        val recorder = launch(Dispatchers.Unconfined) {
            core.session.collect { s -> if (s != null && sessions.none { it === s }) sessions += s }
        }
        core.openRoom(id, row("R1"))
        waitUntil("a session") { sessions.isNotEmpty() }
        val first = sessions.first()
        assertEquals(OpenRoom(id, "R1"), first.key)
        core.openRoom(id, row("R1"))
        core.back(Screen.Room(id, "R1"))
        core.session.await("ended") { it == null }
        // A second session for the same room only once the first had ended (its open failed).
        assertTrue(
            "the same room keeps its session",
            sessions.size == 1 || sessions.size == 2 && first.phase.value is RoomPhase.Closed,
        )
        recorder.cancel()
        // The session never opened a handle, and nothing is visible.
        assertFalse(first.visible.value)
    }

    @Test
    fun theSearchFieldTakesTheFocusOncePerOpenedSearch() {
        val id = entry.serverId
        assertFalse("no search open", core.takeSearchFocus(id))
        core.openSearch(id)
        assertTrue(core.takeSearchFocus(id))
        // A rotation, or back from a room opened from the search: not again.
        assertFalse(core.takeSearchFocus(id))
        core.openSearch(id)
        assertFalse(core.takeSearchFocus(id))
        core.closeSearch(id)
        core.openSearch(id)
        assertTrue(core.takeSearchFocus(id))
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
    fun aSearchFoldsOnlyForItselfAndStartsUnfolded() = runBlocking<Unit> {
        val id = entry.serverId
        core.toggleSection(id, "channels")
        core.openSearch(id)
        // The search's list starts with every section open.
        assertEquals(emptySet<String>(), entry.searchFoldedFlow.value)
        // Open with an empty field, the list on screen is the account's: a tap folds there.
        core.toggleSection(id, "teams")
        assertEquals(setOf("channels", "teams"), entry.folded.value)
        assertEquals(emptySet<String>(), entry.searchFoldedFlow.value)
        core.toggleSection(id, "teams")
        // Once the search's list is on screen, a tap folds only for the search.
        core.typeSearch(id, "gen")
        entry.view.await("the search's list") { it.filter == "gen" }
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
