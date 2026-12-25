package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FailedUpload
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.UploadsSummary
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** A hold that writes down what it is told. */
class FakeHold : UploadHold {
    val said: MutableList<String> = java.util.concurrent.CopyOnWriteArrayList()

    /** The next begins are refused. */
    @Volatile var refuse = false

    override fun begin(): Boolean {
        said += if (refuse) "refused" else "begin"
        return !refuse
    }

    override fun update(shown: UploadShown) {
        said += "line ${shown.count} ${shown.percent}"
    }

    override fun end() {
        said += "end"
    }

    override fun showFailed(failed: UploadsFailed) {
        said += "failed ${failed.count} ${failed.target?.accountId}/${failed.target?.roomId}/${failed.target?.threadId}"
    }

    override fun clearFailed() {
        said += "clear"
    }

    fun count(what: String) = said.count { it == what }
}

/** When the process is held, what its line shows, and what is said of a failure. Every task runs on the test's thread; time passes by [pass]. */
class UploadKeeperTest {
    private class Wait(val due: Long, val over: CompletableDeferred<Unit>)

    private class Source(override val serverId: String) : UploadSource {
        var now = UploadsSummary(0u, 0u, 0u, 0u, null)
        var closed = false
        var cancels = 0
        var stopped = false

        override fun summary(): UploadsSummary {
            check(!closed) { "a closed account was read" }
            return now
        }

        override suspend fun cancel() {
            cancels++
            if (stopped) throw FfiException.AccountStopped()
        }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val waits = ArrayList<Wait>()
    private var now = 0L
    private val hold = FakeHold()
    private val logs = ArrayList<String>()
    private val keeper = UploadKeeper(scope, hold, { logs += it }) { ms ->
        val wait = Wait(now + ms, CompletableDeferred())
        waits += wait
        wait.over.await()
    }

    @After
    fun stop() {
        scope.cancel()
        assertEquals(emptyList<String>(), logs)
    }

    private fun pass(ms: Long) {
        val until = now + ms
        while (true) {
            val next = waits.filter { it.due <= until }.minByOrNull { it.due } ?: break
            waits -= next
            now = next.due
            next.over.complete(Unit)
        }
        now = until
    }

    private fun source(id: String = "a") = Source(id).also(keeper::accountOpened)

    /** The facade's numbers, then the state that counts them. */
    private fun Source.sends(active: Int, sent: Int = 0, total: Int = 0) {
        now = now.copy(active = active.toUInt(), sent = sent.toULong(), total = total.toULong())
        keeper.accountActive(this, active)
    }

    private fun Source.fails(rid: String, tmid: String? = null) {
        now = now.copy(failures = now.failures + 1u, lastFailure = FailedUpload(rid, tmid))
    }

    private val lines get() = hold.said.filter { it.startsWith("line") }

    @Test
    fun theHoldBeginsWithTheFirstUpload() {
        val a = source()
        a.sends(0)
        assertEquals(emptyList<String>(), hold.said)
        a.sends(1, 0, 200)
        assertEquals(listOf("begin", "line 1 0"), hold.said)
    }

    /** The app closed: the hold ends at once, none begins and nothing is said; what was accepted is not cancelled. */
    @Test
    fun aClosedAppHoldsNothingAndCancelsNothing() {
        val a = source()
        a.sends(1)
        keeper.toForeground()
        val cancels = keeper.cancels
        keeper.close()
        assertTrue(keeper.closed)
        assertEquals(1, hold.count("end"))
        assertFalse(keeper.held)
        assertEquals(JobStart(run = false, sayMaybe = false), keeper.jobStarted(ownProcess = false))
        a.sends(2)
        keeper.toBackground()
        a.fails("R1")
        a.sends(0)
        pass(5000)
        assertEquals(1, hold.count("begin"))
        assertFalse(hold.said.any { it.startsWith("failed") })
        // Open again: as before.
        keeper.toForeground()
        keeper.open()
        a.sends(1)
        assertEquals(2, hold.count("begin"))
        assertEquals(0, a.cancels)
        assertEquals(cancels, keeper.cancels)
    }

