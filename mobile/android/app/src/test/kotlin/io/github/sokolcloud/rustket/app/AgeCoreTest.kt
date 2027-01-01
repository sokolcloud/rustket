package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.UploadsSummary
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** What the age check's answer does to the app ([AppCore]), over a real `Rustket`. */
class AgeCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val age = FakeAge()
    private val hold = FakeHold()
    private val platform = FakePush()
    private val pushCalls = FakePushCalls()

    /** What the facade kept of the uploads an earlier process was at, and how often it was asked. */
    private val cut = CopyOnWriteArrayList<CutUpload>()
    private val cutAsked = AtomicInteger()

    private val startCalls = object : StartCalls by StartCalls.FFI {
        override suspend fun takeCutUploads(account: Account): List<CutUpload> =
            cut.toList().also { cut.clear() }.also { cutAsked.incrementAndGet() }
    }

    private class Life(rustket: Rustket) : LifeCalls {
        val calls = CopyOnWriteArrayList<String>()
        private val real = LifeCalls.of(rustket)

        override fun beginSuspended() = real.beginSuspended()

        override suspend fun start() = real.start()

        override suspend fun suspend() {
            calls += "suspend"
            real.suspend()
        }

        override fun resume() {
            calls += "resume"
            real.resume()
        }

        override suspend fun secretsStatus(): SecretsBackend {
            return real.secretsStatus()
        }
    }

    private lateinit var life: Life

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            scope.cancel()
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
        // No line tells the answer.
        for (line in logs) assertFalse(line, Regex("(?i)\\bage\\b(?! check failed)|closed|mandatory|adult|confirm").containsMatchIn(line))
    }

    private suspend fun core(acceptTerms: Boolean = true, ageWaitMs: Long = 60_000): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs(acceptTerms = acceptTerms)).also { rustkets += it }
        life = Life(r)
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            lifeCalls = life,
            push = platform,
            pushCalls = pushCalls,
            uploadHold = hold,
            startCalls = startCalls,
            ageCalls = age,
            ageWaitMs = ageWaitMs,
        )
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    /** Open, with alice signed in. */
    private suspend fun signedIn(): Pair<AppCore, String> {
        age.mandatory = { false }
        val core = core()
        core.toForeground()
        waitUntil("resumed") { "resume" in life.calls }
        val id = signInOn(core, signInStub().also { stubs += it })
        return core to id
    }

    private fun close(core: AppCore) {
        age.mandatory = { true }
        checked(core, "closed") { it.closed != null }
    }

    private fun open(core: AppCore) {
        age.mandatory = { false }
        checked(core, "open") { it.closed == null }
    }

    /**
     * Asks until [answer] is there and the check has ended: a request while a check runs is that
     * check ([AgeModel]), which may have read the answer from before.
     */
    private fun checked(core: AppCore, what: String, answer: (AgeState) -> Boolean) {
        core.checkAge()
        waitUntil(what) { core.age.value.let { answer(it) && !it.checking }.also { if (!it) core.checkAge() } }
    }

    /** A share under way ends with the app's closing; one that comes to the closed app is not kept, and its page says why. */
    @Test
    fun theClosedAppTakesNoShare() = runBlocking<Unit> {
        val (core, _) = signedIn()
        core.takeShare(SharedContent("words", false, emptyList(), 0, false))
        core.nav.await("the page") { it.pick?.shared != null }
        close(core)
        core.nav.await("the page left") { it.pick == null }
        core.takeShare(SharedContent("words", false, emptyList(), 0, false))
        assertEquals(1, core.outsideDropped.get())
        assertTrue(core.messages.value.none { it.text.key.startsWith("mobile.share_in") })
        open(core)
        assertNull(core.nav.value.pick)
    }

    private fun screen(core: AppCore, phase: AccountPhase?): Screen =
        ScreenRules.decide(core.lifecycle.state.value, core.nav.value, core.accounts.value.map { it.serverId }, phase, false, core.terms.value.pending, core.age.value.closed)

    @Test
    fun closingSuspendsOnceAndOpeningResumesOnce() = runBlocking<Unit> {
        val (core, id) = signedIn()
        val entry = core.accounts.value.single()
        core.openAccountScreen(id)
        val nav = core.nav.await("the account screen") { it.accountScreen == id }
        close(core)
        entry.timed.await("suspended") { it.snapshot.phase == AccountPhase.Suspended }
        assertEquals(listOf("resume", "suspend"), life.calls.toList())
        assertEquals(Screen.AgeClosed(AgeReason.ADULTS), screen(core, AccountPhase.Suspended))
        // Away and back: still held.
        core.toBackground()
        waitUntil("left") { life.calls.size == 3 }
        core.toForeground()
        waitUntil("asked again") { age.attempts == 3 }
        core.age.await("checked") { !it.checking }
        open(core)
        entry.timed.await("signed in, as before") { it.snapshot.phase == AccountPhase.SignedIn }
        core.toBackground()
        waitUntil("left again") { life.calls.size == 5 }
        assertEquals(listOf("resume", "suspend", "suspend", "resume", "suspend"), life.calls.toList())
        // What was open is still there.
        assertEquals(nav, core.nav.value)
    }

    @Test
    fun nothingFromOutsideGetsIn() = runBlocking<Unit> {
        val (core, id) = signedIn()
        core.openAccountScreen(id)
        val nav = core.nav.await("the account screen") { it.accountScreen == id }
        close(core)
        core.handleLink("rocketchat://room?host=chat.example.com&rid=R1")
        core.openPush(PushTap.ACTION, id, null, null)
        assertEquals(2, core.outsideDropped.get())
        assertEquals(0, core.linksTaken.get())
        assertEquals(nav, core.nav.value)
        open(core)
        core.openPush(PushTap.ACTION, id, null, null)
        core.nav.await("the tap's list") { it.accountScreen == null }
        assertEquals(2, core.outsideDropped.get())
    }

    @Test
    fun noTokenAndNoNotificationWhileClosed() = runBlocking<Unit> {
        val (core, id) = signedIn()
        waitUntil("the token given") { pushCalls.given.size == 1 }
        pushCalls.answer = { note(account = id) }
        core.toBackground()
        core.pushArrived(mapOf("a" to "b"), 0)
        waitUntil("shown") { platform.shelf.activeTags().isNotEmpty() }
        core.toForeground()
        close(core)
        waitUntil("no notification") { platform.shelf.activeTags().isEmpty() }
        waitUntil("the token deleted") { pushCalls.clears.get() > 0 && !platform.prefs.mayHoldToken() && !platform.prefs.clearPending() }
        assertTrue(platform.fakeMessaging.deletes.get() > 0)
        val given = pushCalls.given.size
        // The person's switch is not touched.
        assertTrue(core.appSettings.value.notifications)
        // A push still on its way.
        val shown = platform.shown.size
        core.toBackground()
        core.pushArrived(mapOf("a" to "b"), 0)
        waitUntil("handled") { logs.any { "not shown" in it } }
        assertEquals(shown, platform.shown.size)
        // Open: a token again.
        core.toForeground()
        // A window in which nothing may happen (the return asks for a token as always).
        Thread.sleep(300)
        assertEquals(given, pushCalls.given.size)
        open(core)
        waitUntil("a token again") { pushCalls.given.size > given }
    }

    private class Beside(override val serverId: String) : UploadSource {
        val cancels = AtomicInteger()

        override fun summary() = UploadsSummary(1u, 0u, 9u, 0u, null)

        override suspend fun cancel() {
            cancels.incrementAndGet()
        }
    }

    @Test
    fun closingLetsTheUploadsGoAndCancelsNone() = runBlocking<Unit> {
        val (core, id) = signedIn()
        val files = Beside(id).also(core.uploads::accountOpened)
        core.uploads.accountActive(files, 1)
        assertTrue(core.uploads.held)
        close(core)
        assertFalse(core.uploads.held)
        assertEquals(1, hold.count("end"))
        core.uploads.accountActive(files, 2)
        core.toBackground()
        assertEquals(1, hold.count("begin"))
        core.toForeground()
        open(core)
        waitUntil("held again") { core.uploads.held }
        assertEquals(0, files.cancels.get())
        assertEquals(0, core.uploads.cancels)
    }

    @Test
    fun theTermsAndTheAgeHoldTogether() = runBlocking<Unit> {
        // The terms are accepted first, then the age opens.
        val first = core(acceptTerms = false)
        first.toForeground()
        first.age.await("closed") { it.closed != null && !it.checking }
        // The age comes before the terms.
        assertEquals(Screen.AgeClosed(AgeReason.ADULTS), screen(first, null))
        first.acceptTerms()
        first.terms.await("accepted") { !it.pending }
        first.toBackground()
        waitUntil("left") { life.calls.size == 1 }
        first.toForeground()
        open(first)
        waitUntil("resumed") { life.calls.toList() == listOf("suspend", "resume") }

        // The age opens first, then the terms are accepted.
        age.mandatory = { true }
        val second = core(acceptTerms = false)
        second.toForeground()
        second.age.await("closed") { it.closed != null && !it.checking }
        open(second)
        assertEquals(Screen.Terms, screen(second, null))
        second.toBackground()
        waitUntil("left") { life.calls.size == 1 }
        second.toForeground()
        second.acceptTerms()
        waitUntil("resumed") { life.calls.toList() == listOf("suspend", "resume") }
    }

    @Test
    fun theFirstAnswerComesBeforeTheToken() = runBlocking<Unit> {
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        savedSignIn(signInStub().also { stubs += it }, dirs, store)
        suspend fun start(ageWaitMs: Long): AppCore {
            val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
            life = Life(r)
            val core = AppCore(
                r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it }, lifeCalls = life,
                push = platform, pushCalls = pushCalls, ageCalls = age, ageWaitMs = ageWaitMs,
            )
            core.toForeground()
            core.launch()
            core.lifecycle.state.await("started") { it == StartState.Started }
            return core
        }
        val answer = CompletableDeferred<Boolean>()
        age.mandatory = { answer.await() }
        val core = start(60_000)
        waitUntil("asked") { age.attempts == 1 }
        // A window in which nothing may happen (the token flow answers well within it).
        Thread.sleep(500)
        assertEquals(0, platform.fakeMessaging.tokens.get())
        answer.complete(true)
        core.age.await("closed") { it.closed != null && !it.checking }
        Thread.sleep(300)
        assertEquals(0, platform.fakeMessaging.tokens.get())
        rustkets.last().let { it.suspend(); it.close(); rustkets -= it }

        // One that does not come is waited for only so long.
        age.mandatory = { awaitCancellation() }
        start(300)
        waitUntil("a token all the same") { platform.fakeMessaging.tokens.get() == 1 }
    }

    @Test
    fun anAskForThePermissionWaitsUntilTheAppIsOpen() = runBlocking<Unit> {
        platform.mayAskNow = true
        val asks = AtomicInteger()
        age.mandatory = { false }
        val core = core()
        core.toForeground()
        signInOn(core, signInStub().also { stubs += it })
        // The ask lies in its channel; the activity is back only when the app is closed.
        close(core)
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        Thread.sleep(300)
        assertEquals(0, asks.get())
        open(core)
        waitUntil("asked") { asks.get() == 1 }
    }

    /** The activity that was to take it stops while the app is closed: the next one gets it. */
    @Test
    fun anAskHeldBackOutlivesItsActivity() = runBlocking<Unit> {
        platform.mayAskNow = true
        val asks = AtomicInteger()
        val (core, _) = signedIn()
        close(core)
        val first = scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        // Long enough for it to take the ask out of the channel.
        Thread.sleep(300)
        first.cancelAndJoin()
        open(core)
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        waitUntil("asked") { asks.get() == 1 }
    }

    @Test
    fun noNoticeWhileClosed() = runBlocking<Unit> {
        val (core, _) = signedIn()
        waitUntil("the token given") { pushCalls.given.size == 1 }
        core.toBackground()
        // Open, it is shown: somebody here gets pushes.
        core.pushesDropped()
        waitUntil("shown") { platform.shown.size == 1 }
        core.toForeground()
        close(core)
        core.toBackground()
        core.pushesDropped()
        waitUntil("decided") { logs.count { it.startsWith("push notice ${PushNotice.MISSED.name}") } == 2 }
        pushCalls.answer = { throw IllegalStateException() }
        core.pushArrived(mapOf("a" to "b"), 0)
        waitUntil("decided too") { logs.count { it.startsWith("push notice") } == 3 }
        assertEquals(1, platform.shown.size)
    }

    @Test
    fun noFurtherAttemptOnceTheAppIsLeft() = runBlocking<Unit> {
        age.mandatory = { throw AgeFailure("NETWORK_ERROR", retryable = true) }
        val core = core()
        core.toForeground()
        waitUntil("failed") { logs.any { "NETWORK_ERROR" in it } }
        core.toBackground()
        // Longer than the pause before the second attempt, which may not come.
        Thread.sleep(AgeRules.PAUSES_MS.first() + 1_000)
        assertEquals(1, age.attempts)
    }

    /** A clear that was cut off: a process without an activity makes no token before the app is opened. */
    @Test
    fun aCutOffClearWaitsForTheActivity() = runBlocking<Unit> {
        age.mandatory = { true }
        platform.prefs.setMayHoldToken(true)
        platform.prefs.setClearPending(true)
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        savedSignIn(signInStub().also { stubs += it }, dirs, store)
        val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = AppCore(
            r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it },
            push = platform, pushCalls = pushCalls, ageCalls = age,
        )
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        // Longer than an activity is waited for otherwise.
        Thread.sleep(AppCore.ACTIVITY_WAIT_MS + 1_500)
        assertEquals(0, platform.fakeMessaging.tokens.get())
        assertTrue(platform.prefs.clearPending())
        core.toForeground()
        core.age.await("closed") { it.closed != null && !it.checking }
        waitUntil("cleared") { !platform.prefs.clearPending() && !platform.prefs.mayHoldToken() }
        assertEquals(0, platform.fakeMessaging.tokens.get())
        assertTrue(platform.fakeMessaging.deletes.get() > 0)
    }

    /** The closed app shows no message, and the facade says it only once. */
    @Test
    fun cutOffFilesAreToldOnceTheAppIsOpen() = runBlocking<Unit> {
        cut += CutUpload("r1", null, "general", "plan.pdf")
        val first = CompletableDeferred<Boolean>()
        age.mandatory = { first.await() }
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        savedSignIn(signInStub().also { stubs += it }, dirs, store)
        val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = AppCore(
            r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it },
            startCalls = startCalls, ageCalls = age, ageWaitMs = 60_000,
        )
        core.launch()
        core.accounts.await("restored") { it.size == 1 }
        core.toForeground()
        // Neither before the first answer nor while closed.
        Thread.sleep(500)
        assertEquals("asked before the answer", 0, cutAsked.get())
        first.complete(true)
        core.age.await("closed") { it.closed != null && !it.checking }
        Thread.sleep(500)
        assertEquals("asked while closed", 0, cutAsked.get())
        open(core)
        waitUntil("asked") { cutAsked.get() == 1 }
        core.messages.await("told") { it.isNotEmpty() }
    }

    @Test
    fun anotherInstallationIsLeftAlone() = runBlocking<Unit> {
        age.store = false
        val core = core()
        core.toForeground()
        waitUntil("resumed") { "resume" in life.calls }
        signInOn(core, signInStub().also { stubs += it })
        waitUntil("the token given") { pushCalls.given.size == 1 }
        core.checkAge()
        assertEquals(emptyList<String>(), age.said)
        assertFalse(core.age.value.checking)
    }
}
