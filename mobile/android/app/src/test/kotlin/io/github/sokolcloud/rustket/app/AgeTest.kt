package io.github.sokolcloud.rustket.app

import java.io.IOException
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Delay
import kotlinx.coroutines.DisposableHandle
import kotlinx.coroutines.InternalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** The store's answers: [mandatory], [access] and [upper] answer each call; [said] lists the calls. */
class FakeAge(@Volatile var store: Boolean = true) : AgeCalls {
    val said: MutableList<String> = java.util.concurrent.CopyOnWriteArrayList()

    @Volatile var mandatory: suspend () -> Boolean = { true }

    @Volatile var access: suspend () -> AgeAccess = { AgeAccess.SHARED }

    @Volatile var upper: suspend () -> Int? = { 17 }

    override fun fromStore() = store

    override suspend fun mandatory(): Boolean {
        said += "mandatory"
        return mandatory.invoke()
    }

    override suspend fun access(): AgeAccess {
        said += "access"
        return access.invoke()
    }

    override suspend fun upper(): Int? {
        said += "upper"
        return upper.invoke()
    }

    /** The checks' attempts. */
    val attempts: Int get() = said.count { it == "mandatory" }
}

/** Runs everything on the test's thread; time passes only by [pass]. */
@OptIn(InternalCoroutinesApi::class)
private class VirtualTime : CoroutineDispatcher(), Delay {
    private class Timer(val due: Long, val run: Runnable)

    private val queue = ArrayDeque<Runnable>()
    private val timers = ArrayList<Timer>()
    private var running = false
    var now = 0L
        private set

    override fun dispatch(context: CoroutineContext, block: Runnable) {
        queue += block
        if (running) return
        running = true
        while (true) (queue.removeFirstOrNull() ?: break).run()
        running = false
    }

    override fun scheduleResumeAfterDelay(timeMillis: Long, continuation: CancellableContinuation<Unit>) =
        throw UnsupportedOperationException("only bounded waits")

    override fun invokeOnTimeout(timeMillis: Long, block: Runnable, context: CoroutineContext): DisposableHandle {
        val timer = Timer(now + timeMillis, block)
        timers += timer
        return DisposableHandle { timers -= timer }
    }

    fun pass(ms: Long) {
        val until = now + ms
        while (true) {
            val next = timers.filter { it.due <= until }.minByOrNull { it.due } ?: break
            timers -= next
            now = next.due
            next.run.run()
        }
        now = until
    }
}

/** When the store is asked, what each answer means, and what a failure does ([AgeModel]). */
class AgeTest {
    private val time = VirtualTime()
    private val scope = CoroutineScope(SupervisorJob() + time)
    private val calls = FakeAge()
    private val changes = ArrayList<Boolean>()
    private val logs = ArrayList<String>()
    private val model = AgeModel(calls, scope, { time.now }, { changes += it }, { logs += it })

    private val network: suspend () -> Boolean = { throw AgeFailure("NETWORK_ERROR", retryable = true) }

    @After
    fun stop() = scope.cancel()

    /** Away and back. */
    private fun back() {
        model.background()
        model.foreground()
    }

    private fun closedFor() = model.state.value.closed

    @Test
    fun whereNothingIsMandatoryTheOtherCallsAreNeverMade() {
        calls.mandatory = { false }
        model.foreground()
        assertEquals(listOf("mandatory"), calls.said)
        assertFalse(model.closed)
        back()
        assertEquals(1, calls.attempts)
    }

    @Test
    fun anAdultAndAnOpenRangeStayOpen() {
        for (upper in listOf(null, 18, 20)) assertNull(AgeRules.ofRange(upper))
        calls.upper = { null }
        model.foreground()
        assertEquals(listOf("mandatory", "access", "upper"), calls.said)
        assertFalse(model.closed)
        assertEquals(emptyList<Boolean>(), changes)
    }

