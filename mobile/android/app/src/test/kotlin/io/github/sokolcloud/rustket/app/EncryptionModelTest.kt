package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The encryption screens' model over a fake facade: the banner's "Later" and Retry; the
 * passphrase sheet (empty, busy, wrong, another failure, a stopped session, success, a second
 * tap, the value cleared on close, on a state change and in the background); the save screen
 * (the passphrase asked on open and on return, dropped on close and in the background, copied
 * only at a tap, the confirmation, each failure, closed when the state leaves); no passphrase in
 * a log line.
 */
class EncryptionModelTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val logs = CopyOnWriteArrayList<String>()
    private val unlocks = CopyOnWriteArrayList<String>()
    private val unlocksAnswered = AtomicInteger()
    private val reads = AtomicInteger()
    private val readsAnswered = AtomicInteger()
    private val saves = AtomicInteger()
    private val savesAnswered = AtomicInteger()
    private val retries = AtomicInteger()
    private val retriesAnswered = AtomicInteger()
    @Volatile private var unlockGate: CompletableDeferred<Unit>? = null
    @Volatile private var unlockError: Exception? = null
    @Volatile private var readGate: CompletableDeferred<Unit>? = null
    @Volatile private var readError: Exception? = null
    @Volatile private var passphrase = GENERATED

    // Per read (1, 2, …): a gate and the value it answers with; unset reads answer at once.
    private val readGates = java.util.concurrent.ConcurrentHashMap<Int, CompletableDeferred<String>>()
    @Volatile private var saveGate: CompletableDeferred<Unit>? = null
    @Volatile private var saveError: Exception? = null
    @Volatile private var retryGate: CompletableDeferred<Unit>? = null
    private val posted = CopyOnWriteArrayList<LocalizedText>()

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private val calls = object : EncryptionCalls {
        override suspend fun unlock(passphrase: String) {
            unlocks += passphrase
            try {
                unlockGate?.await()
                unlockError?.let { throw it }
            } finally {
                unlocksAnswered.incrementAndGet()
            }
        }

        override suspend fun passphrase(): String {
            val n = reads.incrementAndGet()
            try {
                // Held through a cancellation, as a facade call that has already run: its late answer is seen.
                withContext(NonCancellable) { readGate?.await() }
                readGates[n]?.let { return withContext(NonCancellable) { it.await() } }
                readError?.let { throw it }
                return passphrase
            } finally {
                readsAnswered.incrementAndGet()
            }
        }

        override suspend fun saved() {
            saves.incrementAndGet()
            try {
                saveGate?.await()
                saveError?.let { throw it }
            } finally {
                savesAnswered.incrementAndGet()
            }
        }

        override suspend fun retry() {
            retries.incrementAndGet()
            try {
                retryGate?.await()
            } finally {
                retriesAnswered.incrementAndGet()
            }
        }

        override suspend fun pending(): Boolean = false
    }

    private fun model(state: Encryption, holdMs: Long = EncryptionRules.SAVE_HOLD_MS): EncryptionModel =
        EncryptionModel(calls, scope, appScope, { logs += it }, holdMs, { posted += it }).also { it.stateChanged(state) }

    private fun noSecretLogged() {
        for (line in logs) {
            assertFalse(line, line.contains(TYPED) || line.contains(GENERATED) || line.contains("PASSPHRASE"))
        }
    }

    // The banner.

    @Test
    fun laterHidesTheBannerUntilTheStateLeaves() {
        val m = model(Encryption.PassphraseNeeded(false))
        assertFalse(m.bannerHidden.value)
        m.later()
        assertTrue(m.bannerHidden.value)
        // A wrong passphrase is the same state: still hidden.
        m.stateChanged(Encryption.PassphraseNeeded(true))
        assertTrue(m.bannerHidden.value)
        // Not known yet (a suspension, a restart): no change of state.
        m.stateChanged(Encryption.Loading)
        assertTrue(m.bannerHidden.value)
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertTrue(m.bannerHidden.value)
        // Settled elsewhere: forgotten.
        m.stateChanged(Encryption.Ready)
        assertFalse(m.bannerHidden.value)
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertFalse(m.bannerHidden.value)
        // "Later" in another state hides nothing.
        m.stateChanged(Encryption.PassphraseToSave)
        m.later()
        assertFalse(m.bannerHidden.value)
    }

    @Test
    fun aTripToTheBackgroundDoesNotBringTheBannerBack() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.later()
        // As the app does it: the screens' move, then the facade's suspension and resume.
        m.background()
        m.stateChanged(Encryption.Loading)
        m.foreground()
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertTrue(m.bannerHidden.value)
        // "Later" while not known yet, after the passphrase was asked: holds too.
        m.stateChanged(Encryption.Ready)
        m.stateChanged(Encryption.PassphraseNeeded(false))
        m.stateChanged(Encryption.Loading)
        m.later()
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertTrue(m.bannerHidden.value)
    }

    @Test
    fun retryRunsOnceAtATimeAndOnlyWhenOffered() = runBlocking<Unit> {
        val m = model(Encryption.Failed(EncryptionFailure.NETWORK, retrying = true))
        m.retry()
        assertEquals(0, retries.get())
        m.stateChanged(Encryption.Ready)
        m.retry()
        assertEquals(0, retries.get())
        m.stateChanged(Encryption.Failed(EncryptionFailure.SERVER, retrying = false))
        val gate = CompletableDeferred<Unit>().also { retryGate = it }
        m.retry()
        m.retrying.await("retry running") { it }
        m.retry()
        waitUntil("the call") { retries.get() == 1 }
        gate.complete(Unit)
        m.retrying.await("retry ended") { !it }
        assertEquals(1, retriesAnswered.get())
        assertEquals(1, retries.get())
    }

    // The passphrase sheet.

    @Test
    fun theSheetOpensOnlyWhenThePassphraseIsNeeded() {
        val m = model(Encryption.Ready)
        assertFalse(m.openUnlock())
        assertFalse(m.unlock.value.open)
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertTrue(m.open(EncryptionOpen.UNLOCK))
        assertTrue(m.unlock.value.open)
        assertNull(m.unlock.value.said)
        // Opened after a wrong one: says so.
        m.closeUnlock()
        m.stateChanged(Encryption.PassphraseNeeded(true))
        m.openUnlock()
        assertEquals(text("e2e.wrong_password"), m.unlock.value.said)
    }

    @Test
    fun anEmptyFieldSendsNothing() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.submit()
        assertFalse(m.unlock.value.busy)
        assertTrue(unlocks.isEmpty())
    }

    @Test
    fun successClosesTheSheetAndASecondTapSendsNothing() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        assertTrue(m.type(TYPED))
        val gate = CompletableDeferred<Unit>().also { unlockGate = it }
        m.submit()
        assertTrue(m.unlock.value.busy)
        // Busy: no second call, no typing.
        m.submit()
        assertFalse(m.type("more"))
        waitUntil("the unlock") { unlocks.size == 1 }
        gate.complete(Unit)
        m.unlock.await("closed") { !it.open }
        assertEquals(1, unlocksAnswered.get())
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("e2e.enabled_toast")), posted.toList())
        assertEquals(listOf(TYPED), unlocks.toList())
        assertTrue(m.unlock.value.typed.isEmpty)
        noSecretLogged()
    }

    @Test
    fun aWrongPassphraseEmptiesTheFieldAndKeepsTheSheet() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        unlockError = FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WRONG)
        m.submit()
        val s = m.unlock.await("answered") { !it.busy }
        assertTrue(s.open)
        assertTrue(s.typed.isEmpty)
        assertEquals(text("e2e.wrong_password"), s.said)
        assertTrue(s.wrong)
        // The state then says it too: nothing typed since is lost.
        m.type("next")
        m.stateChanged(Encryption.PassphraseNeeded(true))
        assertEquals("next", m.unlock.value.typed.value)
        noSecretLogged()
    }

    @Test
    fun theStateSayingWrongEmptiesTheFieldOfAnIdleSheet() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.stateChanged(Encryption.PassphraseNeeded(true))
        assertTrue(m.unlock.value.typed.isEmpty)
        assertEquals(text("e2e.wrong_password"), m.unlock.value.said)
        // The same state again changes nothing.
        m.type("x")
        m.stateChanged(Encryption.PassphraseNeeded(true))
        assertEquals("x", m.unlock.value.typed.value)
    }

    @Test
    fun anotherFailureKeepsTheValueWithItsSentence() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        unlockError = FfiException.Network("NETWORK-REASON")
        m.submit()
        val s = m.unlock.await("answered") { !it.busy }
        assertTrue(s.open)
        assertEquals(TYPED, s.typed.value)
        assertEquals(text("e2e.unlock_failed"), s.said)
        assertEquals(text("errors.network"), s.detail)
        // A session stopped under the call: kept, and said.
        unlockError = FfiException.NotConnected()
        m.submit()
        waitUntil("the second call") { unlocksAnswered.get() == 2 }
        val stopped = m.unlock.await("answered again") { !it.busy && it.said == text("mobile.admin.not_connected") }
        assertEquals(TYPED, stopped.typed.value)
        assertNull(stopped.detail)
        unlockError = FfiException.NotSignedIn()
        m.submit()
        val out = m.unlock.await("answered a third time") { !it.busy && it.said == text("mobile.error.not_signed_in") }
        assertEquals(TYPED, out.typed.value)
        assertEquals(3, unlocks.size)
        noSecretLogged()
    }

    @Test
    fun closingDropsTheValueAndALateAnswerSaysNothing() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        val gate = CompletableDeferred<Unit>().also { unlockGate = it }
        unlockError = FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WRONG)
        m.submit()
        waitUntil("the call") { unlocks.size == 1 }
        m.closeUnlock()
        assertFalse(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
        m.openUnlock()
        gate.complete(Unit)
        waitUntil("answered") { m.answersSeen == 1 }
        // The reopened sheet is not the one the answer was for.
        val s = m.unlock.value
        assertTrue(s.open)
        assertNull(s.said)
        assertFalse(s.busy)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun anUnlockIsSaidAlsoWhenTheStateClosedTheSheetFirst() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        val gate = CompletableDeferred<Unit>().also { unlockGate = it }
        m.submit()
        waitUntil("the call") { unlocks.size == 1 }
        m.stateChanged(Encryption.Ready)
        assertFalse(m.unlock.value.open)
        assertTrue(posted.isEmpty())
        gate.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("e2e.enabled_toast")), posted.toList())
        assertFalse(m.unlock.value.open)
    }

    @Test
    fun theStateLeavingClosesTheSheet() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.stateChanged(Encryption.Ready)
        assertFalse(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
    }

    @Test
    fun theBackgroundEmptiesTheField() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.background()
        assertTrue(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
        m.foreground()
        assertTrue(m.unlock.value.typed.isEmpty)
        // Said until the next letter.
        assertTrue(m.unlock.value.cleared)
        m.background()
        assertTrue(m.unlock.value.cleared)
        assertTrue(m.type("x"))
        assertFalse(m.unlock.value.cleared)
        m.closeUnlock()
        // An empty field had nothing to lose.
        m.openUnlock()
        m.background()
        assertFalse(m.unlock.value.cleared)
    }

    @Test
    fun theSheetStaysThroughLoading() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.background()
        m.stateChanged(Encryption.Loading)
        m.foreground()
        val s = m.unlock.value
        assertTrue(s.open)
        assertTrue(s.waiting)
        assertTrue(s.typed.isEmpty)
        // Typing goes on; the action does nothing until the state asks again.
        assertTrue(m.type(TYPED))
        m.submit()
        assertFalse(m.unlock.value.busy)
        assertTrue(unlocks.isEmpty())
        m.stateChanged(Encryption.PassphraseNeeded(false))
        assertFalse(m.unlock.value.waiting)
        assertEquals(TYPED, m.unlock.value.typed.value)
        // Settled elsewhere: it closes.
        m.stateChanged(Encryption.Loading)
        assertTrue(m.unlock.value.open)
        m.stateChanged(Encryption.Ready)
        assertFalse(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
    }

    @Test
    fun theFieldIsBounded() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type("a".repeat(EncryptionRules.MAX_PASSPHRASE + 10))
        assertEquals(EncryptionRules.MAX_PASSPHRASE, m.unlock.value.typed.value.length)
    }

    @Test
    fun laterInTheSheetClosesItAndHidesTheBanner() {
        val m = model(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.later()
        assertFalse(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
        assertTrue(m.bannerHidden.value)
    }

    // The save screen.

    @Test
    fun thePassphraseIsAskedOnOpenAndDroppedOnClose() = runBlocking<Unit> {
        val m = model(Encryption.Ready)
        assertFalse(m.openSave())
        assertEquals(0, reads.get())
        m.stateChanged(Encryption.PassphraseToSave)
        assertNull(m.copyText())
        assertTrue(m.open(EncryptionOpen.SAVE))
        val s = m.save.await("shown") { it.passphrase != null }
        assertEquals(GENERATED, s.passphrase!!.value)
        assertEquals(1, reads.get())
        // A second open asks nothing.
        m.openSave()
        assertEquals(1, reads.get())
        assertEquals(GENERATED, m.copyText())
        m.closeSave()
        assertFalse(m.save.value.open)
        assertNull(m.save.value.passphrase)
        assertNull(m.copyText())
        noSecretLogged()
    }

    @Test
    fun theBackgroundDropsThePassphraseAndTheReturnAsksAgain() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.background()
        assertNull(m.save.value.passphrase)
        assertNull(m.copyText())
        assertTrue(m.save.value.open)
        assertEquals(1, reads.get())
        m.foreground()
        m.save.await("shown again") { it.passphrase != null }
        assertEquals(2, reads.get())
    }

    @Test
    fun anAnswerArrivingInTheBackgroundIsDropped() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        val gate = CompletableDeferred<Unit>().also { readGate = it }
        m.openSave()
        waitUntil("the read") { reads.get() == 1 }
        m.background()
        gate.complete(Unit)
        waitUntil("answered") { m.answersSeen == 1 }
        assertNull(m.save.value.passphrase)
        // Opened in the background: nothing is asked until the return.
        m.closeSave()
        readGate = null
        m.openSave()
        assertEquals(1, reads.get())
        m.foreground()
        m.save.await("shown") { it.passphrase != null }
        assertEquals(2, reads.get())
    }

    @Test
    fun theSaveScreenStaysThroughLoadingAndAsksAgain() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        // Home: dropped; the suspension: not known yet; the return: nothing asked while it is not known.
        m.background()
        m.stateChanged(Encryption.Loading)
        m.foreground()
        var s = m.save.value
        assertTrue(s.open)
        assertTrue(s.waiting)
        assertNull(s.passphrase)
        assertFalse(s.loading)
        assertEquals(1, reads.get())
        // It waits again: asked and shown.
        m.stateChanged(Encryption.PassphraseToSave)
        s = m.save.await("shown again") { it.passphrase != null }
        assertFalse(s.waiting)
        assertEquals(2, reads.get())
        // Not known while shown (a reconnect): the passphrase goes, the screen stays.
        m.stateChanged(Encryption.Loading)
        assertTrue(m.save.value.open)
        assertNull(m.save.value.passphrase)
        assertNull(m.copyText())
        // Settled elsewhere: it closes.
        m.stateChanged(Encryption.Ready)
        assertFalse(m.save.value.open)
    }

    @Test
    fun aReadAnsweringAfterTheStateWentLoadingIsDropped() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        val held = CompletableDeferred<String>().also { readGates[1] = it }
        m.openSave()
        waitUntil("the read") { reads.get() == 1 }
        m.stateChanged(Encryption.Loading)
        held.complete("STALE-PASSPHRASE")
        waitUntil("answered") { m.answersSeen == 1 }
        assertNull(m.save.value.passphrase)
        assertTrue(m.save.value.waiting)
        m.stateChanged(Encryption.PassphraseToSave)
        assertEquals(GENERATED, m.save.await("shown") { it.passphrase != null }.passphrase!!.value)
    }

    @Test
    fun aReadForAnEarlierVisitIsDropped() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        val first = CompletableDeferred<String>().also { readGates[1] = it }
        val second = CompletableDeferred<String>().also { readGates[2] = it }
        m.openSave()
        waitUntil("the first read") { reads.get() == 1 }
        m.closeSave()
        m.openSave()
        waitUntil("the second read") { reads.get() == 2 }
        first.complete("EARLIER-PASSPHRASE")
        waitUntil("the first answer") { m.answersSeen == 1 }
        assertNull(m.save.value.passphrase)
        assertTrue(m.save.value.loading)
        second.complete(GENERATED)
        assertEquals(GENERATED, m.save.await("shown") { it.passphrase != null }.passphrase!!.value)
    }

    @Test
    fun aFailedReadSaysSoAndRetries() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        readError = FfiException.NotConnected()
        m.openSave()
        val failed = m.save.await("failed") { it.readFailure != null }
        assertEquals(text("mobile.e2e.show_failed"), failed.readFailure)
        assertEquals(text("mobile.admin.not_connected"), failed.readDetail)
        assertNull(failed.passphrase)
        readError = null
        m.retryRead()
        m.save.await("shown") { it.passphrase != null }
        assertNull(m.save.value.readFailure)
        assertEquals(2, reads.get())
    }

    @Test
    fun savedAsksFirstAndClosesAfterOk() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        // No call without the confirmation.
        m.confirmSaved()
        assertEquals(0, saves.get())
        m.askSaved()
        assertTrue(m.save.value.confirming)
        m.dismissSaved()
        assertFalse(m.save.value.confirming)
        m.askSaved()
        val gate = CompletableDeferred<Unit>().also { saveGate = it }
        m.confirmSaved()
        assertTrue(m.save.value.saving)
        m.confirmSaved()
        m.askSaved()
        waitUntil("the call") { saves.get() == 1 }
        gate.complete(Unit)
        m.save.await("closed") { !it.open }
        assertEquals(1, savesAnswered.get())
        assertEquals(1, saves.get())
        assertNull(m.save.value.passphrase)
    }

    @Test
    fun aFailedSaveSaysSoAndRetries() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.askSaved()
        saveError = FfiException.Internal("INTERNAL-REASON")
        m.confirmSaved()
        val failed = m.save.await("failed") { !it.saving && it.said != null }
        assertEquals(text("e2e.save_failed"), failed.said)
        assertEquals(text("mobile.error.internal"), failed.detail)
        assertTrue(failed.open)
        assertEquals(GENERATED, failed.passphrase!!.value)
        saveError = FfiException.NotConnected()
        m.confirmSaved()
        waitUntil("the second call") { savesAnswered.get() == 2 }
        m.save.await("failed again") { !it.saving && it.detail == text("mobile.admin.not_connected") }
        saveError = null
        m.confirmSaved()
        m.save.await("closed") { !it.open }
        assertEquals(3, saves.get())
        noSecretLogged()
    }

    @Test
    fun savedHoldsTheScreenForAWhileOnly() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.askSaved()
        val gate = CompletableDeferred<Unit>().also { saveGate = it }
        m.confirmSaved()
        // Held: "Later" and Back do nothing.
        assertTrue(m.save.value.holding)
        m.closeSave()
        assertTrue(m.save.value.open)
        gate.complete(Unit)
        m.save.await("closed") { !it.open }
        // A save that hangs: after the hold the screen can be left; the answer then says nothing.
        val n = model(Encryption.PassphraseToSave, holdMs = 50)
        n.openSave()
        n.save.await("shown") { it.passphrase != null }
        n.askSaved()
        val hung = CompletableDeferred<Unit>().also { saveGate = it }
        saveError = FfiException.Timeout()
        n.confirmSaved()
        n.save.await("let go") { it.saving && !it.holding }
        n.closeSave()
        assertFalse(n.save.value.open)
        hung.complete(Unit)
        waitUntil("answered") { n.answersSeen == 2 }
        assertFalse(n.save.value.open)
        assertNull(n.save.value.said)
    }

    @Test
    fun aSaveForAnEarlierVisitSaysNothing() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave, holdMs = 0)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.askSaved()
        val gate = CompletableDeferred<Unit>().also { saveGate = it }
        saveError = FfiException.Internal("x")
        m.confirmSaved()
        m.save.await("let go") { !it.holding }
        m.closeSave()
        m.openSave()
        m.save.await("shown again") { it.passphrase != null }
        val seen = m.answersSeen
        gate.complete(Unit)
        waitUntil("answered") { m.answersSeen == seen + 1 }
        val s = m.save.value
        assertTrue(s.open)
        assertNull(s.said)
        assertFalse(s.saving)
    }

    @Test
    fun theStateLeavingClosesTheScreen() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        // Another device saved it, or a sign-out.
        m.stateChanged(Encryption.Ready)
        assertFalse(m.save.value.open)
        assertNull(m.save.value.passphrase)
        m.stateChanged(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.stateChanged(Encryption.Off)
        assertFalse(m.save.value.open)
    }

    @Test
    fun closeScreensClosesBoth() = runBlocking<Unit> {
        val m = model(Encryption.PassphraseToSave)
        m.openSave()
        m.save.await("shown") { it.passphrase != null }
        m.closeScreens()
        assertFalse(m.save.value.open)
        assertNull(m.save.value.passphrase)
        m.stateChanged(Encryption.PassphraseNeeded(false))
        m.openUnlock()
        m.type(TYPED)
        m.closeScreens()
        assertFalse(m.unlock.value.open)
        assertTrue(m.unlock.value.typed.isEmpty)
        assertFalse(m.toString().contains(TYPED))
    }

    private companion object {
        const val TYPED = "TYPED-PASSPHRASE-MARK"
        const val GENERATED = "GENERATED-PASSPHRASE-MARK"
    }
}
