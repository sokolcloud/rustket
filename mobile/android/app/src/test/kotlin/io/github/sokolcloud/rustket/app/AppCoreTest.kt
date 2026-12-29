package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.Rustket
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore] over a real `Rustket` and one server on the REST stub: what its login calls,
 * links and sign-out leave on the screens' flows. The stub's WebSocket answers 404, so a
 * signed-in account has no session (see SignedInTest).
 */
class AppCoreTest {
    private var stub: RestStub? = null
    private var rustket: Rustket? = null
    private lateinit var core: AppCore
    private lateinit var entry: AccountEntry
    private val s get() = checkNotNull(stub)
    private val logins = java.util.concurrent.ConcurrentLinkedQueue<RestStub.Reply>()

    @Before
    fun start() = runBlocking<Unit> {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        stub = RestStub().apply {
            route("POST", "/api/v1/login") { logins.poll() ?: RestStub.Reply.fixture(200, "login_success.json") }
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs())
        rustket = r
        core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {})
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        entry = core.accounts.value.single()
        entry.timed.await("signed out with options") {
            it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null
        }
    }

    @After
    fun stop() {
        try {
            rustket?.close()
        } finally {
            stub?.close()
        }
    }

    private suspend fun idle() = entry.inFlight.await("no login call in flight") { it == 0 }

    private suspend fun signIn() {
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        idle()
    }

    @Test
    fun theReadingRuleIsTheCoresAndChangesAtOnce() = runBlocking<Unit> {
        // Read at the start: the desktop's default, the first unread must be seen.
        assertEquals(false, core.markReadOnOpen.value)
        core.setMarkReadOnOpen(true)
        assertEquals(true, core.markReadOnOpen.value)
        withTimeout(5_000) { while (!checkNotNull(rustket).markReadOnOpen()) kotlinx.coroutines.delay(10) }
        core.setMarkReadOnOpen(false)
        withTimeout(5_000) { while (checkNotNull(rustket).markReadOnOpen()) kotlinx.coroutines.delay(10) }
    }

    @Test
    fun theAccountKnowsItsServersVersion() = runBlocking<Unit> {
        // The probe's version (the stub's `/api/info`) while signed out, read with the states.
        entry.infoFlow.await("the version") { it.serverVersion != null }
        assertEquals(checkNotNull(rustket).serverInfo(s.url).version, entry.info.serverVersion)
        // The server was upgraded: the options fetched again bring its new version with a state
        // of the same phase (a new site name), and the account screen reads it.
        s.route("GET", "/api/info", RestStub.Reply.json(200, """{"version":"9.1","success":true}"""))
        s.route(
            "GET",
            "/api/v1/settings.public",
            RestStub.Reply.json(
                200,
                """{"settings":[{"_id":"Site_Name","value":"Upgraded"},""" +
                    """{"_id":"Accounts_ShowFormLogin","value":true}],""" +
                    """"count":2,"offset":0,"total":2,"success":true}""",
            ),
        )
        core.reloadLoginOptions(entry.serverId)
        entry.infoFlow.await("the new version") { it.serverVersion == "9.1" }
    }

    @Test
    fun aWrongPasswordShowsOnTheLoginScreenAndASignInClearsIt() = runBlocking<Unit> {
        logins += RestStub.Reply.fixture(401, "login_unauthorized.json")
        core.loginPassword(entry.serverId, "alice", "wrong")
        val error = entry.error.await("the call's error") { it != null }
        assertEquals("errors.unauthorized", error?.key)
        idle()
        signIn()
        entry.error.await("cleared") { it == null }
    }

    @Test
    fun theSavedUserIsKnownAfterASignIn() = runBlocking<Unit> {
        assertNull(entry.info.username)
        signIn()
        withTimeout(10_000) { entry.infoFlow.first { it.username == "alice" } }
    }

    @Test
    fun reloadingTheOptionsDoesNotTellItsErrorTwice() = runBlocking<Unit> {
        signIn()
        // The options fetched after the sign-out fail.
        s.route("GET", "/api/v1/settings.oauth", RestStub.Reply.json(500, """{"success":false}"""))
        s.route("GET", "/api/v1/settings.public", RestStub.Reply.json(500, """{"success":false}"""))
        s.route("GET", "/api/info", RestStub.Reply.json(500, """{"success":false}"""))
        core.logout(entry.serverId)
        entry.timed.await("the options failed") { it.snapshot.login?.optionsError != null }
        core.reloadLoginOptions(entry.serverId)
        idle()
        assertNotNull(entry.timed.value.snapshot.login?.optionsError)
        // The state's options_error says it; the call's error is not shown beside it.
        assertNull(entry.error.value)
        assertEquals(1, entry.optionsFailures.value)
    }

    @Test
    fun aReloadOfTheOptionsThatWorksIsNoFailure() = runBlocking<Unit> {
        core.reloadLoginOptions(entry.serverId)
        idle()
        assertNotNull(entry.timed.value.snapshot.login?.options)
        assertEquals(0, entry.optionsFailures.value)
    }

    @Test
    fun aSecondLogoutTellsNoFalseRevokeFailure() = runBlocking<Unit> {
        signIn()
        core.logout(entry.serverId)
        core.logout(entry.serverId) // a double tap: ignored while the first runs
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        entry.signingOut.await("logout answered") { !it }
        core.logout(entry.serverId) // signed out already: NotSignedIn
        entry.signingOut.await("logout answered") { !it }
        assertEquals(1, s.requestsTo("POST", "/api/v1/logout").size)
        assertTrue(core.messages.value.toString(), core.messages.value.isEmpty())
    }

    @Test
    fun aRevokeTheServerDidNotConfirmIsTold() = runBlocking<Unit> {
        signIn()
        s.route("POST", "/api/v1/logout", RestStub.Reply.json(500, """{"success":false}"""))
        core.logout(entry.serverId)
        val messages = core.messages.await("a message") { it.isNotEmpty() }
        assertEquals("app.revoke_failed", messages.single().text.key)
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
    }

    @Test
    fun aLinkRefusedForGoodCancelsThePendingBrowserLogin() = runBlocking<Unit> {
        // The account a Token link names cannot be looked up: refused, not transient.
        s.route("GET", "/api/v1/me", RestStub.Reply.fixture(401, "error_not_logged_in.json"))
        core.beginBrowserLogin(entry.serverId, null)
        val open = withTimeout(10_000) { core.browserOpens.first() }
        assertEquals(entry.serverId, open.serverId)
        entry.timed.await("pending") { it.snapshot.login?.browser == BrowserCompletion.DEEP_LINK }
        assertTrue(core.stillOpens(open))
        core.handleLink("rocketchat://auth?host=${s.url}&userId=U1&token=refused-token")
        // The app ends the login the core can no longer finish, and says so.
        entry.timed.await("the login ended") { it.snapshot.login?.browser == null }
        val messages = core.messages.await("a message") { it.isNotEmpty() }
        assertEquals("mobile.link.browser_login_failed", messages.single().text.key)
        s.awaitRequest("GET", "/api/v1/me")
        // The queued URL of the ended login is no longer opened.
        assertFalse(core.stillOpens(open))
    }

    @Test
    fun aSecondTapStartsNoSecondBrowserLogin() = runBlocking<Unit> {
        // Both before the first call has answered, then one from the form that is still drawn.
        core.beginBrowserLogin(entry.serverId, null)
        core.beginBrowserLogin(entry.serverId, null)
        entry.inFlight.await("the calls ended") { it == 0 }
        core.beginBrowserLogin(entry.serverId, null)
        entry.inFlight.await("the calls ended") { it == 0 }
        val open = withTimeout(10_000) { core.browserOpens.first() }
        assertTrue(core.stillOpens(open))
        assertNull(withTimeoutOrNull(500) { core.browserOpens.first() })
        // "Continue from browser" replaces the pending login, and a cancelled one can be started anew.
        core.continueFromBrowser(entry.serverId)
        withTimeout(10_000) { core.browserOpens.first() }
        entry.inFlight.await("the call ended") { it == 0 }
        core.cancelLogin(entry.serverId)
        entry.timed.await("cancelled") { it.snapshot.login?.browser == null }
        core.beginBrowserLogin(entry.serverId, null)
        withTimeout(10_000) { core.browserOpens.first() }
    }

    @Test
    fun aBrowserUrlOpensBeforeItsStateHasArrived() = runBlocking<Unit> {
        val before = entry.timed.value
        core.beginBrowserLogin(entry.serverId, null)
        val open = withTimeout(10_000) { core.browserOpens.first() }
        // As the activity does: checked at once, whether or not the state has come yet.
        assertTrue(core.stillOpens(open))
        // The state that shows the login reaches the app on the callback thread, later than
        // the call's answer. Until then the app holds the one from before the login.
        entry.timed.await("pending") { it.snapshot.login?.browser != null }
        setState(entry) { before.snapshot }
        assertTrue(core.stillOpens(open))
    }

    @Test
    fun aQueuedBrowserUrlOfACancelledLoginIsNotOpened() = runBlocking<Unit> {
        core.beginBrowserLogin(entry.serverId, null)
        val open = withTimeout(10_000) { core.browserOpens.first() }
        entry.timed.await("pending") { it.snapshot.login?.browser != null }
        core.cancelLogin(entry.serverId)
        entry.timed.await("cancelled") { it.snapshot.login?.browser == null }
        assertFalse(core.stillOpens(open))
    }

    @Test
    fun removingTheServerEndsItsEntry() = runBlocking<Unit> {
        core.removeServer(entry.serverId)
        core.accounts.await("removed") { it.isEmpty() }
        assertTrue(rustket!!.accounts().isEmpty())
    }

    @Test
    fun removingAWorkspaceThatWasNotSignedInClosesItsNotices() = runBlocking<Unit> {
        // Never signed in: no sign-out closes the account screen, only the removal can.
        val id = entry.serverId
        core.openAccountScreen(id)
        core.openNotices(id)
        assertEquals(id, core.nav.value.notices)
        core.removeServer(id)
        core.accounts.await("removed") { it.isEmpty() }
        core.nav.await("the notices closed") { it.notices == null }
    }
}