    @Test
    fun aRangeUnderEighteenCloses() {
        for (upper in listOf(12, 15, 17)) assertEquals(AgeReason.ADULTS, AgeRules.ofRange(upper))
        model.foreground()
        assertSame(AgeReason.ADULTS, closedFor())
        assertEquals(listOf(true), changes)
    }

    @Test
    fun aRefusedOrUnknownAccessStaysOpen() {
        calls.access = { AgeAccess.OTHER }
        model.foreground()
        assertEquals(listOf("mandatory", "access"), calls.said)
        assertFalse(model.closed)
    }

    @Test
    fun anAgeToConfirmClosesUntilItIsShared() {
        calls.access = { AgeAccess.VERIFICATION_REQUIRED }
        model.foreground()
        assertSame(AgeReason.CONFIRM, closedFor())
        assertEquals(listOf("mandatory", "access"), calls.said)
        // Confirmed as a child: closed for the other reason, which is no new closing.
        calls.access = { AgeAccess.SHARED }
        back()
        assertSame(AgeReason.ADULTS, closedFor())
        assertFalse(model.state.value.unchanged)
        calls.upper = { null }
        back()
        assertFalse(model.closed)
        assertEquals(listOf(true, false), changes)
    }

    @Test
    fun aFailureBeforeAnyAnswerLeavesTheAppOpen() {
        calls.mandatory = { throw AgeFailure("APP_NOT_OWNED", retryable = false) }
        model.foreground()
        time.pass(60_000)
        // Not retryable: one attempt, the next at the return.
        assertEquals(1, calls.attempts)
        assertFalse(model.closed)
        assertTrue(model.state.value.failed)
        back()
        assertEquals(2, calls.attempts)
        assertEquals(listOf("age check failed: APP_NOT_OWNED", "age check failed: APP_NOT_OWNED"), logs)
    }

    @Test
    fun aFailureLeavesAClosedAppClosed() {
        model.foreground()
        calls.mandatory = { throw AgeFailure("INTERNAL_ERROR", retryable = false) }
        model.again()
        assertSame(AgeReason.ADULTS, closedFor())
        assertTrue(model.state.value.failed)
        assertFalse(model.state.value.unchanged)
        // The next check that ends says how it ended.
        calls.mandatory = { true }
        model.again()
        assertTrue(model.state.value.unchanged)
        assertFalse(model.state.value.failed)
        assertEquals(listOf(true), changes)
    }

    @Test
    fun aRetryableFailureIsTriedThreeTimes() {
        calls.mandatory = network
        model.foreground()
        assertEquals(1, calls.attempts)
        assertTrue(model.state.value.checking)
        time.pass(1_999)
        assertEquals(1, calls.attempts)
        time.pass(1)
        assertEquals(2, calls.attempts)
        time.pass(7_999)
        assertEquals(2, calls.attempts)
        time.pass(1)
        assertEquals(3, calls.attempts)
        time.pass(3_600_000)
        assertEquals(3, calls.attempts)
        assertFalse(model.state.value.checking)
        assertTrue(model.state.value.failed)
        back()
        assertEquals(4, calls.attempts)
    }

    @Test
    fun aSecondAttemptThatAnswersCounts() {
        calls.mandatory = network
        model.foreground()
        calls.mandatory = { true }
        time.pass(2_000)
        assertSame(AgeReason.ADULTS, closedFor())
        assertFalse(model.state.value.failed)
    }

    @Test
    fun aCallThatNeverAnswersFailsAfterFifteenSeconds() {
        calls.upper = { awaitCancellation() }
        model.foreground()
        time.pass(14_999)
        assertEquals(emptyList<String>(), logs)
        time.pass(1)
        assertEquals(listOf("age check failed"), logs)
        // Retryable.
        time.pass(2_000)
        assertEquals(2, calls.attempts)
    }

