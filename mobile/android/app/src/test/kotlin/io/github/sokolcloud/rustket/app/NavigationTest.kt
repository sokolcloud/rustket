package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountConfirmation
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LoginScreen
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Every account phase and start state to its screen; the back button; the confirm delay. */
class NavigationTest {
    private val started = StartState.Started
    private val two = listOf("a", "b")

    private fun decide(phase: AccountPhase?, nav: NavState = NavState(selected = "a"), accounts: List<String> = two) =
        ScreenRules.decide(started, nav, accounts, phase, debug = false)

    @Test
    fun everyPhaseHasItsScreen() {
        assertEquals(Screen.Restoring("a"), decide(AccountPhase.Restoring))
        assertEquals(Screen.Restoring("a"), decide(null))
        assertEquals(Screen.WaitingForSecrets("a"), decide(AccountPhase.WaitingForSecrets))
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(null)))
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(SignedOutReason.SESSION_EXPIRED)))
        assertEquals(Screen.Home("a"), decide(AccountPhase.SignedIn))
        assertEquals(Screen.Home("a"), decide(AccountPhase.Suspended))
        val error = ErrorInfo(ErrorKind.Internal, "x")
        assertEquals(Screen.Failed("a", error), decide(AccountPhase.Failed(error)))
    }

    @Test
    fun startComesFirst() {
        val nav = NavState(selected = "a", diagnostics = true)
        assertEquals(Screen.Starting, ScreenRules.decide(StartState.Starting, nav, two, AccountPhase.SignedIn, true))
        val failed = StartState.Failed(text("app.error"))
        assertEquals(Screen.StartFailed(failed.error), ScreenRules.decide(failed, nav, two, AccountPhase.SignedIn, true))
    }

    @Test
    fun noServerMeansAddServerWithoutAWayBack() {
        val screen = decide(null, NavState(), emptyList())
        assertEquals(Screen.AddServer(ScreenRules.FIRST_SERVER, cancellable = false), screen)
        assertNull(ScreenRules.back(NavState(), screen))
        // A link's address fills in the first server too.
        val request = AddServerRequest(7, "https://chat.example.com")
        assertEquals(Screen.AddServer(request, false), decide(null, NavState(addServer = request), emptyList()))
    }

    @Test
    fun addServerOverAnAccountCanBeLeft() {
        val request = AddServerRequest(3, null)
        val nav = NavState(selected = "b", addServer = request)
        val screen = decide(AccountPhase.SignedIn, nav)
        assertEquals(Screen.AddServer(request, cancellable = true), screen)
        assertEquals(NavState(selected = "b"), ScreenRules.back(nav, screen))
    }

    @Test
    fun theShellShowsTheSelectedEntry() {
        data class E(val id: String)
        val entries = listOf(E("a"), E("b"))
        assertEquals(E("b"), ScreenRules.selectedEntry(NavState(selected = "b"), entries) { it.id })
        assertEquals(E("a"), ScreenRules.selectedEntry(NavState(selected = "gone"), entries) { it.id })
        assertNull(ScreenRules.selectedEntry(NavState(selected = "b"), emptyList<E>()) { it.id })
    }

    @Test
    fun selectionFallsBackToTheFirstServer() {
        assertEquals("a", ScreenRules.selected(NavState(), two))
        assertEquals("b", ScreenRules.selected(NavState(selected = "b"), two))
        assertEquals("a", ScreenRules.selected(NavState(selected = "gone"), two))
        assertNull(ScreenRules.selected(NavState(selected = "gone"), emptyList()))
    }

    @Test
    fun diagnosticsOnlyInDebugBuilds() {
        val nav = NavState(selected = "a", diagnostics = true)
        assertEquals(Screen.Home("a"), ScreenRules.decide(started, nav, two, AccountPhase.SignedIn, debug = false))
        val screen = ScreenRules.decide(started, nav, two, AccountPhase.SignedIn, debug = true)
        assertEquals(Screen.Diagnostics, screen)
        assertEquals(NavState(selected = "a"), ScreenRules.back(nav, screen))
    }

    @Test
    fun backLeavesTheAppFromAnAccountScreen() {
        val nav = NavState(selected = "a")
        for (phase in listOf(AccountPhase.SignedIn, AccountPhase.SignedOut(null), AccountPhase.WaitingForSecrets)) {
            assertNull(ScreenRules.back(nav, decide(phase, nav)))
        }
    }

    private fun login(
        prompt: TwoFactorPrompt? = null,
        browser: BrowserCompletion? = null,
        busy: Boolean = false,
        confirmation: AccountConfirmation? = null,
    ) = LoginScreen("Site", null, null, busy, prompt, browser, confirmation)

    @Test
    fun backOnTheLoginScreenCancelsALoginInProgress() {
        assertFalse(LoginRules.backCancelsLogin(null))
        assertFalse(LoginRules.backCancelsLogin(login()))
        assertTrue(LoginRules.backCancelsLogin(login(prompt = TwoFactorPrompt(TwoFactorMethod.TOTP, emptyList(), null, true, null))))
        assertTrue(LoginRules.backCancelsLogin(login(browser = BrowserCompletion.DEEP_LINK)))
    }

    @Test
    fun onlyAnEmailedCodeTakesDigitsOnly() {
        assertTrue(LoginRules.numericCode(TwoFactorMethod.EMAIL))
        // TOTP backup codes have letters.
        assertFalse(LoginRules.numericCode(TwoFactorMethod.TOTP))
        assertFalse(LoginRules.numericCode(TwoFactorMethod.PASSWORD))
    }

    @Test
    fun aRestoreOffersLogOutOnlyOnceItHasLastedAWhile() {
        // A sign-out while restoring revokes nothing: not offered during a normal restore.
        assertFalse(RestoreRules.offerLogout(0))
        assertFalse(RestoreRules.offerLogout(2_999))
        assertTrue(RestoreRules.offerLogout(3_000))
    }

    @Test
    fun aLinksAddressIsSaidToComeFromTheLink() {
        val notice = AddServerRequest(1, "https://chat.example.com", fromLink = true).linkNotice()!!
        assertEquals("mobile.add_server.link_notice", notice.key)
        assertEquals(TextValue.Text("https://chat.example.com"), notice.args.single().value)
        assertResolvable(notice)
        assertNull(AddServerRequest(1, null).linkNotice())
        assertNull(AddServerRequest(1, "https://typed.example.com", fromLink = false).linkNotice())
    }

    @Test
    fun theFormLocksWhileARequestRuns() {
        assertFalse(LoginRules.locked(login(), callInFlight = false))
        assertTrue(LoginRules.locked(login(busy = true), callInFlight = false))
        assertTrue(LoginRules.locked(login(), callInFlight = true))
    }

    @Test
    fun acceptWorksOnlyAfterTheDelayOnScreen() {
        val gate = ConfirmGate(delayMs = 1_000)
        assertFalse("never shown", gate.acceptEnabled(1u, 5_000))
        gate.shown(1u, 10_000)
        assertFalse(gate.acceptEnabled(1u, 10_000))
        assertFalse(gate.acceptEnabled(1u, 10_999))
        assertEquals(1, gate.msUntilEnabled(1u, 10_999))
        assertTrue(gate.acceptEnabled(1u, 11_000))
        assertEquals(0, gate.msUntilEnabled(1u, 11_000))
        // Shown again while visible (a recomposition) does not restart the wait.
        gate.shown(1u, 11_500)
        assertTrue(gate.acceptEnabled(1u, 11_500))
        // Another confirmation is not accepted by this one's wait.
        assertFalse(gate.acceptEnabled(2u, 11_500))
    }

    @Test
    fun theAppWaitsAtLeastAsLongAsTheDesktop() {
        assertTrue(ConfirmGate.DEFAULT_DELAY_MS >= 800)
        val gate = ConfirmGate()
        gate.shown(1u, 0)
        assertFalse(gate.acceptEnabled(1u, ConfirmGate.DEFAULT_DELAY_MS - 1))
        assertTrue(gate.acceptEnabled(1u, ConfirmGate.DEFAULT_DELAY_MS))
    }

    @Test
    fun theDialogTakesAnAcceptanceOnlyAfterTheWait() {
        val gate = ConfirmGate(delayMs = 1_000)
        gate.shown(1u, 0)
        assertFalse(gate.acceptButtonEnabled(1u, 999, answering = false))
        assertFalse(gate.takesAnswer(accept = true, 1u, 999, answering = false))
        // A refusal works at once.
        assertTrue(gate.takesAnswer(accept = false, 1u, 0, answering = false))
        assertTrue(gate.acceptButtonEnabled(1u, 1_000, answering = false))
        assertTrue(gate.takesAnswer(accept = true, 1u, 1_000, answering = false))
        // An answer in flight locks both.
        assertFalse(gate.acceptButtonEnabled(1u, 1_000, answering = true))
        assertFalse(gate.takesAnswer(accept = true, 1u, 1_000, answering = true))
        assertFalse(gate.takesAnswer(accept = false, 1u, 1_000, answering = true))
        // Never shown (the app in the background): no acceptance.
        assertFalse(ConfirmGate().takesAnswer(accept = true, 1u, 60_000, answering = false))
    }

    @Test
    fun aNewConfirmationOrLeavingTheScreenStartsTheWaitAgain() {
        val gate = ConfirmGate(delayMs = 1_000)
        gate.shown(1u, 0)
        gate.shown(2u, 900)
        assertFalse(gate.acceptEnabled(2u, 1_000))
        assertTrue(gate.acceptEnabled(2u, 1_900))
        gate.hidden()
        assertFalse("hidden", gate.acceptEnabled(2u, 5_000))
        assertEquals(1_000, gate.msUntilEnabled(2u, 5_000))
        gate.shown(2u, 5_000)
        assertFalse(gate.acceptEnabled(2u, 5_999))
        assertTrue(gate.acceptEnabled(2u, 6_000))
    }

    @Test
    fun aRoomOrTheAccountScreenShowsOverTheListOfItsWorkspace() {
        val room = NavState(selected = "a", room = OpenRoom("a", "R1"))
        assertEquals(Screen.Room("a", "R1"), decide(AccountPhase.SignedIn, room))
        assertEquals(Screen.Room("a", "R1"), decide(AccountPhase.Suspended, room))
        // Another workspace's room is not shown here.
        assertEquals(Screen.Home("a"), decide(AccountPhase.SignedIn, NavState(selected = "a", room = OpenRoom("b", "R1"))))
        // Signed out: the login screen, whatever was open.
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(null), room))
        val account = NavState(selected = "a", accountScreen = "a", room = OpenRoom("a", "R1"))
        assertEquals(Screen.Account("a"), decide(AccountPhase.SignedIn, account))
        assertEquals(Screen.Home("a"), decide(AccountPhase.SignedIn, NavState(selected = "a", accountScreen = "b")))
    }

    @Test
    fun backFromARoomOrTheAccountScreenReturnsToTheList() {
        val room = NavState(selected = "a", room = OpenRoom("a", "R1"))
        val afterRoom = ScreenRules.back(room, Screen.Room("a", "R1"))
        assertEquals(NavState(selected = "a"), afterRoom)
        assertEquals(Screen.Home("a"), decide(AccountPhase.SignedIn, afterRoom!!))
        val account = NavState(selected = "a", accountScreen = "a")
        assertEquals(NavState(selected = "a"), ScreenRules.back(account, Screen.Account("a")))
        // From the list, back leaves the app.
        assertNull(ScreenRules.back(NavState(selected = "a"), Screen.Home("a")))
    }

    @Test
    fun theNoticesShowOverTheAccountScreenOnly() {
        val notices = NavState(selected = "a", accountScreen = "a", notices = "a")
        assertEquals(Screen.Notices("a"), decide(AccountPhase.SignedIn, notices))
        assertEquals(Screen.Notices("a"), decide(AccountPhase.Suspended, notices))
        // Back (the arrow and the system's back alike) returns to the account screen, then to the list.
        val afterNotices = ScreenRules.back(notices, Screen.Notices("a"))
        assertEquals(NavState(selected = "a", accountScreen = "a"), afterNotices)
        assertEquals(Screen.Account("a"), decide(AccountPhase.SignedIn, afterNotices!!))
        assertEquals(NavState(selected = "a"), ScreenRules.back(notices, Screen.Account("a")))
        // Signed out: the login screen; the account screen gone takes the notices along.
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(null), notices))
        assertEquals(NavState(selected = "a"), ScreenRules.normal(notices.copy(accountScreen = null)))
        // Never over another workspace's account screen.
        assertEquals(NavState(selected = "a", accountScreen = "a"), ScreenRules.normal(notices.copy(notices = "b")))
        // Not saved: after a process death the account screen shows.
        assertEquals(NavState(selected = "a", accountScreen = "a"), SavedNav.of(notices).applyTo(NavState()))
    }

    @Test
    fun theSavedNavigationRestoresTheRoomOfItsWorkspaceOnly() {
        val nav = NavState(selected = "a", room = OpenRoom("a", "R1"), diagnostics = true, addServer = AddServerRequest(4, null))
        val saved = SavedNav.of(nav)
        assertEquals(SavedNav("a", OpenRoom("a", "R1"), null), saved)
        assertEquals(NavState(selected = "a", room = OpenRoom("a", "R1")), saved.applyTo(NavState()))
        assertEquals(Screen.Room("a", "R1"), decide(AccountPhase.SignedIn, saved.applyTo(NavState())))
        // A room of another workspace than the selected one is not restored.
        assertEquals(NavState(selected = "b"), SavedNav("b", OpenRoom("a", "R1"), "a").applyTo(NavState()))
        assertEquals(NavState(selected = "a", accountScreen = "a"), SavedNav("a", null, "a").applyTo(NavState()))
    }

    @Test
    fun leavingAddServerLetsAnAddUnderWayFinish() {
        assertTrue(AddServerRules.leavingCancels(AddServerPhase.Edit()))
        assertTrue(AddServerRules.leavingCancels(AddServerPhase.Probing))
        val info = io.github.sokolcloud.rustket.ffi.ServerCandidateInfo(
            url = "https://chat.example.com",
            version = "8.9",
            siteName = "Chat",
            login = io.github.sokolcloud.rustket.ffi.LoginOptions(form = true, ldap = false, services = emptyList()),
            existingServerId = null,
        )
        assertTrue(AddServerRules.leavingCancels(AddServerPhase.Found(info)))
        assertFalse(AddServerRules.leavingCancels(AddServerPhase.Found(info, adding = true)))
    }
}