    @Test
    fun severalSendsShareOneHold() {
        val a = source()
        a.sends(1)
        a.sends(2)
        a.sends(0)
        pass(UploadKeeper.END_DELAY_MS - 1)
        a.sends(1)
        pass(5000)
        assertEquals(1, hold.count("begin"))
        assertEquals(0, hold.count("end"))
        // The next end waits its own second.
        a.sends(0)
        pass(UploadKeeper.END_DELAY_MS - 1)
        assertEquals(0, hold.count("end"))
        pass(1)
        assertEquals(1, hold.count("end"))
    }

    @Test
    fun itEndsASecondAfterTheLast() {
        val a = source()
        a.sends(1)
        a.sends(0)
        pass(UploadKeeper.END_DELAY_MS - 1)
        assertFalse("end" in hold.said)
        assertTrue(keeper.held)
        pass(1)
        assertEquals("end", hold.said.last())
        assertFalse(keeper.held)
        // Nothing is read or waited for any more.
        pass(1000)
        assertEquals(0, waits.size)
        a.sends(1)
        assertEquals(2, hold.count("begin"))
    }

    @Test
    fun twoAccountsOneHold() {
        val a = source("a")
        val b = source("b")
        a.sends(1, 10, 100)
        b.sends(1, 40, 100)
        a.sends(0)
        pass(3000)
        assertEquals(1, hold.count("begin"))
        assertEquals(0, hold.count("end"))
        b.sends(0)
        pass(1000)
        assertEquals(1, hold.count("end"))
    }

    @Test
    fun aRefusedStartIsTriedOnceMoreAtHome() {
        hold.refuse = true
        keeper.toForeground()
        val a = source()
        a.sends(1)
        // A state that counts the same asks nothing.
        a.sends(1)
        assertEquals(1, hold.count("refused"))
        assertFalse(keeper.held)
        hold.refuse = false
        keeper.toBackground()
        assertEquals(1, hold.count("begin"))
        assertTrue(keeper.held)
    }

    @Test
    fun aHoldUnderWayIsNotAskedForAgainAtHome() {
        val a = source()
        a.sends(1)
        keeper.toBackground()
        assertEquals(1, hold.count("begin"))
        a.sends(0)
        pass(1000)
        keeper.toBackground()
        assertEquals(1, hold.count("begin"))
    }

    @Test
    fun onlyChangesReachTheNotification() {
        val a = source()
        a.sends(1, 0, 1000)
        a.now = a.now.copy(sent = 4u)
        pass(3000)
        assertEquals(listOf("line 1 0"), lines)
        a.now = a.now.copy(sent = 500u)
        pass(3000)
        assertEquals(listOf("line 1 0", "line 1 50"), lines)
    }

    /** A file being checked has no size yet: the bar turns, and one that stood stays. */
    @Test
    fun anUnknownSizeIsNoNumber() {
        val a = source()
        a.sends(1)
        assertEquals(listOf("line 1 null"), lines)
        a.sends(1, 30, 100)
        pass(1000)
        a.sends(1, 0, 0)
        pass(1000)
        assertEquals(listOf("line 1 null", "line 1 30"), lines)
    }

    /** A file that ends leaves both numbers: 12 of 20 becomes 2 of 10, the bar goes on. */
    @Test
    fun theBarNeverGoesBack() {
        val a = source()
        a.sends(2, 12, 20)
        a.sends(1, 2, 10)
        pass(1000)
        assertEquals(listOf("line 2 60", "line 1 60"), lines)
        a.sends(1, 5, 10)
        pass(1000)
        assertEquals("line 1 75", lines.last())
        // A new file makes it more to send: the bar waits.
        a.sends(2, 5, 110)
        pass(1000)
        assertEquals("line 2 75", lines.last())
        // One ends and one as large begins between two looks: only the bytes sent tell.
        a.sends(2, 100, 110)
        pass(1000)
        a.sends(2, 0, 110)
        pass(1000)
        assertEquals(lines.map { it.substringAfterLast(' ').toInt() }.sorted(), lines.map { it.substringAfterLast(' ').toInt() })
    }

    /** An end that an upload called off does not end the next one early. */
    @Test
    fun eachEndWaitsItsOwnSecond() {
        val a = source()
        a.sends(1)
        a.sends(0)
        pass(500)
        a.sends(1)
        a.sends(0)
        pass(999)
        assertEquals(0, hold.count("end"))
        pass(1)
        assertEquals(1, hold.count("end"))
    }