    @Test
    fun anyOtherThrowIsAFailureAndIsNotNamed() {
        for (thrown in listOf(IllegalStateException("boom"), CancellationException("task"), IOException("x"), NoSuchMethodError("y"))) {
            calls.mandatory = { throw thrown }
            model.again()
            assertTrue("$thrown", model.state.value.failed)
        }
        time.pass(60_000)
        assertEquals(4, calls.attempts)
        assertEquals(setOf("age check failed"), logs.toSet())
    }

    @Test
    fun noAttemptIsMadeWhileTheAppIsAway() {
        calls.mandatory = network
        model.foreground()
        time.pass(1_000)
        model.background()
        time.pass(3_600_000)
        assertEquals(1, calls.attempts)
        // The return begins anew: three attempts of its own.
        model.foreground()
        assertEquals(2, calls.attempts)
        time.pass(10_000)
        assertEquals(4, calls.attempts)
        time.pass(3_600_000)
        assertEquals(4, calls.attempts)
    }

    /** What closes the app throws: it is closed, and can be checked again. */
    @Test
    fun aThrowWhileClosingDoesNotEndTheChecks() {
        val thrown = ArrayList<Throwable>()
        val broken = AgeModel(
            calls,
            CoroutineScope(scope.coroutineContext + CoroutineExceptionHandler { _, e -> thrown += e }),
            { time.now },
            { closed -> if (closed) error("the system") },
            { logs += it },
        )
        broken.foreground()
        assertEquals(1, thrown.size)
        assertEquals(AgeReason.ADULTS, broken.state.value.closed)
        assertFalse(broken.state.value.checking)
        calls.mandatory = { false }
        broken.again()
        assertEquals(2, calls.attempts)
        assertNull(broken.state.value.closed)
    }

    @Test
    fun aRequestDuringACheckIsThatCheck() {
        val gate = kotlinx.coroutines.CompletableDeferred<Unit>()
        calls.mandatory = { gate.await(); true }
        model.foreground()
        model.again()
        back()
        assertEquals(1, calls.attempts)
        gate.complete(Unit)
        assertTrue(model.closed)
        assertEquals(1, calls.attempts)
        assertEquals(listOf(true), changes)
    }

    @Test
    fun anOpenAnswerHoldsForADay() {
        calls.mandatory = { false }
        model.foreground()
        time.pass(24L * 3_600_000 - 1)
        back()
        assertEquals(1, calls.attempts)
        time.pass(1)
        back()
        assertEquals(2, calls.attempts)
    }

    @Test
    fun aClosedAppIsAskedAtEveryReturn() {
        model.foreground()
        back()
        assertEquals(2, calls.attempts)
        assertTrue(model.state.value.unchanged)
    }

    @Test
    fun anotherInstallerIsNeverAsked() {
        calls.store = false
        model.foreground()
        back()
        model.again()
        time.pass(3_600_000)
        assertEquals(emptyList<String>(), calls.said)
        assertEquals(AgeState().toString(), model.state.value.toString())
        assertFalse(model.asks || model.closed || model.state.value.checking)
        assertEquals(emptyList<String>(), logs)
    }

    @Test
    fun nothingOfTheAnswerIsInALogOrAText() {
        val texts = ArrayList<String>()
        for (access in AgeAccess.entries) {
            calls.access = { access }
            model.again()
            texts += listOf(model, model.state.value, access, Screen.AgeClosed(closedFor() ?: AgeReason.ADULTS)).map { "$it" }
        }
        texts += AgeReason.entries.map { "$it" }
        assertEquals(setOf("AgeModel", "AgeState", "AgeAccess", "AgeClosed", "AgeReason"), texts.toSet())
        assertEquals(emptyList<String>(), logs)
    }

    @Test
    fun theStartedActivityIsKeptOnlyUntilItsStop() {
        val last = LastStarted<String>()
        last.started("a")
        // A rotation can start the new one before the old one stops.
        last.started("b")
        last.stopped("a")
        assertEquals("b", last.get())
        last.stopped("b")
        assertNull(last.get())
    }
}
