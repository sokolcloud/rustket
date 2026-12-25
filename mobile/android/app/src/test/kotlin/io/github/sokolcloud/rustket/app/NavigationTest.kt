package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountConfirmation
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LoginOptions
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
        // Until one is chosen: the start's, while it exists.
        assertEquals("b", ScreenRules.selected(NavState(atStart = "b"), two))
        assertEquals("b", ScreenRules.selected(NavState(selected = "gone", atStart = "b"), two))
        assertEquals("a", ScreenRules.selected(NavState(selected = "a", atStart = "b"), two))
        assertEquals("a", ScreenRules.selected(NavState(atStart = "gone"), two))
    }

    /** The one last in use, but one that is signed in (or about to be) before one that is not. */
    @Test
    fun theAccountAStartShows() {
        val out = AccountPhase.SignedOut(null)
        for (up in listOf(AccountPhase.SignedIn, AccountPhase.Suspended, AccountPhase.Restoring, AccountPhase.WaitingForSecrets)) {
            val accounts = listOf("a" to out, "b" to up, "c" to up)
            assertEquals("c", ScreenRules.startAccount("c", accounts))
            // The last one is signed out.
            assertEquals("b", ScreenRules.startAccount("a", accounts))
            assertEquals("a", ScreenRules.startAccount("b", listOf("a" to up, "b" to out)))
            assertEquals("b", ScreenRules.startAccount(null, accounts))
            assertEquals("b", ScreenRules.startAccount("gone", accounts))
        }
        val allOut = listOf("a" to out, "b" to out)
        assertEquals("b", ScreenRules.startAccount("b", allOut))
        assertEquals("a", ScreenRules.startAccount("gone", allOut))
        assertEquals("a", ScreenRules.startAccount(null, allOut))
        assertNull(ScreenRules.startAccount("a", emptyList()))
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
    fun aLoginErrorStandsAtTheFormItIsAbout() {
        fun prompt(m: TwoFactorMethod) = TwoFactorPrompt(m, emptyList(), null, true, null)
        val form = LoginOptions(form = true, ldap = false, services = emptyList())
        assertEquals(LoginErrorAt.TOP, LoginRules.errorAt(login()))
        assertEquals(LoginErrorAt.TOP, LoginRules.errorAt(login().copy(options = form.copy(form = false))))
        assertEquals(LoginErrorAt.PASSWORD, LoginRules.errorAt(login().copy(options = form)))
        assertEquals(LoginErrorAt.BROWSER, LoginRules.errorAt(login(browser = BrowserCompletion.DEEP_LINK).copy(options = form)))
        // The code is asked last.
        assertEquals(LoginErrorAt.CODE, LoginRules.errorAt(login(prompt(TwoFactorMethod.TOTP), BrowserCompletion.DEEP_LINK).copy(options = form)))
    }

    @Test
    fun aFieldHasTheErrorOnlyWhenItsTextWasRefused() {
        val refused = mapOf(LoginErrorAt.PASSWORD to "errors.unauthorized", LoginErrorAt.CODE to "errors.two_factor_invalid")
        for (at in LoginErrorAt.entries) {
            for (key in listOf("errors.unauthorized", "errors.two_factor_invalid", "errors.network")) {
                assertEquals("$at $key", refused[at] == key, LoginRules.refusesField(at, text(key)))
            }
            assertFalse(LoginRules.refusesField(at, null))
        }
    }

    @Test
    fun theCodeIsNoPasswordForAutofillAndItsTimeIsSaidOnceUp() {
        assertEquals(CredentialRules.autofillHint(InputKind.EMAIL_CODE), LoginRules.codeHint(TwoFactorMethod.EMAIL))
        assertEquals(CredentialRules.autofillHint(InputKind.APP_CODE), LoginRules.codeHint(TwoFactorMethod.TOTP))
        for (m in listOf(TwoFactorMethod.EMAIL, TwoFactorMethod.TOTP)) assertFalse(LoginRules.codeHint(m).contains("password", ignoreCase = true))
        val prompt = TwoFactorPrompt(TwoFactorMethod.EMAIL, emptyList(), null, true, 1_000)
        fun line(now: Long) = LoginText.codeLines(prompt, spent = false, now) { "10:00" }.expiry!!
        assertFalse(LoginRules.saysExpiry(line(0)))
        assertTrue(LoginRules.saysExpiry(line(2_000)))
    }

    @Test
    fun tooManyWrongTriesEndACodeUntilTheServerMailsAnother() {
        val over = ErrorKind.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED)
        for (spent in listOf(false, true)) {
            assertTrue(LoginRules.codeSpent(spent, over))
            assertFalse(LoginRules.codeSpent(spent, ErrorKind.TwoFactorInvalid))
            assertFalse(LoginRules.codeSpent(spent, null))
            // Nothing was learnt of the code.
            for (other in listOf(ErrorKind.Timeout, ErrorKind.Server, ErrorKind.Unauthorized(AuthRejection.OTHER))) {
                assertEquals("$other", spent, LoginRules.codeSpent(spent, other))
            }
        }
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
    fun touchesDuringTheWaitStartItAgain() {
        val gate = ConfirmGate(delayMs = 1_000)
        gate.shown(1u, 0)
        // Steady taps for ten seconds: the button under them stays off.
        for (t in 300L..10_000 step 300) {
            assertFalse("at $t", gate.acceptEnabled(1u, t))
            gate.touched(t)
            assertEquals(1_000, gate.msUntilEnabled(1u, t))
        }
        val last = 9_900L
        assertFalse(gate.acceptEnabled(1u, last + 999))
        assertTrue(gate.acceptEnabled(1u, last + 1_000))
        // The tap that answers does not put it off.
        gate.touched(last + 1_000)
        assertTrue(gate.acceptEnabled(1u, last + 1_000))
        // Not on screen: no wait to start.
        gate.hidden()
        gate.touched(20_000)
        assertFalse(gate.acceptEnabled(1u, 30_000))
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
    fun theAppSettingsShowOverTheAccountScreenAndBackReturnsToIt() {
        val settings = NavState(selected = "a", accountScreen = "a", appSettings = "a")
        assertEquals(Screen.AppSettings("a"), decide(AccountPhase.SignedIn, settings))
        assertEquals(Screen.AppSettings("a"), decide(AccountPhase.Suspended, settings))
        // Back: the account screen, then the list.
        val afterSettings = ScreenRules.back(settings, Screen.AppSettings("a"))
        assertEquals(NavState(selected = "a", accountScreen = "a"), afterSettings)
        assertEquals(Screen.Account("a"), decide(AccountPhase.SignedIn, afterSettings!!))
        assertEquals(NavState(selected = "a"), ScreenRules.back(settings, Screen.Account("a")))
        // The notices go over them; back returns to them.
        val notices = settings.copy(notices = "a")
        assertEquals(Screen.Notices("a"), decide(AccountPhase.SignedIn, notices))
        assertEquals(settings, ScreenRules.back(notices, Screen.Notices("a")))
        // Only over their own account screen: it gone (or another's) takes them along.
        assertEquals(NavState(selected = "a"), ScreenRules.normal(settings.copy(accountScreen = null)))
        assertEquals(NavState(selected = "a", accountScreen = "a"), ScreenRules.normal(settings.copy(appSettings = "b")))
        assertEquals(Screen.Home("a"), decide(AccountPhase.SignedIn, NavState(selected = "a", appSettings = "a")))
        // Signed out: the login screen.
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(null), settings))
        // The status sheet belongs to the account screen itself, not to the settings over it.
        assertTrue(StatusSheetRules.onScreen(NavState(selected = "a", accountScreen = "a"), "a"))
        assertFalse(StatusSheetRules.onScreen(settings, "a"))
    }

    @Test
    fun theAppSettingsSurviveAProcessDeath() {
        val settings = NavState(selected = "a", accountScreen = "a", appSettings = "a", notices = "a")
        val saved = SavedNav.of(settings)
        assertEquals("a", saved.appSettings)
        // The notices are not saved: the settings show again.
        val restored = saved.applyTo(NavState())
        assertEquals(NavState(selected = "a", accountScreen = "a", appSettings = "a"), restored)
        assertEquals(Screen.AppSettings("a"), decide(AccountPhase.SignedIn, restored))
        // Only over the restored account screen of the restored workspace.
        assertEquals(NavState(selected = "a"), SavedNav("a", null, null, appSettings = "a").applyTo(NavState()))
        assertEquals(NavState(selected = "b"), SavedNav("b", null, "a", appSettings = "a").applyTo(NavState()))
        // Without them, nothing of them is saved.
        assertNull(SavedNav.of(NavState(selected = "a", accountScreen = "a")).appSettings)
    }

    @Test
    fun theProfileShowsOverTheAccountScreenAndBackReturnsToIt() {
        val profile = NavState(selected = "a", accountScreen = "a", profile = "a")
        assertEquals(Screen.Profile("a"), decide(AccountPhase.SignedIn, profile))
        assertEquals(Screen.Profile("a"), decide(AccountPhase.Suspended, profile))
        val after = ScreenRules.back(profile, Screen.Profile("a"))
        assertEquals(NavState(selected = "a", accountScreen = "a"), after)
        assertEquals(Screen.Account("a"), decide(AccountPhase.SignedIn, after!!))
        assertEquals(NavState(selected = "a"), ScreenRules.back(profile, Screen.Account("a")))
        // Only over its own account screen.
        assertEquals(NavState(selected = "a"), ScreenRules.normal(profile.copy(accountScreen = null)))
        assertEquals(NavState(selected = "a", accountScreen = "a"), ScreenRules.normal(profile.copy(profile = "b")))
        assertEquals(Screen.Login("a"), decide(AccountPhase.SignedOut(null), profile))
        // Its model lives while it is open; the status sheet belongs to the account screen itself.
        assertTrue(ProfileRules.onScreen(profile, "a"))
        assertFalse(ProfileRules.onScreen(profile, "b"))
        assertFalse(ProfileRules.onScreen(NavState(selected = "a", accountScreen = "a"), "a"))
        assertFalse(StatusSheetRules.onScreen(profile, "a"))
    }

    @Test
    fun theProfileScreenSurvivesAProcessDeathWithoutItsEdits() {
        val saved = SavedNav.of(NavState(selected = "a", accountScreen = "a", profile = "a"))
        assertEquals("a", saved.profile)
        val restored = saved.applyTo(NavState())
        assertEquals(NavState(selected = "a", accountScreen = "a", profile = "a"), restored)
        assertEquals(Screen.Profile("a"), decide(AccountPhase.SignedIn, restored))
        // Only over the restored account screen of the restored workspace.
        assertEquals(NavState(selected = "a"), SavedNav("a", null, null, profile = "a").applyTo(NavState()))
        assertEquals(NavState(selected = "b"), SavedNav("b", null, "a", profile = "a").applyTo(NavState()))
        assertNull(SavedNav.of(NavState(selected = "a", accountScreen = "a")).profile)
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

    // The list's screens of the whole window opened while a room is open (two panes: the room
    // beside the list): each is the screen, and Back returns to the list, not to the room.

    private fun screenOf(nav: NavState) = ScreenRules.decide(started, nav, listOf("a"), AccountPhase.SignedIn, debug = false)

    private val openers: List<Pair<(NavState) -> NavState, Screen>> = listOf(
        // As AppCore.openDirectory, openSearchAll and openNew change the navigation.
        { n: NavState -> ScreenRules.fromList(n).copy(selected = "a", directory = "a", accountScreen = null, searchAll = null) } to Screen.Directory("a"),
        { n: NavState -> ScreenRules.fromList(n).copy(selected = "a", searchAll = "a", directory = null, accountScreen = null) } to Screen.SearchAll("a"),
        { n: NavState -> ScreenRules.fromList(n).copy(selected = "a", create = OpenNew("a", NewKind.CHANNEL), accountScreen = null, directory = null) } to Screen.New("a", NewKind.CHANNEL),
    )

    @Test
    fun theListsWholeWindowScreensOpenedBesideARoomReturnToTheList() {
        val room = OpenRoom("a", "R")
        val beside = listOf(
            NavState(selected = "a", room = room),
            NavState(selected = "a", room = room, thread = OpenThread("a", "R", "T")),
            NavState(selected = "a", room = room, threadList = OpenThreadList("a", "R")),
            NavState(selected = "a", room = room, search = OpenSearch("a", "R")),
            NavState(selected = "a", room = room, panels = OpenPanels("a", "R", listOf(PanelKind.MEMBERS))),
            NavState(selected = "a", room = room, below = listOf(RoomLayer(OpenRoom("a", "Q")))),
            // A room opened from a hit of search everywhere or from the directory: that screen under it.
            NavState(selected = "a", room = room, searchAll = "a"),
            NavState(selected = "a", room = room, directory = "a"),
        ).map { ScreenRules.normal(it) }
        for (nav in beside) {
            assertTrue("$nav", screenOf(nav) !is Screen.Home)
            for ((open, expected) in openers) {
                val opened = ScreenRules.normal(open(nav))
                assertEquals("$nav", expected, screenOf(opened))
                val back = ScreenRules.normal(ScreenRules.back(opened, screenOf(opened))!!)
                assertEquals("$nav", Screen.Home("a"), screenOf(back))
                assertNull(back.room)
                assertTrue(back.below.isEmpty())
            }
        }
        // A row tap and a found row (as AppCore.openRoom and openTarget(fromList = true)) over such a
        // room: the new room, and Back returns to the list, not to the screen the old room came from.
        for (nav in beside) {
            val tapped = ScreenRules.normal(ScreenRules.fromList(nav).copy(selected = "a", room = OpenRoom("a", "Q"), accountScreen = null))
            assertEquals("$nav", Screen.Room("a", "Q"), screenOf(tapped))
            assertEquals("$nav", Screen.Home("a"), screenOf(ScreenRules.normal(ScreenRules.back(tapped, screenOf(tapped))!!)))
            val opening = OpenTarget("a", AppTarget.Room("Q"), "Q", 1)
            val found = ScreenRules.normal(ScreenRules.opening(ScreenRules.fromList(nav), opening, over = false))
            assertEquals("$nav", Screen.Opening("a", opening), screenOf(found))
            assertEquals("$nav", Screen.Home("a"), screenOf(ScreenRules.normal(ScreenRules.back(found, screenOf(found))!!)))
            val landed = ScreenRules.normal(ScreenRules.opened(found, opening, "Q"))
            assertEquals("$nav", Screen.Room("a", "Q"), screenOf(landed))
            assertEquals("$nav", Screen.Home("a"), screenOf(ScreenRules.normal(ScreenRules.back(landed, screenOf(landed))!!)))
        }
        // What fromList keeps: the account, its other screens' state.
        val nav = NavState(selected = "a", room = room, accountScreen = "a")
        assertEquals("a", ScreenRules.fromList(nav).selected)
        assertEquals("a", ScreenRules.fromList(nav).accountScreen)
        // And a workspace's whole-window screens that nothing sits over: another workspace's, and
        // the selected one's under its account screen (no room, no open).
        val other = NavState(selected = "b", searchAll = "a", directory = "a", create = OpenNew("a", NewKind.CHANNEL))
        assertEquals(other, ScreenRules.fromList(other))
        val account = NavState(selected = "a", accountScreen = "a", create = OpenNew("a", NewKind.CHANNEL))
        assertEquals(account.create, ScreenRules.fromList(account).create)
    }

    @Test
    fun theListsOpenersDropTheRoomFirst() {
        val core = java.io.File(listOf("src/main", "app/src/main").first { java.io.File(it).isDirectory }, "kotlin/io/github/sokolcloud/rustket/app/AppCore.kt")
        val text = SourceGuard.stripComments(core.readText())
        assertTrue(text.contains("updateNav { ScreenRules.fromList(it).copy(selected = serverId, directory = serverId, accountScreen = null, searchAll = null) }"))
        assertTrue(text.contains("updateNav { ScreenRules.fromList(it).copy(selected = serverId, searchAll = serverId, directory = null, accountScreen = null) }"))
        assertTrue(text.contains("updateNav { ScreenRules.fromList(it).copy(selected = serverId, create = OpenNew(serverId, kind), accountScreen = null, directory = null) }"))
        assertTrue(text.contains("updateNav { ScreenRules.fromList(it).copy(selected = serverId, room = OpenRoom(serverId, row.rid), accountScreen = null) }"))
        assertTrue(text.contains("updateNav { ScreenRules.opening(if (fromList) ScreenRules.fromList(it) else it, opening, over) }"))
        // Back and the list's opens ask the same holds.
        assertTrue(text.contains("fun backFrom(screen: Screen) {\n        if (holdsLeave(screen)) return\n        back(screen)"))
        assertTrue(text.contains("fun holdsLeave(screen: Screen): Boolean = LeaveRules.holds("))
    }

    @Test
    fun leavingAScreenWaitsForItsOwnQuestionOnly() {
        val room = OpenRoom("a", "R")
        val thread = OpenThread("a", "R", "T")
        val asked = ArrayList<String>()
        // A fake of each form: it holds (its question is up, or a save runs) and says it was asked.
        fun holds(screen: Screen, holding: String?) = LeaveRules.holds(
            screen,
            room = { asked += "room $it"; holding == "room" },
            thread = { asked += "thread $it"; holding == "thread" },
            settings = { asked += "settings $it"; holding == "settings" },
            profile = { asked += "profile $it"; holding == "profile" },
        )
        assertTrue(holds(Screen.Room("a", "R"), "room"))
        assertEquals(listOf("room $room"), asked)
        assertFalse(holds(Screen.Room("a", "R"), null))
        asked.clear()
        val threadScreen = screenOf(ScreenRules.normal(NavState(selected = "a", room = room, thread = thread)))
        assertTrue("$threadScreen", holds(threadScreen, "thread"))
        assertEquals(listOf("thread $thread"), asked)
        asked.clear()
        val edit = screenOf(ScreenRules.normal(NavState(selected = "a", room = room, panels = OpenPanels("a", "R", listOf(PanelKind.EDIT)))))
        assertTrue("$edit", holds(edit, "settings"))
        assertEquals(listOf("settings $room"), asked)
        asked.clear()
        val members = screenOf(ScreenRules.normal(NavState(selected = "a", room = room, panels = OpenPanels("a", "R", listOf(PanelKind.MEMBERS)))))
        assertFalse(holds(members, "settings"))
        assertTrue(asked.isEmpty())
        assertTrue(holds(Screen.Profile("a"), "profile"))
        assertEquals(listOf("profile a"), asked)
        asked.clear()
        // A form of another screen never holds this one.
        assertFalse(holds(Screen.Room("a", "R"), "settings"))
        assertFalse(holds(Screen.Home("a"), "room"))
        assertFalse(holds(Screen.Directory("a"), "room"))
    }
}
