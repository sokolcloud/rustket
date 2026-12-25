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
 * The core stays suspended while the terms are pending ([ResumeHold], [LifecycleDriver]): a start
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
        LifecycleDriver(core, scope, describe = { text("app.error") }, gated = { asked.incrementAndGet(); pending }).also {
            it.launch()
            waitFor("started") { core.calls == listOf("start", "secrets") }
        }

    @Test
    fun theRuleOfTheHold() {
        // Pending: an activity's start resumes nothing and is held.
        val (held, resumes) = ResumeHold().foreground(gated = true)
        assertFalse(resumes)
        assertEquals(ResumeHold(foreground = true, held = true), held)
        // The acceptance resumes the held start once.
        val (after, now) = held.released(gated = false)
        assertTrue(now)
        assertFalse(after.released(gated = false).second)
        // An acceptance that did not take (still pending) resumes nothing and keeps the hold.
        assertEquals(held to false, held.released(gated = true))
        // No activity: nothing to resume; a stop forgets the hold.
        assertFalse(ResumeHold().released(gated = false).second)
        assertFalse(held.background().released(gated = false).second)
        // Accepted before: a start resumes, and a stray acceptance adds nothing.
        val (open, resumed) = ResumeHold().foreground(gated = false)
        assertTrue(resumed)
        assertFalse(open.released(gated = false).second)
    }

    /** Closed while an activity is started: suspended once; opened: resumed once. */
    @Test
    fun theRuleOfTheClosedApp() {
        val open = ResumeHold().foreground(gated = false).first
        val (closed, suspends) = open.closed(gated = true)
        assertTrue(suspends)
        assertEquals(ResumeHold(foreground = true, held = true), closed)
        assertEquals(closed to false, closed.closed(gated = true))
        assertEquals(open to true, closed.released(gated = false))
        // Opened again before the driver came to it: it never suspends.
        assertEquals(open to false, open.closed(gated = false))
        // In the background the core is suspended already.
        assertEquals(ResumeHold() to false, ResumeHold().closed(gated = true))
    }

    /** In order with the other moves, and one hold for both reasons: the last one that lets go resumes. */
    @Test
    fun closingSuspendsAndTheLastReleaseResumes() {
        pending = false
        val core = Recorder()
        val driver = driver(core)
        driver.foreground()
        handled(1)
        waitFor("resumed") { core.calls.size == 4 }
        pending = true
        driver.closed()
        waitFor("suspended") { core.calls.size == 5 }
        driver.closed()
        driver.released()
        handled(4)
        pending = false
        driver.released()
        waitFor("resumed again") { core.calls.size == 7 }
        driver.released()
        driver.background()
        waitFor("left") { core.calls.size == 8 }
        assertEquals(listOf("start", "secrets", "resume", "secrets", "suspend", "resume", "secrets", "suspend"), core.calls.toList())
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
        driver.released()
        waitFor("resumed") { core.calls.size == 4 }
        // A second acceptance (a double tap reported twice) resumes nothing more.
        driver.released()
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
        driver.released()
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
        driver.released()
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
