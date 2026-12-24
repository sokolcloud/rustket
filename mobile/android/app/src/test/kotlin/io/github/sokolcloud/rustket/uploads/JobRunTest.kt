package io.github.sokolcloud.rustket.uploads

import io.github.sokolcloud.rustket.app.PushTarget
import io.github.sokolcloud.rustket.app.UploadHold
import io.github.sokolcloud.rustket.app.UploadKeeper
import io.github.sokolcloud.rustket.app.UploadShown
import io.github.sokolcloud.rustket.app.UploadSource
import io.github.sokolcloud.rustket.app.UploadsFailed
import io.github.sokolcloud.rustket.ffi.UploadsSummary
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The job behind the hold: which job runs, when its line shows, and the line about files not sent over two processes. */
class JobRunTest {
    /** The device: it outlives a process, so the runs of two of them share one. */
    private class Device : JobSystem<String> {
        val said = ArrayList<String>()
        val quiet = ArrayList<() -> Unit>()
        var refuse = false
        var allowed = true

        /** The line about files not sent, as it reads. */
        var failure: String? = null

        override fun schedule(hold: Int): Boolean {
            said += "schedule $hold"
            return !refuse
        }

        override fun unschedule() {
            said += "unschedule"
        }

        override fun finish(job: String) {
            said += "finish $job"
        }

        override fun line(job: String, shown: UploadShown) {
            said += "line $job ${shown.count} ${shown.percent}"
        }

        override fun afterQuiet(then: () -> Unit) {
            quiet += then
        }

        override fun mayNotify() = allowed

        override fun failureStands() = failure != null

        override fun postFailure(failed: UploadsFailed) {
            failure = "${failed.count} ${failed.target?.roomId}"
        }

        override fun clearFailure() {
            failure = null
        }

        fun quietIsOver() = quiet.toList().also { quiet.clear() }.forEach { it() }
    }

    private class Source : UploadSource {
        override val serverId = "a"

        override fun summary() = UploadsSummary(0u, 0u, 0u, 0u, null)

        override suspend fun cancel() = Unit
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val device = Device()
    private val run = JobRun(device)

    /** Whose uploads the started jobs are for; its waits never end. */
    private val keeper = UploadKeeper(scope, UploadHold.NONE, {}) { awaitCancellation() }

    @After
    fun stop() = scope.cancel()

    /** A keeper of this process that holds [run] for one upload. */
    private fun sending(): Pair<UploadKeeper, Source> {
        val keeper = UploadKeeper(scope, run, {}) { awaitCancellation() }
        val source = Source()
        keeper.accountOpened(source)
        keeper.accountActive(source, 1)
        return keeper to source
    }

    private val ones = UploadsFailed(1, PushTarget("a", "r1", null))

    @Test
    fun theLineComesAfterTheQuietTimeWithTheLastNumbers() {
        val (keeper) = sending()
        assertTrue(run.started(keeper, "j", 1, ownProcess = true))
        run.update(UploadShown(2, 30))
        assertEquals(listOf("schedule 1"), device.said)
        device.quietIsOver()
        assertEquals("line j 2 30", device.said.last())
        run.update(UploadShown(2, 40))
        assertEquals("line j 2 40", device.said.last())
    }

    @Test
    fun theEndFinishesTheRunningJobAndNoLineComesAfterIt() {
        val (keeper) = sending()
        run.started(keeper, "j", 1, ownProcess = true)
        run.end()
        assertEquals("finish j", device.said.last())
        device.quietIsOver()
        run.update(UploadShown(1, 50))
        assertEquals(listOf("schedule 1", "finish j"), device.said)
    }

    /** A job that has not started, or was stopped and waits to come back, is taken back. */
    @Test
    fun theEndTakesBackAJobThatDoesNotRun() {
        run.begin()
        run.end()
        assertEquals(listOf("schedule 1", "unschedule"), device.said)
        val (keeper) = sending()
        run.started(keeper, "j", 2, ownProcess = true)
        device.quietIsOver()
        assertTrue(run.stopped(keeper, 2))
        run.update(UploadShown(1, 60))
        run.end()
        assertEquals(listOf("schedule 2", "line j 1 null", "unschedule"), device.said.drop(2))
    }

    /** A late stop of the job before leaves the one that runs. */
    @Test
    fun aStopOfAnEarlierHoldsJobChangesNothing() {
        run.begin()
        val (keeper) = sending()
        run.started(keeper, "new", 2, ownProcess = true)
        run.stopped(keeper, 1)
        run.end()
        assertEquals("finish new", device.said.last())
    }

    /** What the system is told about coming back is the keeper's word. */
    @Test
    fun aStoppedJobComesBackOnlyForUploads() {
        assertFalse(run.stopped(keeper, 1))
        val (sending) = sending()
        assertTrue(run.stopped(sending, 1))
    }

    @Test
    fun aRefusedJobIsNoHold() {
        device.refuse = true
        assertFalse(run.begin())
        device.refuse = false
        assertTrue(run.begin())
    }

    /** The process that sent is gone: said once, and the job ends at once. */
    @Test
    fun aForeignJobSaysMaybeAndDoesNotRun() {
        assertFalse(run.started(keeper, "j", 7, ownProcess = false))
        assertEquals("null null", device.failure)
        device.quietIsOver()
        assertEquals(emptyList<String>(), device.said)
    }

    @Test
    fun anOwnJobSaysNoMaybe() {
        val (keeper) = sending()
        run.started(keeper, "j", 1, ownProcess = true)
        assertEquals(null, device.failure)
    }

    @Test
    fun maybeNeverTakesThePlaceOfAKnownFailure() {
        JobRun(device).showFailed(ones)
        run.started(keeper, "j", 1, ownProcess = false)
        assertEquals("1 r1", device.failure)
        // The other way round the known one is said.
        device.failure = null
        run.started(keeper, "j", 1, ownProcess = false)
        run.showFailed(ones)
        assertEquals("1 r1", device.failure)
    }

    @Test
    fun theReturnClearsWhatThisProcessSaid() {
        run.showFailed(ones)
        run.showFailed(UploadsFailed(2, null))
        run.clearFailed()
        assertEquals(null, device.failure)
    }

    /** An earlier process's line is the only trace of its files: opening the app leaves it, "maybe" as well. */
    @Test
    fun theReturnLeavesWhatAnEarlierProcessSaid() {
        JobRun(device).showFailed(ones)
        run.clearFailed()
        assertEquals("1 r1", device.failure)
        // Also when a failure of this process has taken its place.
        run.showFailed(UploadsFailed(2, null))
        run.clearFailed()
        assertEquals("2 null", device.failure)
        device.failure = null
        run.started(keeper, "j", 1, ownProcess = false)
        run.clearFailed()
        assertEquals("null null", device.failure)
    }

    @Test
    fun withoutThePermissionNothingIsSaid() {
        device.allowed = false
        run.showFailed(ones)
        assertEquals(null, device.failure)
        device.allowed = true
        device.failure = "of an earlier process"
        run.clearFailed()
        assertEquals("of an earlier process", device.failure)
    }
}
