package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The asks before a sign-out or a server's removal: a generated passphrase waiting (true), none
 * (false), a failed or a slow ask (as true), the same of what was typed, one ask at a time, a cancelled ask's late answer
 * dropped, and what each warning's buttons lead to.
 */
class LeaveGuardTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val logouts = CopyOnWriteArrayList<String>()
    private val asks = AtomicInteger()
    private val answered = AtomicInteger()
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    private val gates = java.util.concurrent.ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    @Volatile private var answer: () -> Boolean = { false }
    @Volatile private var onScreen: (String) -> Boolean = { true }

    @After
    fun stop() = scope.cancel()

    /** Each kind alone: what the ask holds is what the facade told. */
    private val file = UnsentKinds(drafts = false, messages = false, files = true)

    @Volatile private var typed: suspend () -> UnsentKinds = { UnsentKinds.NONE }

    private fun guard(askMs: Long = 10_000) = LeaveGuard(
        scope,
        pending = { id ->
            asks.incrementAndGet()
            try {
                gate?.await()
                gates[id]?.await()
                answer()
            } finally {
                answered.incrementAndGet()
            }
        },
        unsent = { typed() },
        logout = { logouts += it },
        log = {},
        askMs = askMs,
        shown = { onScreen(it) },
    )

    @Test
    fun noPassphraseSignsOutAtOnce() = runBlocking<Unit> {
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("signed out") { logouts.isNotEmpty() }
        assertEquals(listOf("s1"), logouts.toList())
        assertNull(g.state.value)
    }

    @Test
    fun noPassphraseShowsTheRemovalsOwnConfirmation() = runBlocking<Unit> {
        val g = guard()
        g.ask("s1", Leave.REMOVE)
        g.state.await("confirm") { it?.step == LeaveStep.CONFIRM }
        assertEquals("s1", g.confirmed())
        assertNull(g.state.value)
        assertNull(g.confirmed())
        assertTrue(logouts.isEmpty())
    }

    @Test
    fun aWaitingPassphraseWarnsFirst() = runBlocking<Unit> {
        answer = { true }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        val warn = g.state.await("warning") { it?.step == LeaveStep.WARNING }!!
        assertEquals(Leave.LOGOUT, warn.leave)
        assertTrue(logouts.isEmpty())
        // Nothing confirmed from the warning.
        assertNull(g.confirmed())
        g.goOn()
        assertEquals(listOf("s1"), logouts.toList())
        assertNull(g.state.value)
        // The removal: the warning, then its own confirmation.
        g.ask("s1", Leave.REMOVE)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        g.goOn()
        assertEquals(LeaveStep.CONFIRM, g.state.value?.step)
        assertEquals("s1", g.confirmed())
        assertEquals(1, logouts.size)
    }

    @Test
    fun aFailedAskCountsAsAWaitingPassphrase() = runBlocking<Unit> {
        answer = { throw FfiException.Internal("x") }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        assertTrue(logouts.isEmpty())
    }

    @Test
    fun aSlowAskCountsAsAWaitingPassphrase() = runBlocking<Unit> {
        val g = LeaveGuard(scope, pending = { _ -> awaitCancellation() }, unsent = { UnsentKinds.NONE }, logout = { logouts += it }, log = {}, askMs = 50)
        g.ask("s1", Leave.LOGOUT)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        assertTrue(logouts.isEmpty())
    }

    /** What was typed × the passphrase × what is left: at most one question before the removal's own. */
    @Test
    fun whatWasTypedIsAskedAboutOnce() = runBlocking<Unit> {
        val answers = listOf<Triple<String, UnsentKinds, suspend () -> UnsentKinds>>(
            Triple("some", file) { file },
            Triple("none", UnsentKinds.NONE) { UnsentKinds.NONE },
            Triple("failed", UnsentKinds.UNKNOWN) { throw FfiException.Internal("x") },
            Triple("slow", UnsentKinds.UNKNOWN) { awaitCancellation() },
        )
        for ((what, kinds, says) in answers) for (waits in listOf(true, false)) for (leave in Leave.entries) {
            val case = "$what, passphrase $waits, $leave"
            val unsent = kinds.any
            typed = says
            answer = { waits }
            logouts.clear()
            val g = guard(askMs = if (what == "slow") 100 else 10_000)
            g.ask("s1", leave)
            waitUntil("$case: answered") { g.answersSeen == 1 && (g.state.value != null || logouts.isNotEmpty()) }
            val first = g.state.value
            val expected = when {
                waits -> LeaveStep.WARNING
                leave == Leave.REMOVE -> LeaveStep.CONFIRM
                unsent -> LeaveStep.UNSENT
                else -> null
            }
            assertEquals(case, expected, first?.step)
            if (first == null) {
                assertEquals(case, listOf("s1"), logouts.toList())
                continue
            }
            assertTrue(case, logouts.isEmpty())
            // Before a removal the password's warning leaves it to the confirmation.
            assertEquals(case, unsent && !(waits && leave == Leave.REMOVE), first.saysUnsent)
            assertEquals(case, kinds, first.unsent)
            if (first.step != LeaveStep.CONFIRM) g.goOn()
            if (leave == Leave.LOGOUT) {
                assertNull(case, g.state.value)
                assertEquals(case, listOf("s1"), logouts.toList())
            } else {
                assertEquals(case, LeaveStep.CONFIRM, g.state.value?.step)
                assertEquals(case, unsent, g.state.value?.saysUnsent)
                assertEquals(case, "s1", g.confirmed())
                assertTrue(case, logouts.isEmpty())
            }
        }
    }

    /** Both are asked at once: each waits here until the other was asked. */
    @Test
    fun bothAreAskedAtOnce() = runBlocking<Unit> {
        val passphraseAsked = CompletableDeferred<Unit>()
        val typedAsked = CompletableDeferred<Unit>()
        val g = LeaveGuard(
            scope,
            pending = { _ -> passphraseAsked.complete(Unit); typedAsked.await(); false },
            unsent = { _ -> typedAsked.complete(Unit); passphraseAsked.await(); UnsentKinds.NONE },
            logout = { logouts += it },
            log = {},
        )
        g.ask("s1", Leave.LOGOUT)
        waitUntil("signed out") { logouts.isNotEmpty() }
    }

    @Test
    fun aSecondTapWhileAskingDoesNothing() = runBlocking<Unit> {
        val held = CompletableDeferred<Unit>().also { gate = it }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("asked") { asks.get() == 1 }
        g.ask("s1", Leave.LOGOUT)
        g.ask("s2", Leave.REMOVE)
        assertEquals(LeaveAsk("s1", Leave.LOGOUT, LeaveStep.ASKING, 1), g.state.value)
        held.complete(Unit)
        waitUntil("signed out") { logouts.isNotEmpty() }
        assertEquals(1, asks.get())
        assertEquals(listOf("s1"), logouts.toList())
    }

    @Test
    fun aCancelledAsksAnswerIsDropped() = runBlocking<Unit> {
        val first = CompletableDeferred<Unit>().also { gates["s1"] = it }
        val second = CompletableDeferred<Unit>().also { gates["s2"] = it }
        val g = guard()
        // Nothing waits for s1: its answer, if taken, would sign it out at once.
        g.ask("s1", Leave.LOGOUT)
        waitUntil("asked") { asks.get() == 1 }
        g.cancel()
        assertNull(g.state.value)
        // A new ask meanwhile is its own: the first answer, handled before the second's, changes nothing.
        g.ask("s2", Leave.REMOVE)
        waitUntil("asked again") { asks.get() == 2 }
        first.complete(Unit)
        waitUntil("the first answer handled") { g.answersSeen == 1 }
        assertEquals(LeaveStep.ASKING, g.state.value?.step)
        assertEquals("s2", g.state.value?.serverId)
        assertTrue(logouts.isEmpty())
        answer = { true }
        second.complete(Unit)
        val s = g.state.await("warning") { it?.step == LeaveStep.WARNING }!!
        assertEquals("s2", s.serverId)
        assertTrue(logouts.isEmpty())
        g.cancel()
        assertNull(g.state.value)
    }

    @Test
    fun anAnswerForAnAccountNoLongerOnScreenIsDropped() = runBlocking<Unit> {
        val held = CompletableDeferred<Unit>().also { gates["s1"] = it }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("asked") { asks.get() == 1 }
        // Another account came on screen meanwhile.
        onScreen = { it != "s1" }
        held.complete(Unit)
        waitUntil("answered") { g.answersSeen == 1 }
        assertNull(g.state.value)
        assertTrue(logouts.isEmpty())
        // Nor is its question about what was typed asked.
        onScreen = { true }
        val late = CompletableDeferred<Unit>()
        typed = { late.await(); file }
        g.ask("s1", Leave.LOGOUT)
        onScreen = { it != "s1" }
        late.complete(Unit)
        waitUntil("answered") { g.answersSeen == 2 }
        assertNull(g.state.value)
        assertTrue(logouts.isEmpty())
        typed = { UnsentKinds.NONE }
        // The navigation's own cancel: an ask, warning or confirmation of an account left goes.
        onScreen = { true }
        answer = { true }
        g.ask("s2", Leave.REMOVE)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        g.cancelUnless { it == "s2" }
        assertEquals("s2", g.state.value?.serverId)
        g.cancelUnless { it == "s3" }
        assertNull(g.state.value)
        // A sign-out comes after its answer was counted.
        assertTrue(logouts.isEmpty())
    }
}
