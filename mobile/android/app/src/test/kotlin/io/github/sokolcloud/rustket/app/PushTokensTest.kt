package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The device token's way into the facade ([PushTokens]): asked and given only when the core has
 * started, the build has a project, the switch is on, an account is signed in and the system
 * allows notifications; again at each check and with each new token; cleared and deleted at
 * Firebase, with the installation, when one of these stops holding. Nothing touches Firebase
 * while a condition is missing and nothing may be held there. The token never reaches the log.
 */
class PushTokensTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val messaging = FakeMessaging()
    private val calls = FakePushCalls()
    private val prefs = MemoryPrefs()
    private val logs = CopyOnWriteArrayList<String>()

    /** The text of each event the flow handled. */
    private val traced = CopyOnWriteArrayList<String>()

    @Volatile private var allowed = true

    /** Whether an account is signed in; null: not known yet. */
    @Volatile private var someone: Boolean? = true

    /** Each event after the start reads whether notifications are allowed once (unless the switch is off). */
    private val reads = java.util.concurrent.atomic.AtomicInteger()

    @After
    fun stop() {
        scope.cancel()
        timed.cancel()
        for (l in logs) assertFalse(l, l.contains(MARKER_TOKEN))
        assertPushLogsPlain(logs)
    }

    @Volatile private var delivers = true

    /** For the tests in which a Firebase call hangs. */
    private val time = HandTime()
    private val timed = CoroutineScope(SupervisorJob() + time)

    private fun tokens(configured: Boolean = true, on: CoroutineScope = scope) =
        PushTokens(
            on,
            configured,
            {
                reads.incrementAndGet()
                allowed
            },
            { someone },
            { messaging },
            calls,
            prefs,
            delivers = { delivers },
            trace = { traced += it.toString() },
        ) { logs += it }

    /** The hung call's caller gives it up: the wait runs out, and the flow says so. */
    private fun giveUp() {
        waitUntil("a call waited for") { messaging.hanging && time.waiting == 1 }
        runOut()
    }

    private fun runOut() {
        val before = logs.count { it.contains("FirebaseTimeout") }
        time.runOut()
        waitUntil("the timeout logged") { logs.count { it.contains("FirebaseTimeout") } == before + 1 }
    }

    /** A flow on [timed] whose first token call hangs and was given up. */
    private fun givenUpToken(): PushTokens {
        messaging.next = Misstep.HANG
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        giveUp()
        assertTrue(calls.given.isEmpty())
        return t
    }

    private fun assertNothingHeld() {
        assertEquals("installations at Google", emptySet<Int>(), messaging.atGoogle.toSet())
        assertEquals(false, prefs.held)
        assertFalse(prefs.pending)
    }

    /** A sign-out its server confirmed changes nothing; one it did not replaces the token, once, and the rest register the new one. */
    @Test
    fun aSignOutThatWasNotConfirmedReplacesTheToken() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("given") { calls.given.size == 1 }
        val confirmed = t.leaving()
        assertTrue("marked before it begins", prefs.renew)
        confirmed(true)
        assertFalse(prefs.renew)
        t.accountsChanged()
        val left = t.leaving()
        t.leaving()(true)
        assertTrue("the other one still runs", prefs.renew)
        messaging.token = "$MARKER_TOKEN-2"
        left(false)
        waitUntil("the new one given") { calls.given.size == 2 }
        assertEquals(listOf("token", "delete", "installation", "token"), messaging.order.toList())
        assertEquals("$MARKER_TOKEN-2", calls.given.last())
        assertFalse(prefs.renew)
        // Asked for no more: a check gives the same again.
        t.check()
        waitUntil("given again") { calls.given.size == 3 }
        assertEquals(1, messaging.deletes.get())
    }

    /** Without Firebase the mark stays, over the process too, until both deletes succeeded. */
    @Test
    fun aTokenThatCouldNotBeReplacedIsReplacedAtTheNextStart() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("given") { calls.given.size == 1 }
        messaging.failNextInstallationDelete = true
        t.leaving()(false)
        waitUntil("the failure") { logs.any { "IOException" in it } }
        assertTrue(prefs.renew)
        assertEquals("the old one is not given again", 1, calls.given.size)
        val next = tokens()
        next.switch(true)
        next.started()
        waitUntil("given by the next process") { calls.given.size == 2 }
        assertEquals(2, messaging.deletes.get())
        assertFalse(prefs.renew)
    }

    /** The last account left: the token is deleted, and with it what was owed. */
    @Test
    fun theLastSignOutDeletesTheToken() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("given") { calls.given.size == 1 }
        someone = false
        t.leaving()(false)
        waitUntil("cleared") { prefs.held == false }
        assertFalse(prefs.renew)
        assertNothingHeld()
        t.leaving()(false)
        assertFalse("nothing is held", prefs.renew)
    }

    @Test
    fun aTokenIsGivenOnceEverythingHolds() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
        assertEquals(1, messaging.tokens.get())
        // Each return to the foreground asks again.
        t.check()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(0, calls.clears.get())
        assertEquals(0, messaging.deletes.get())
    }

    @Test
    fun nothingIsAskedBeforeTheStart() {
        val t = tokens()
        t.switch(true)
        t.check()
        t.newToken()
        // The start, the one condition missing so far: only then is the token asked.
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, messaging.tokens.get())
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
    }

    @Test
    fun nothingIsAskedWhileTheSwitchIsOff() {
        prefs.held = false
        val t = tokens()
        t.switch(false)
        t.started()
        t.check()
        waitUntil("all handled") { traced.size == 3 }
        // Firebase reports a token all the same: cleared, never given.
        t.newToken()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        t.switch(true)
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
        assertEquals(listOf("delete", "installation", "token"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun nothingTouchesFirebaseWithoutAProject() {
        val t = tokens(configured = false)
        t.switch(true)
        t.started()
        t.check()
        t.newToken()
        t.switch(false)
        // A window in which nothing may happen.
        Thread.sleep(300)
        assertEquals(0, messaging.tokens.get())
        assertEquals(0, messaging.deletes.get())
        assertTrue(calls.given.isEmpty())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun blockedAtTheStartClearsOnceAndAsksNothing() {
        allowed = false
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("cleared and deleted") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        t.check()
        t.newToken()
        // The check did nothing more; the token Firebase reported is cleared.
        waitUntil("cleared again") { logs.count { it == "push token cleared" } == 2 }
        assertEquals(3, reads.get())
        assertEquals(0, messaging.tokens.get())
        assertTrue(calls.given.isEmpty())
        // Allowed again (the person said yes): asked and given.
        allowed = true
        t.check()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, messaging.tokens.get())
        assertEquals(2, messaging.deletes.get())
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
    }

    @Test
    fun switchingOffClearsAndDeletesAtFirebase() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        // Again on: a token again.
        t.switch(true)
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun aBlockBySystemAfterATokenClearsIt() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        allowed = false
        t.check()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        // A further check while blocked clears nothing more.
        t.check()
        waitUntil("handled") { reads.get() == 3 }
        // Firebase reports a token: not given, cleared at once.
        t.newToken()
        waitUntil("cleared again") { logs.count { it == "push token cleared" } == 2 }
        assertEquals(2, calls.clears.get())
        // Nothing is held: off and on again while blocked clears nothing.
        t.switch(false)
        t.switch(true)
        waitUntil("all handled") { reads.get() == 5 }
        assertEquals(1, calls.given.size)
        assertEquals(2, calls.clears.get())
        allowed = true
        t.check()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(2, calls.clears.get())
        assertEquals(2, messaging.deletes.get())
    }

    @Test
    fun aNewTokenIsGivenWhileWanted() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.token = "$MARKER_TOKEN-2"
        t.newToken()
        waitUntil("the new one given") { calls.given.size == 2 }
        assertEquals("$MARKER_TOKEN-2", calls.given[1])
        assertEquals(listOf("token", "token"), messaging.order.toList())
    }

    @Test
    fun aReportWhoseTokenAGivenUpCallMadeAndAClearDeletedGivesTheCurrentOne() {
        val t = givenUpToken()
        someone = false
        t.accountsChanged()
        waitUntil("the clear waiting") { calls.clears.get() == 1 && time.waiting == 1 }
        reportedThenDeleted(t)
        assertEquals(listOf("$MARKER_TOKEN-2"), calls.given.toList())
        assertEquals(listOf("token", "delete", "installation", "token"), messaging.order.toList())
        assertOneHeld()
    }

    @Test
    fun aReportWhoseTokenASignOutDeletedGivesTheCurrentOne() {
        // The same with a token call that answers in time.
        messaging.next = Misstep.HANG
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the token call under way") { messaging.hanging }
        someone = false
        t.accountsChanged()
        reportedThenDeleted(t)
        assertEquals(listOf(MARKER_TOKEN, "$MARKER_TOKEN-2"), calls.given.toList())
        assertEquals(listOf("token", "delete", "installation", "token"), messaging.order.toList())
        assertOneHeld()
    }

    /**
     * The hung token call ends and Firebase reports its token behind the queued clear; signed in
     * again while that clear's delete runs. Returns when every event was handled.
     */
    private fun reportedThenDeleted(t: PushTokens) {
        messaging.hangNextDelete = true
        t.newToken()
        messaging.release()
        waitUntil("the delete under way") { messaging.deleteTries.get() == 1 && messaging.hanging }
        messaging.token = "$MARKER_TOKEN-2"
        someone = true
        t.accountsChanged()
        // A last event that does nothing: its trace says that those before it ended.
        t.accountsChanged()
        messaging.release()
        waitUntil("all handled") { traced.size == 6 }
    }

    private fun assertOneHeld() {
        assertEquals("installations at Google", setOf(messaging.onPhone), messaging.atGoogle.toSet())
        assertEquals(1, messaging.atGoogle.size)
        assertEquals(true, prefs.held)
        assertFalse(prefs.pending)
    }

    @Test
    fun aReportDoesNotRepeatAPendingClear() {
        prefs.pending = true
        val t = tokens()
        messaging.failNext = true
        t.switch(true)
        t.started()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(prefs.pending)
        // The start repeated the deletes; the report only asks for the token.
        t.newToken()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf("delete", "installation", "token", "token"), messaging.order.toList())
        assertFalse(prefs.pending)
    }

    @Test
    fun anotherAccountsSignInAsksAgainAfterAFailedCheck() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNext = true
        t.check()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        t.accountsChanged()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(3, messaging.tokens.get())
    }

    @Test
    fun aFirebaseFailureIsLoggedWithoutTheTokenAndTriedAtTheNextCheck() {
        messaging.failNext = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(calls.given.isEmpty())
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
    }

    @Test
    fun aFailedDeleteIsTriedAgainAtTheNextCheck() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextDelete = true
        t.switch(false)
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertEquals(1, messaging.deleteTries.get())
        assertTrue("the clear is still pending", prefs.pending)
        // The next check clears again (one try), and this delete succeeds.
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(2, messaging.deleteTries.get())
        assertEquals(1, messaging.deletes.get())
        assertFalse(prefs.pending)
        // Done: a further check while off touches nothing (a window in which nothing may happen).
        t.check()
        Thread.sleep(300)
        assertEquals(2, messaging.deleteTries.get())
    }

    @Test
    fun aClearCutShortByTheProcessEndIsMadeByTheNextProcess() {
        val first = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val t1 = tokens(on = first)
        t1.switch(true)
        t1.started()
        waitUntil("the token given") { calls.given.size == 1 }
        // Switched off; the process ends before Firebase's delete answers.
        messaging.hangNextDelete = true
        t1.switch(false)
        waitUntil("the delete under way") { messaging.deleteTries.get() == 1 }
        first.cancel()
        assertTrue(prefs.pending)
        // The next process (the same device's values) starts with the switch off: it clears again.
        val t2 = tokens()
        t2.switch(false)
        t2.started()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("no longer pending") { !prefs.pending }
        assertEquals(2, calls.clears.get())
        assertEquals(1, messaging.tokens.get())
    }

    @Test
    fun aPendingClearGoesWhenATokenIsGivenAgain() {
        prefs.pending = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertFalse(prefs.pending)
        // The deletes made again first, then the token.
        assertEquals(listOf("delete", "installation", "token"), messaging.order.toList())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun aFailedTokenThenOffStillClears() {
        messaging.failNext = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(calls.given.isEmpty())
        // An earlier process may have registered the token: the switch from on to off clears.
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        waitUntil("no longer pending") { !prefs.pending }
    }

    @Test
    fun aClearWaitsForAGivenUpTokenCall() {
        val t = givenUpToken()
        // Signed out while the given-up call still runs at Firebase: the delete waits for its end.
        someone = false
        t.accountsChanged()
        waitUntil("the clear waiting") { calls.clears.get() == 1 && time.waiting == 1 }
        assertEquals(listOf("token"), messaging.order.toList())
        // The call registers an installation after all; its answer reaches nobody.
        messaging.release()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        assertTrue(calls.given.isEmpty())
        assertNothingHeld()
    }

    @Test
    fun aClearWhoseWaitRunsOutKeepsItsMarks() {
        val t = givenUpToken()
        someone = false
        t.accountsChanged()
        waitUntil("the clear waiting") { calls.clears.get() == 1 && time.waiting == 1 }
        runOut()
        // Nothing was deleted, and it is known.
        assertEquals(listOf("token"), messaging.order.toList())
        assertTrue(prefs.pending)
        assertTrue(prefs.mayHoldToken())
        // The call ends: an installation is held, until the next check.
        messaging.release()
        waitUntil("registered") { messaging.atGoogle.size == 1 }
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertNothingHeld()
    }

    @Test
    fun aGivenUpInstallationDeleteEndsBeforeTheNextTokenIsAsked() {
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.hangNextInstallationDelete = true
        someone = false
        t.accountsChanged()
        giveUp()
        // Signed in again: nothing is asked while the delete runs.
        someone = true
        t.accountsChanged()
        waitUntil("waiting for it") { time.waiting == 1 }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        messaging.release()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(listOf("token", "delete", "installation", "delete", "installation", "token"), messaging.order.toList())
        // The phone knows the ID Google holds, so the next sign-out deletes it.
        assertEquals(setOf(messaging.onPhone), messaging.atGoogle.toSet())
        someone = false
        t.accountsChanged()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertNothingHeld()
    }

    @Test
    fun aSignOutDuringTheRepeatedDeleteAsksNoToken() {
        prefs.pending = true
        messaging.hangNextDelete = true
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the delete under way") { messaging.hanging }
        someone = false
        t.accountsChanged()
        messaging.release()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation", "delete", "installation"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
        assertNothingHeld()
    }

    @Test
    fun aSignOutDuringTheWaitForAGivenUpCallAsksNoToken() {
        val t = givenUpToken()
        t.check()
        waitUntil("the check waiting") { time.waiting == 1 }
        someone = false
        t.accountsChanged()
        messaging.release()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        assertTrue(calls.given.isEmpty())
        assertNothingHeld()
    }

    @Test
    fun accountsNoLongerKnownAfterTheWaitAskNoToken() {
        val t = givenUpToken()
        t.check()
        waitUntil("the check waiting") { time.waiting == 1 }
        // The last one signed out while another is still being restored.
        someone = null
        t.accountsChanged()
        messaging.release()
        waitUntil("all handled") { traced.size == 4 }
        assertEquals(listOf("token"), messaging.order.toList())
        assertEquals(0, calls.clears.get())
        someone = true
        t.accountsChanged()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf("token", "token"), messaging.order.toList())
    }

    @Test
    fun aCheckQueuedBeforeTheSwitchOffAsksNoToken() {
        messaging.next = Misstep.HANG
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the token call under way") { messaging.hanging }
        t.check()
        t.switch(false)
        messaging.release()
        waitUntil("all handled") { traced.size == 4 && !prefs.pending }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        assertNothingHeld()
    }

    @Test
    fun whereNoPushCanArriveNoTokenIsAskedAndNoneIsCleared() {
        prefs.held = false
        delivers = false
        val t = tokens()
        t.switch(true)
        t.started()
        t.check()
        // Events are traced as they start, so the last one's trace says that those before it ended.
        t.accountsChanged()
        waitUntil("handled") { traced.size == 4 }
        assertUntouched()
        assertEquals("nothing marked", false, prefs.held)
        delivers = true
        t.check()
        waitUntil("the token given") { calls.given.isNotEmpty() }
        // Play services gone for a moment: the token stays.
        delivers = false
        t.check()
        t.check()
        waitUntil("the first handled") { traced.size == 7 }
        assertEquals(0, messaging.deleteTries.get())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun aPendingClearStaysUntilATokenIsGiven() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextDelete = true
        t.switch(false)
        waitUntil("the delete failed") { logs.any { it.contains("IOException") } }
        assertTrue(prefs.pending)
        // On again: the delete made again, but the token call fails; still pending.
        messaging.failNext = true
        t.switch(true)
        waitUntil("the token asked") { messaging.tokens.get() == 2 }
        waitUntil("the token's failure logged") { logs.count { it.contains("IOException") } == 2 }
        assertTrue("dropped without a token given", prefs.pending)
        assertEquals(1, calls.given.size)
        // Off again: cleared.
        t.switch(false)
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "delete", "installation", "token", "delete", "installation"), messaging.order.toList())
        assertFalse(prefs.pending)
    }

    @Test
    fun aPermissionLostAfterAFailedTokenClears() {
        // Blocked at the start of an updated app: its one clear is made.
        allowed = false
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("cleared") { messaging.deletes.get() == 1 }
        // Allowed, but the token call fails; then blocked again: cleared again (an earlier
        // process may have registered the token), though this one gave nothing.
        allowed = true
        messaging.failNext = true
        t.check()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        allowed = false
        t.check()
        waitUntil("deleted at Firebase again") { messaging.deletes.get() == 2 }
        assertEquals(2, calls.clears.get())
        assertTrue(calls.given.isEmpty())
    }

    @Test
    fun aTimedOutDeleteIsMadeAgainBeforeTheNextToken() {
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.hangNextDelete = true
        t.switch(false)
        // The delete's own bound: it fails in time and stays pending.
        giveUp()
        assertTrue(prefs.pending)
        // On again: the late delete ends first, then it is made again before the token.
        t.switch(true)
        waitUntil("waiting for it") { time.waiting == 1 }
        assertEquals(listOf("token", "delete"), messaging.order.toList())
        messaging.release()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(listOf("token", "delete", "delete", "installation", "token"), messaging.order.toList())
        waitUntil("no longer pending") { !prefs.pending }
    }

    @Test
    fun aDeleteThatDoesNotAnswerFailsInTimeAndIsTriedAgain() {
        val t = tokens(on = timed)
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.hangNextDelete = true
        t.switch(false)
        giveUp()
        assertTrue(prefs.pending)
        messaging.release()
        waitUntil("the late delete ended") { messaging.deletes.get() == 1 }
        // It was given up, so it does not count: both deletes are made again.
        assertTrue(prefs.pending)
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "delete", "installation"), messaging.order.toList())
        assertNothingHeld()
    }

    @Test
    fun aSwitchOffIsMarkedBeforeItsEventIsHandled() {
        // A process whose flow never gets to its events (it ends first).
        val gone = CoroutineScope(SupervisorJob() + Dispatchers.Default).apply { cancel() }
        val t1 = tokens(on = gone)
        t1.switch(true)
        assertFalse(prefs.pending)
        t1.switch(false)
        assertTrue(prefs.pending)
        // The next process starts with the switch off: it clears.
        val t2 = tokens()
        t2.switch(false)
        t2.started()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("no longer pending") { !prefs.pending }
        assertEquals(1, calls.clears.get())
        assertEquals(0, messaging.tokens.get())
    }

    @Test
    fun aPendingClearWaitsUntilTheSwitchIsKnown() {
        prefs.pending = true
        val t = tokens()
        // Started before the switch's first value: the switch may be on, so nothing is cleared yet.
        t.started()
        t.check()
        waitUntil("the check handled") { traced.size == 2 }
        t.newToken()
        waitUntil("the check done") { traced.size == 3 }
        assertEquals(0, messaging.deleteTries.get())
        assertEquals(0, calls.clears.get())
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
    }

    @Test
    fun aFailedFacadeClearStillDeletesAtFirebase() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        calls.failNextClear = true
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("the facade's failure logged") { logs.any { it.contains("IOException") } }
        assertEquals(1, calls.clears.get())
        assertFalse(prefs.pending)
    }

    @Test
    fun aCancelledFirebaseCallEndsOnlyItsEvent() {
        messaging.next = Misstep.CANCEL
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the cancellation logged") { logs.any { it.contains("CancellationException") } }
        assertTrue(calls.given.isEmpty())
        // The flow goes on: the next check asks again.
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
        t.switch(false)
        waitUntil("cleared") { messaging.deletes.get() == 1 }
    }

    @Test
    fun aFirebaseCallThatDoesNotAnswerFailsInTime() {
        val t = givenUpToken()
        // Its late answer is not used: the next check asks again.
        messaging.release()
        waitUntil("ended") { messaging.atGoogle.size == 1 }
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
        assertEquals(2, messaging.tokens.get())
    }

    /** Every call at Firebase and every clear at the facade. */
    private fun assertUntouched() {
        assertEquals(emptyList<String>(), messaging.order.toList())
        assertEquals(0, calls.clears.get())
        assertTrue(calls.given.isEmpty())
    }

    @Test
    fun aNewInstallationNobodySignedInToTouchesNothing() {
        prefs.processStarted(ranBefore = false)
        someone = false
        val t = tokens()
        t.switch(true)
        t.started()
        t.check()
        t.accountsChanged()
        t.switch(false)
        assertFalse("a switch off with nothing held marks nothing", prefs.pending)
        t.switch(true)
        t.check()
        waitUntil("all handled") { traced.size == 7 }
        // A window in which nothing may happen.
        Thread.sleep(300)
        assertUntouched()
        // The first sign-in: now a token is asked for.
        someone = true
        t.accountsChanged()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf("token"), messaging.order.toList())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun aNewInstallationWithNotificationsBlockedOrOffTouchesNothing() {
        prefs.processStarted(ranBefore = false)
        allowed = false
        val t = tokens()
        t.switch(true)
        t.started()
        t.check()
        t.switch(false)
        t.check()
        waitUntil("all handled") { traced.size == 5 }
        Thread.sleep(300)
        assertUntouched()
        assertFalse(prefs.pending)
    }

    @Test
    fun anUpdatedAppClearsOnceWhenNoTokenIsWanted() {
        // The directory is there, the mark was never written.
        prefs.processStarted(ranBefore = true)
        assertEquals(null, prefs.held)
        someone = false
        val first = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val t1 = tokens(on = first)
        t1.switch(true)
        t1.started()
        waitUntil("cleared") { logs.contains("push token cleared") }
        t1.check()
        waitUntil("the check handled") { traced.size == 3 }
        first.cancel()
        // The next process: nothing more.
        prefs.processStarted(ranBefore = true)
        val t2 = tokens()
        t2.switch(true)
        t2.started()
        t2.check()
        waitUntil("handled") { traced.size == 6 }
        Thread.sleep(300)
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun theLastSignOutClearsAndAnotherAccountChangesNothing() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        // Another account signed in or out; one is still signed in.
        t.accountsChanged()
        t.accountsChanged()
        waitUntil("both handled") { reads.get() == 3 }
        Thread.sleep(300)
        assertEquals(listOf("token"), messaging.order.toList())
        // The last one signed out.
        someone = false
        t.accountsChanged()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
        assertEquals(false, prefs.held)
        assertFalse(prefs.pending)
        // Signed in again: a token again, nothing deleted.
        someone = true
        t.accountsChanged()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(1, messaging.deleteTries.get())
    }

    @Test
    fun nothingIsAskedOrClearedUntilTheAccountsAreKnown() {
        someone = null
        val t = tokens()
        t.switch(true)
        t.started()
        t.check()
        t.newToken()
        t.accountsChanged()
        waitUntil("all handled") { traced.size == 5 }
        Thread.sleep(300)
        assertUntouched()
        // The restored account needs its token: asked once, nothing deleted.
        someone = true
        t.accountsChanged()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf("token"), messaging.order.toList())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun aSwitchOffClearsAlsoWhileTheAccountsAreNotKnown() {
        someone = null
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the start handled") { traced.size == 2 }
        t.switch(false)
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
        assertNothingHeld()
    }

    @Test
    fun aBlockClearsAlsoWhileTheAccountsAreNotKnown() {
        someone = null
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the start handled") { reads.get() == 1 }
        allowed = false
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        assertEquals(1, calls.clears.get())
        assertNothingHeld()
    }

    @Test
    fun whatWasMissedWhileTheAccountsWereNotKnownIsAskedAfterwards() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        someone = null
        t.newToken()
        waitUntil("handled") { traced.size == 3 }
        messaging.token = "$MARKER_TOKEN-2"
        t.accountsChanged()
        waitUntil("handled too") { traced.size == 4 }
        someone = true
        t.accountsChanged()
        waitUntil("the renewed one given") { calls.given.size == 2 }
        assertEquals("$MARKER_TOKEN-2", calls.given[1])
    }

    @Test
    fun theMarkIsStoredBeforeFirebaseIsAsked() {
        prefs.processStarted(ranBefore = false)
        val seen = CopyOnWriteArrayList<Boolean?>()
        messaging.onToken = { seen += prefs.held }
        messaging.next = Misstep.HANG
        val first = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val t1 = tokens(on = first)
        t1.switch(true)
        t1.started()
        waitUntil("asked") { seen.size == 1 }
        assertEquals(true, seen.single())
        // The process ends there; the account is gone in the next one: cleared.
        first.cancel()
        someone = false
        val t2 = tokens()
        t2.switch(true)
        t2.started()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "installation"), messaging.order.toList())
        assertEquals(false, prefs.held)
    }

    @Test
    fun aClearCutShortBetweenItsMarksIsMadeAgain() {
        // As left by a process that ended after the first of the two writes.
        prefs.held = false
        prefs.pending = true
        someone = false
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        assertFalse(prefs.pending)
    }

    @Test
    fun aFailedInstallationDeleteIsTriedAgain() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextInstallationDelete = true
        someone = false
        t.accountsChanged()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(prefs.pending)
        assertTrue(prefs.mayHoldToken())
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(1, messaging.installationDeletes.get())
        assertEquals(listOf("token", "delete", "installation", "delete", "installation"), messaging.order.toList())
        assertFalse(prefs.pending)
        assertEquals(false, prefs.held)
    }

    @Test
    fun theInstallationStaysWhileTheTokensDeleteFails() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextDelete = true
        t.switch(false)
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertEquals(listOf("token", "delete"), messaging.order.toList())
        assertTrue(prefs.pending)
    }

    @Test
    fun aTokenReportedWhileNotWantedIsClearedAtOnce() {
        prefs.held = false
        someone = false
        val t = tokens()
        t.switch(true)
        t.started()
        // A request given up succeeded late at Firebase, which reports its token.
        t.newToken()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), messaging.order.toList())
        assertTrue(calls.given.isEmpty())
        assertNothingHeld()
    }

    @Test
    fun theAccountsPhasesSayWhetherSomeoneIsSignedIn() {
        val out = AccountPhase.SignedOut(null)
        val table = listOf(
            emptyList<AccountPhase>() to false,
            listOf(out) to false,
            listOf(AccountPhase.SignedIn) to true,
            listOf(AccountPhase.Suspended) to true,
            listOf(out, AccountPhase.Suspended) to true,
            listOf(AccountPhase.Restoring) to null,
            listOf(AccountPhase.WaitingForSecrets) to null,
            listOf(out, AccountPhase.Restoring) to null,
            listOf(out, AccountPhase.WaitingForSecrets) to null,
            // One signed in answers it, whatever the others say later.
            listOf(AccountPhase.SignedIn, AccountPhase.Restoring) to true,
            listOf(AccountPhase.WaitingForSecrets, AccountPhase.SignedIn) to true,
            listOf(out, AccountPhase.Suspended, AccountPhase.WaitingForSecrets) to true,
        )
        for ((phases, want) in table) assertEquals(phases.toString(), want, PushAccounts.signedIn(phases))
    }

    @Test
    fun theTokenIsNeverInWhatTheFlowCarriesLogsOrHolds() {
        val t = tokens()
        t.switch(true)
        t.started()
        t.newToken()
        waitUntil("given twice") { calls.given.size == 2 }
        messaging.failNext = true
        t.check()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        t.switch(false)
        waitUntil("cleared") { messaging.deletes.get() == 1 }
        assertTrue("every event traced", traced.size >= 5 && traced.any { it.contains("NewToken") })
        for (text in traced + logs + t.toString()) assertFalse(text, text.contains(MARKER_TOKEN))
        // Nothing it keeps holds the token.
        for (field in PushTokens::class.java.declaredFields) {
            field.isAccessible = true
            val value = field.get(t)
            assertFalse(field.name, value is String && value.contains(MARKER_TOKEN))
            assertFalse(field.name, "$value".contains(MARKER_TOKEN))
        }
    }
}
