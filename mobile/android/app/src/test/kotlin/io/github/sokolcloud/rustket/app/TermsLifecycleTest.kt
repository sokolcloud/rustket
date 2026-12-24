package io.github.sokolcloud.rustket.app

import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The core stays suspended while the terms are pending ([TermsHold], [LifecycleDriver]): a start
 * of an activity resumes nothing, the acceptance resumes once if an activity is started, else the
 * next start does; `suspend()` at every stop as before.
 */
class TermsLifecycleTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() {
        scope.cancel()
    }

    private class Recorder : CoreLifecycle {
        val calls = CopyOnWriteArrayList<String>()

        override suspend fun start() {
            calls += "start"
        }

        override suspend fun suspendAll() {
            calls += "suspend"
        }

        override fun resumeAll() {
            calls += "resume"
        }

        override suspend fun secretsStatus() {
            calls += "secrets"
        }
    }

    private fun waitFor(what: String, condition: () -> Boolean) = runBlocking {
        withTimeout(10_000) {
            while (!condition()) kotlinx.coroutines.delay(5)
        }
        assertTrue(what, condition())
    }

    @Volatile private var pending = true

    /** How often the driver asked: a move it took has asked once ([handled]). */
    private val asked = java.util.concurrent.atomic.AtomicInteger()

    /** Waits until the driver has taken [moves] moves that ask the rule (a start, an acceptance). */
    private fun handled(moves: Int) = waitFor("$moves asks") { asked.get() == moves }

    private fun driver(core: Recorder): LifecycleDriver =
        LifecycleDriver(core, scope, describe = { text("app.error") }, termsPending = { asked.incrementAndGet(); pending }).also {
            it.launch()
            waitFor("started") { core.calls == listOf("start", "secrets") }
        }

    @Test
    fun theRuleOfTheHold() {
        // Pending: an activity's start resumes nothing and is held.
        val (held, resumes) = TermsHold().foreground(pending = true)
        assertFalse(resumes)
        assertEquals(TermsHold(foreground = true, held = true), held)
        // The acceptance resumes the held start once.
        val (after, now) = held.accepted(pending = false)
        assertTrue(now)
        assertFalse(after.accepted(pending = false).second)
        // An acceptance that did not take (still pending) resumes nothing and keeps the hold.
        assertEquals(held to false, held.accepted(pending = true))
        // No activity: nothing to resume; a stop forgets the hold.
        assertFalse(TermsHold().accepted(pending = false).second)
        assertFalse(held.background().accepted(pending = false).second)
        // Accepted before: a start resumes, and a stray acceptance adds nothing.
        val (open, resumed) = TermsHold().foreground(pending = false)
        assertTrue(resumed)
        assertFalse(open.accepted(pending = false).second)
        assertTrue(TermsRules.resumes(pending = false))
        assertFalse(TermsRules.resumes(pending = true))
    }

    @Test
    fun pendingAndAnActivityStartsNoResume() {
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        // A later move, done in order, shows the start was handled.
        driver.background()
        waitFor("suspended") { core.calls.size == 3 }
        assertEquals(listOf("start", "secrets", "suspend"), core.calls.toList())
        // Again: still nothing resumed, the stop suspends as before.
        driver.foreground()
        driver.background()
        waitFor("suspended again") { core.calls.size == 4 }
        assertEquals(listOf("start", "secrets", "suspend", "suspend"), core.calls.toList())
    }

    @Test
    fun theAcceptanceWithAnActivityStartedResumesOnce() {
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        handled(1)
        pending = false
        driver.termsAccepted()
        waitFor("resumed") { core.calls.size == 4 }
        // A second acceptance (a double tap reported twice) resumes nothing more.
        driver.termsAccepted()
        driver.background()
        waitFor("suspended") { core.calls.size == 5 }
        assertEquals(listOf("start", "secrets", "resume", "secrets", "suspend"), core.calls.toList())
    }

    @Test
    fun theAcceptanceWithNoActivityResumesAtTheNextStart() {
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        driver.background()
        handled(1)
        pending = false
        driver.termsAccepted()
        // The acceptance came with no activity: nothing until one starts.
        driver.background()
        waitFor("the moves") { core.calls.size == 4 }
        assertEquals(listOf("start", "secrets", "suspend", "suspend"), core.calls.toList())
        driver.foreground()
        waitFor("resumed") { core.calls.size == 6 }
        assertEquals(listOf("start", "secrets", "suspend", "suspend", "resume", "secrets"), core.calls.toList())
    }

    @Test
    fun aStillPendingAcceptanceResumesNothing() {
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        // The save failed: the terms are still pending.
        driver.termsAccepted()
        driver.background()
        waitFor("suspended") { core.calls.size == 3 }
        assertEquals(listOf("start", "secrets", "suspend"), core.calls.toList())
    }

    @Test
    fun acceptedBeforeEverythingIsAsBefore() {
        pending = false
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        driver.background()
        waitFor("moves") { core.calls.size == 5 }
        assertEquals(listOf("start", "secrets", "resume", "secrets", "suspend"), core.calls.toList())
    }
}