    /** The look of a hold that is over does not go on in the next: one hold, one wait. */
    @Test
    fun oneHoldLooksOnceASecond() {
        val a = source()
        a.sends(1)
        pass(900)
        a.sends(0)
        pass(1050)
        assertEquals(1, hold.count("end"))
        a.sends(1)
        pass(3000)
        assertEquals(2, hold.count("begin"))
        assertEquals(1, waits.size)
    }

    /** What left the numbers counts as sent: a failed file's whole size, and the bytes of one replaced by another as large. */
    @Test
    fun theBytesOfAFileThatLeftCount() {
        val a = source()
        a.sends(2, 60, 200)
        a.sends(1, 50, 100)
        pass(1000)
        assertEquals(listOf("line 2 30", "line 1 75"), lines)
        val b = source("b")
        a.sends(0)
        pass(1000)
        b.sends(2, 100, 110)
        b.sends(2, 0, 110)
        pass(1000)
        b.sends(2, 95, 110)
        pass(1000)
        assertEquals("line 2 92", lines.last())
    }

    /** The next hold starts from nothing. */
    @Test
    fun aNewHoldHasABarOfItsOwn() {
        val a = source()
        a.sends(1, 90, 100)
        a.sends(0)
        pass(1000)
        a.sends(1, 10, 100)
        assertEquals("line 1 10", lines.last())
    }

    @Test
    fun failuresInTheBackgroundAreToldOnceAtTheEnd() {
        val a = source("a")
        val b = source("b")
        keeper.toForeground()
        a.sends(2)
        b.sends(1)
        keeper.toBackground()
        a.fails("r1")
        a.sends(1)
        b.fails("r2", "t2")
        b.sends(0)
        pass(3000)
        assertFalse(hold.said.any { it.startsWith("failed") })
        a.sends(0)
        pass(5000)
        a.sends(0)
        assertEquals(listOf("failed 2 b/r2/t2"), hold.said.filter { it.startsWith("failed") })
    }

    /** A swiped app's process dies with the hold. */
    @Test
    fun theFailureIsToldBeforeTheHoldEnds() {
        val a = source()
        a.sends(1)
        keeper.toBackground()
        a.fails("r1")
        a.sends(0)
        pass(1000)
        assertEquals(listOf("failed 1 a/r1/null", "end"), hold.said.takeLast(2))
        // Also one that no state showed: the file before the end waits no more.
        a.sends(1)
        a.sends(0)
        a.fails("r3")
        pass(1000)
        assertEquals(listOf("failed 2 a/r3/null", "end"), hold.said.takeLast(2))
    }

    @Test
    fun failuresOnScreenAreNot() {
        val a = source()
        keeper.toForeground()
        a.sends(1)
        a.fails("r1")
        a.sends(0)
        pass(1000)
        // What failed before the app was left was seen there.
        keeper.toBackground()
        a.sends(1)
        a.sends(0)
        pass(1000)
        assertFalse(hold.said.any { it.startsWith("failed") })
        // Back before the end: the room shows it.
        a.sends(1)
        a.fails("r1")
        keeper.toForeground()
        a.sends(0)
        pass(1000)
        assertFalse(hold.said.any { it.startsWith("failed") })
    }

    @Test
    fun theReturnTakesTheFailureAway() {
        val a = source()
        keeper.toBackground()
        a.sends(1)
        a.fails("r1")
        a.sends(0)
        keeper.toForeground()
        assertEquals("clear", hold.said.last())
        // The next time in the background counts anew.
        keeper.toBackground()
        a.sends(1)
        a.fails("r2")
        a.sends(0)
        assertEquals("failed 1 a/r2/null", hold.said.last())
    }

    /** Failed on the screen, between two looks at the numbers: seen there. */
    @Test
    fun aFailureJustBeforeTheAppIsLeftIsNotSaid() {
        val a = source()
        keeper.toForeground()
        a.sends(2)
        a.fails("r1")
        keeper.toBackground()
        a.sends(0)
        pass(1000)
        assertFalse(hold.said.any { it.startsWith("failed") })
    }

