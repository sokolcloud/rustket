package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Background detection across a rotation; the order of the lifecycle calls; network reports. */
class AppLifecycleTest {
    private val events = mutableListOf<String>()
    private val tracker = ForegroundTracker(onBackground = { events += "bg" }, onForeground = { events += "fg" })

    @Test
    fun aRotationIsNotAMoveToTheBackground() {
        tracker.activityStarted()
        // The old activity stops for the configuration change, the new one starts.
        tracker.activityStopped(changingConfigurations = true)
        tracker.activityStarted()
        assertEquals(listOf("fg"), events)
        // Home: background once; back: foreground once.
        tracker.activityStopped(changingConfigurations = false)
        tracker.activityStarted()
        assertEquals(listOf("fg", "bg", "fg"), events)
    }

    /** The core starts suspended (the process may have been started for a push): the first activity resumes it. */
    @Test
    fun theFirstStartBringsTheAppToTheForeground() {
        tracker.activityStarted()
        assertEquals(listOf("fg"), events)
        tracker.activityStarted()
        assertEquals(listOf("fg"), events)
    }

    @Test
    fun aRotationInTheBackgroundStaysInTheBackground() {
        tracker.activityStarted()
        tracker.activityStopped(false)
        // Back to the front, then a rotation: one return, no second move.
        tracker.activityStarted()
        tracker.activityStopped(true)
        tracker.activityStarted()
        tracker.activityStopped(false)
        tracker.activityStopped(false) // a stray stop changes nothing
        assertEquals(listOf("fg", "bg", "fg", "bg"), events)
    }

    @Test
    fun overlappingActivitiesCountAsOneApp() {
        tracker.activityStarted()
        tracker.activityStarted() // a second activity on top
        tracker.activityStopped(false)
        assertEquals(listOf("fg"), events)
        tracker.activityStopped(false)
        assertEquals(listOf("fg", "bg"), events)
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() {
        scope.cancel()
    }

    private class Recorder : CoreLifecycle {
        val calls = CopyOnWriteArrayList<String>()
        val startGate = CompletableDeferred<Unit>()
        var failStarts = 0

        /** What a failing start throws: UniFFI turns a Rust panic into a non-Ffi exception. */
        var startFailure: () -> Exception = { FfiException.Internal("x") }

        /** The next suspend()/resume() throw this once. */
        @Volatile
        var moveFailure: Exception? = null

        override suspend fun start() {
            calls += "start"
            startGate.await()
            if (failStarts > 0) {
                failStarts--
                throw startFailure()
            }
        }

        override suspend fun suspendAll() {
            calls += "suspend"
            moveFailure?.let {
                moveFailure = null
                throw it
            }
        }

        override fun resumeAll() {
            calls += "resume"
            moveFailure?.let {
                moveFailure = null
                throw it
            }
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

    @Test
    fun movesWaitForStartAndRunInOrder() {
        val core = Recorder()
        val driver = LifecycleDriver(core, scope, describe = { text("app.error") })
        driver.launch()
        driver.background()
        driver.foreground()
        driver.background()
        waitFor("start called") { core.calls == listOf("start") }
        core.startGate.complete(Unit)
        waitFor("all moves") { core.calls.size == 6 }
        assertEquals(listOf("start", "secrets", "suspend", "resume", "secrets", "suspend"), core.calls.toList())
        assertEquals(StartState.Started, driver.state.value)
    }

    @Test
    fun aFailedStartWaitsForRetry() {
        val core = Recorder()
        core.failStarts = 1
        core.startGate.complete(Unit)
        val driver = LifecycleDriver(core, scope, describe = { text("app.error") })
        driver.launch()
        waitFor("failed") { driver.state.value is StartState.Failed }
        driver.background()
        assertEquals(listOf("start"), core.calls.toList())
        driver.retryStart()
        waitFor("started") { core.calls.size == 4 }
        assertEquals(listOf("start", "start", "secrets", "suspend"), core.calls.toList())
        assertEquals(StartState.Started, driver.state.value)
    }

    @Test
    fun aPanicInStartIsAFailedStartThatCanBeRetried() {
        val core = Recorder()
        core.failStarts = 1
        core.startFailure = { IllegalStateException("rust panic") }
        core.startGate.complete(Unit)
        val driver = LifecycleDriver(core, scope, describe = { text("app.error") })
        driver.launch()
        waitFor("failed") { driver.state.value is StartState.Failed }
        driver.retryStart()
        waitFor("started") { driver.state.value == StartState.Started }
        assertEquals(listOf("start", "start", "secrets"), core.calls.toList())
    }

    @Test
    fun aPanicInAMoveDoesNotEndTheLoop() {
        val core = Recorder()
        core.startGate.complete(Unit)
        val driver = LifecycleDriver(core, scope, describe = { text("app.error") })
        driver.launch()
        waitFor("started") { core.calls == listOf("start", "secrets") }
        core.moveFailure = IllegalStateException("rust panic")
        driver.background()
        driver.foreground()
        driver.background()
        waitFor("all moves") { core.calls.size == 6 }
        assertEquals(listOf("start", "secrets", "suspend", "resume", "secrets", "suspend"), core.calls.toList())
    }

    @Test
    fun networkReportsOnlyChanges() {
        val reports = mutableListOf<Boolean>()
        val reporter = NetworkReporter(initial = 1) { reports += it }
        reporter.available(1) // the current network at registration
        assertEquals(emptyList<Boolean>(), reports)
        reporter.available(1) // the same network again
        reporter.lost(2) // not the default one
        assertEquals(emptyList<Boolean>(), reports)
        reporter.available(2) // handover to another network
        reporter.lost(2)
        reporter.available(3)
        assertEquals(listOf(true, false, true), reports)
    }

    @Test
    fun aLossOfTheFirstNetworkIsReported() {
        val reports = mutableListOf<Boolean>()
        val reporter = NetworkReporter(initial = 5) { reports += it }
        reporter.available(5)
        reporter.lost(5)
        reporter.available(5)
        assertEquals(listOf(false, true), reports)
    }

    @Test
    fun theFirstNetworkAfterAnOfflineStartIsReported() {
        val reports = mutableListOf<Boolean>()
        val reporter = NetworkReporter(initial = null) { reports += it }
        reporter.available(1)
        assertEquals(listOf(true), reports)
        reporter.available(1)
        assertEquals(listOf(true), reports)
    }

    @Test
    fun aNetworkOtherThanTheOneAtRegistrationIsAChange() {
        val reports = mutableListOf<Boolean>()
        val reporter = NetworkReporter(initial = 1) { reports += it }
        // The default network changed between the read and the registration.
        reporter.available(2)
        assertEquals(listOf(true), reports)
    }
}