    /** A sign-out ends the uploads without a failure; an account removed and added counts from 0. */
    @Test
    fun aSignOutIsNoFailure() {
        val a = source()
        a.fails("r0")
        a.fails("r0")
        a.sends(1)
        keeper.toBackground()
        a.now = a.now.copy(lastFailure = null)
        a.sends(0)
        pass(1000)
        assertFalse(hold.said.any { it.startsWith("failed") })
        keeper.accountGone(a)
        a.closed = true
        val again = source()
        again.sends(1)
        again.fails("r1")
        again.sends(0)
        assertEquals("failed 1 a/r1/null", hold.said.last())
    }

    /** An account that is gone counts no more, is not read, and a late state of it changes nothing. */
    @Test
    fun aGoneAccountEndsItsHold() {
        val a = source()
        a.sends(1)
        keeper.accountGone(a)
        a.closed = true
        keeper.accountActive(a, 1)
        pass(1000)
        assertEquals("end", hold.said.last())
        keeper.toBackground()
        pass(3000)
        assertEquals(1, hold.count("begin"))
    }

    @Test
    fun cancelReachesEveryAccount() {
        val a = source("a").also { it.stopped = true }
        val b = source("b")
        a.sends(1)
        val before = keeper.cancels
        keeper.cancelAll()
        assertEquals(listOf(1, 1), listOf(a.cancels, b.cancels))
        assertEquals(before + 1, keeper.cancels)
        // The class of the refusal, nothing else.
        assertEquals(listOf("cancel uploads: AccountStopped"), logs)
        logs.clear()
    }

    /** A file accepted after the cancel: its account's uploads once more, no one else's, and no new cancel for the sheets. */
    @Test
    fun aCancelAgainIsOneAccounts() = runBlocking<Unit> {
        val a = source("a").also { it.stopped = true }
        val b = source("b")
        keeper.cancelAgain("a")
        assertEquals(listOf(1, 0), listOf(a.cancels, b.cancels))
        assertEquals(0, keeper.cancels)
        assertEquals(listOf("cancel uploads: AccountStopped"), logs)
        logs.clear()
    }

    @Test
    fun aForeignJobSaysMaybe() {
        assertEquals(JobStart(run = false, sayMaybe = true), keeper.jobStarted(ownProcess = false))
        source().sends(1)
        assertEquals(JobStart(run = true, sayMaybe = true), keeper.jobStarted(ownProcess = false))
    }

    /** The system starts it again while there are uploads, and only then. */
    @Test
    fun aStoppedHoldComesBackForItsUploads() {
        val a = source()
        assertFalse(keeper.jobStopped())
        a.sends(1)
        assertTrue(keeper.jobStopped())
        assertEquals(JobStart(run = true, sayMaybe = false), keeper.jobStarted(ownProcess = true))
        a.sends(0)
        assertFalse("end" in hold.said)
        // Stopped in its last second: it ends at once, and a new upload asks anew.
        assertFalse(keeper.jobStopped())
        assertEquals("end", hold.said.last())
        a.sends(1)
        assertEquals(2, hold.count("begin"))
        pass(3000)
        assertEquals(1, hold.count("end"))
    }

    /** While it is stopped nothing keeps a swiped app's process: what failed is said and the hold taken back without a wait. */
    @Test
    fun aStoppedHoldEndsWithItsLastUpload() {
        val a = source()
        a.sends(1)
        keeper.toBackground()
        assertTrue(keeper.jobStopped())
        a.fails("r1")
        a.sends(0)
        assertEquals(listOf("failed 1 a/r1/null", "end"), hold.said.takeLast(2))
        assertFalse(keeper.held)
        pass(3000)
        assertEquals(1, hold.count("end"))
    }

    @Test
    fun anOwnJobWithoutWorkSaysNothing() {
        val a = source()
        a.sends(1)
        assertEquals(JobStart(run = true, sayMaybe = false), keeper.jobStarted(ownProcess = true))
        a.sends(0)
        assertEquals(JobStart(run = true, sayMaybe = false), keeper.jobStarted(ownProcess = true))
        pass(1000)
        assertFalse(keeper.held)
        assertEquals(JobStart(run = false, sayMaybe = false), keeper.jobStarted(ownProcess = true))
    }
}
