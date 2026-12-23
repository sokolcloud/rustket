package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnEmail
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.PasswordRule
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.future.asCompletableFuture
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A change the fake facade got: which call, the value, the factor and the proof (test markers only). */
class SentChange(val call: String, val value: String, val factor: CredentialFactor, val proof: String?) {
    // Never the value or the proof, also in a test's failure message.
    override fun toString(): String = "SentChange($call, $factor)"
}

/** Every text of [t], its arguments' texts included (to search a sentence for a marker). */
fun allTexts(t: LocalizedText): List<String> = listOf(t.key) + t.args.flatMap { a ->
    when (val v = a.value) {
        is TextValue.Text -> listOf(v.value)
        is TextValue.Count -> listOf(v.value.toString())
        is TextValue.Localized -> allTexts(v.value)
    }
}

/**
 * The credentials sheet's model over a fake facade and the real profile screen's model: each
 * factor's prompt, no code asked without a tap and one per tap, the rules list from
 * `check_password` per change (absent while the policy is not known), one change per tap with the
 * shown factor, one call at a time across the sheet and the profile's writes, each outcome (what
 * stays, what is emptied, what closes, what is read again), the unknown answer sending nothing
 * again, closing not stopping a change, a restored model empty and silent, a locked sheet, and no
 * secret in a state, a log line or a snackbar.
 */
class CredentialModelTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val logs = CopyOnWriteArrayList<String>()
    private val sent = CopyOnWriteArrayList<SentChange>()
    private val answered = AtomicInteger()
    private val codeRequests = AtomicInteger()
    private val codesAnswered = AtomicInteger()
    private val profileReads = AtomicInteger()
    private val policyReads = AtomicInteger()
    private val checks = AtomicInteger()
    private val profileWrites = CopyOnWriteArrayList<String>()
    @Volatile private var current: OwnProfile = credProfile()
    @Volatile private var policy: PasswordPolicy = PasswordPolicy(listOf(PasswordRule.MinLength(8u), PasswordRule.Number))
    @Volatile private var policyError: FfiException? = null
    @Volatile private var policyGate: CompletableDeferred<Unit>? = null
    @Volatile private var policyKept = false
    @Volatile private var changeGate: CompletableDeferred<Unit>? = null
    @Volatile private var changeAnswer: (SentChange) -> Unit = {}
    @Volatile private var codeGate: CompletableDeferred<Unit>? = null
    @Volatile private var codeError: FfiException? = null
    @Volatile private var saveGate: CompletableDeferred<Unit>? = null
    @Volatile private var lastCheck: Pair<String, String>? = null
    @Volatile private var profileError: FfiException? = null
    private val readGates = java.util.concurrent.ConcurrentLinkedQueue<CompletableDeferred<Unit>>()

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private val calls = object : CredentialCalls {
        override suspend fun profile(): OwnProfile {
            profileReads.incrementAndGet()
            // What this read answers is taken when it is asked; a queued gate holds it, also through
            // a cancellation (as a facade call that has already run), so that its late answer is seen.
            val answer = current
            val failure = profileError
            readGates.poll()?.asCompletableFuture()?.get(10, java.util.concurrent.TimeUnit.SECONDS)
            failure?.let { throw it }
            return answer
        }

        override suspend fun passwordPolicy(): PasswordPolicy {
            policyReads.incrementAndGet()
            policyGate?.await()
            policyError?.let { throw it }
            policyKept = true
            return policy
        }

        // The facade's check, as far as these tests need it: the kept policy's rules.
        override fun checkPassword(new: String, confirm: String): PasswordCheck {
            checks.incrementAndGet()
            lastCheck = new to confirm
            val unmet = if (!policyKept) {
                emptyList()
            } else {
                policy.rules.filter {
                    when (it) {
                        is PasswordRule.MinLength -> new.length < it.min.toInt()
                        PasswordRule.Number -> new.none(Char::isDigit)
                        else -> false
                    }
                }
            }
            return PasswordCheck(policyKept, unmet, new != confirm, new.isEmpty(), new.length > 1024)
        }

        override suspend fun requestProfileCode() {
            codeRequests.incrementAndGet()
            try {
                codeGate?.await()
                codeError?.let { throw it }
            } finally {
                codesAnswered.incrementAndGet()
            }
        }

        private suspend fun change(c: SentChange, applied: OwnProfile): OwnProfile {
            sent += c
            try {
                changeGate?.await()
                changeAnswer(c)
                current = applied
                return applied
            } finally {
                answered.incrementAndGet()
            }
        }

        override suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile =
            change(SentChange("password", newPassword, factor, proof), current)

        override suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile =
            change(SentChange("email", address, factor, proof), current.copy(email = OwnEmail(address, false)))

        override suspend fun resetKeys(factor: CredentialFactor, proof: String?) {
            change(SentChange("reset", "", factor, proof), current)
        }
    }

    @Volatile private var screenError: FfiException? = null

    private val profileCalls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile {
            screenError?.let { throw it }
            return current
        }

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, edits.name != null || edits.nickname != null || edits.bio != null)

        override suspend fun save(edits: ProfileEdits): OwnProfile {
            profileWrites += "save"
            saveGate?.await()
            return current
        }

        override suspend fun setAvatar(file: FileToSend) {
            profileWrites += "avatar"
        }

        override suspend fun resetAvatar() {
            profileWrites += "reset"
        }
    }

    private fun profileModel() = ProfileModel(
        profileCalls,
        CoroutineScope(scope.coroutineContext + SupervisorJob()),
        appScope,
        stage = { _, _ -> throw IllegalStateException() },
        dropCopy = {},
        post = { posted += it },
        log = { logs += it },
    )

    /** The profile screen open and read, and the sheet's model over it. */
    private val resets = AtomicInteger()

    private suspend fun models(): Pair<ProfileModel, CredentialModel> {
        val p = profileModel()
        p.open()
        p.state.await("profile read") { it.open && it.profile != null && !it.loading }
        val c = CredentialModel(
            calls,
            p,
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            appScope,
            post = { posted += it },
            log = { logs += it },
            keysReset = { resets.incrementAndGet() },
        )
        return p to c
    }

    private suspend fun opened(c: CredentialModel, kind: CredentialKind): CredentialState {
        c.open(kind)
        return c.state.await("sheet read") { it.kind == kind && !it.loading && it.profile != null && !it.policyReading }
    }

    private fun same(what: String, expected: Any?, actual: Any?) = assertTrue("$what differs", expected == actual)

    /** [condition] holds for the whole of a short window (something must not happen). */
    private fun holds(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertTrue(what, condition())
            Thread.sleep(10)
        }
    }

    private fun typePassword(c: CredentialModel, pw: String = "Secret-123") {
        assertTrue(c.type(CredentialField.NEW_PASSWORD, pw))
        assertTrue(c.type(CredentialField.CONFIRM, pw))
    }

    @Test
    fun eachFactorShowsItsPromptFromTheProfileReadAtOpen() = runBlocking<Unit> {
        for (factor in CredentialFactor.entries) {
            current = credProfile(factor)
            val (_, c) = models()
            val before = profileReads.get()
            val s = opened(c, CredentialKind.EMAIL)
            assertEquals(factor, s.factor)
            assertTrue(profileReads.get() > before)
            assertEquals(factor == CredentialFactor.PASSWORD || factor == CredentialFactor.TOTP, CredentialRules.showsProof(s.factor, s.code))
            assertEquals(factor == CredentialFactor.EMAIL, CredentialRules.asksForCode(s.factor))
            c.close()
        }
    }

    @Test
    fun noCodeIsAskedWithoutATapAndOnePerTap() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.EMAIL)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        assertTrue(c.type(CredentialField.ADDRESS, "x"))
        holds("no code asked without a tap") { codeRequests.get() == 0 }
        val gate = CompletableDeferred<Unit>().also { codeGate = it }
        c.requestCode()
        c.requestCode()
        c.requestCode()
        waitUntil("one request") { codeRequests.get() == 1 }
        assertEquals(CodeStep.SENDING, c.state.value.code)
        gate.complete(Unit)
        c.state.await("sent") { it.code == CodeStep.SENT }
        assertEquals(1, codeRequests.get())
        // "Send a new code": one more per tap; a wait is said and the code sent before stays usable.
        codeGate = null
        codeError = FfiException.RateLimited(30_000u)
        c.requestCode()
        val s = c.state.await("refused") { it.codeSaid != null }
        assertEquals(2, codeRequests.get())
        assertEquals("account.tfa_rate_limited", s.codeSaid!!.key)
        assertEquals(CodeStep.SENT, s.code)
        // A failure before any code: back to "Send code".
        c.close()
        codeError = FfiException.Network("x")
        opened(c, CredentialKind.EMAIL)
        c.requestCode()
        val failed = c.state.await("failed") { it.codeSaid != null }
        assertEquals(CodeStep.NOT_SENT, failed.code)
        assertEquals(3, codeRequests.get())
        // Not for another factor.
        c.close()
        current = credProfile(CredentialFactor.PASSWORD)
        opened(c, CredentialKind.EMAIL)
        c.requestCode()
        holds("no code for another factor") { codeRequests.get() == 3 }
    }

    @Test
    fun theRulesListFollowsTheCheckPerChangeAndIsAbsentWhileThePolicyIsNotKnown() = runBlocking<Unit> {
        val (_, c) = models()
        val gate = CompletableDeferred<Unit>().also { policyGate = it }
        c.open(CredentialKind.PASSWORD)
        c.state.await("profile read") { it.profile != null && it.policyReading }
        assertNull(CredentialRules.rules(c.state.value.policy, c.state.value.check))
        val before = checks.get()
        assertTrue(c.type(CredentialField.NEW_PASSWORD, "abc"))
        assertEquals(before + 1, checks.get())
        same("checked text", "abc" to "", lastCheck)
        assertTrue(c.type(CredentialField.CONFIRM, "abc"))
        assertEquals(before + 2, checks.get())
        same("checked text", "abc" to "abc", lastCheck)
        // Not known: the server checks; nothing of the app's own holds Submit back.
        assertTrue(c.canSubmit())
        gate.complete(Unit)
        val s = c.state.await("policy") { !it.policyReading }
        val rules = CredentialRules.rules(s.policy, s.check)!!
        assertEquals(listOf(false, false), rules.map { it.met })
        assertFalse(c.canSubmit())
        assertTrue(c.type(CredentialField.NEW_PASSWORD, "abcdefg1"))
        assertTrue(c.type(CredentialField.CONFIRM, "abcdefg1"))
        assertEquals(listOf(true, true), CredentialRules.rules(c.state.value.policy, c.state.value.check)!!.map { it.met })
        assertTrue(c.canSubmit())
        // A failed read: no list.
        c.close()
        policyKept = false
        policyGate = null
        policyError = FfiException.Network("x")
        val failed = opened(c, CredentialKind.PASSWORD)
        assertNull(failed.policy)
        assertNull(CredentialRules.rules(failed.policy, failed.check))
        // An e-mail sheet reads no policy and checks no password.
        c.close()
        val reads = policyReads.get()
        val checked = checks.get()
        opened(c, CredentialKind.EMAIL)
        c.type(CredentialField.ADDRESS, "new@example.org")
        assertEquals(reads, policyReads.get())
        assertEquals(checked, checks.get())
    }

    @Test
    fun oneChangePerTapWithTheShownFactorAndOneCallAtATimeWithTheProfile() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        assertFalse(c.canSubmit())
        c.submit()
        holds("nothing sent without a proof") { sent.isEmpty() }
        assertTrue(c.type(CredentialField.PROOF, "Current-pw"))
        assertTrue(c.canSubmit())
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        c.submit()
        c.submit()
        waitUntil("sent") { sent.size == 1 }
        assertEquals(ProfileWrite.PASSWORD, p.state.value.busy)
        assertTrue(c.state.value.sending)
        assertFalse(c.type(CredentialField.PROOF, "other"))
        // The profile's writes wait: nothing else is sent while the change runs.
        p.type(ProfileInput.NAME, "Bob")
        p.save()
        p.resetAvatar()
        c.submit()
        holds("one call at a time") { sent.size == 1 && profileWrites.isEmpty() }
        gate.complete(Unit)
        waitUntil("answered") { answered.get() == 1 }
        p.state.await("slot free") { it.busy == null }
        val one = sent.single()
        assertEquals("password", one.call)
        assertEquals(CredentialFactor.PASSWORD, one.factor)
        same("new password", "Secret-123", one.value)
        same("proof", "Current-pw", one.proof)
        // And the other way: a profile save under way holds the change back.
        changeGate = null
        val save = CompletableDeferred<Unit>().also { saveGate = it }
        p.type(ProfileInput.NAME, "Carol")
        p.save()
        waitUntil("saving") { profileWrites.size == 1 }
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.type(CredentialField.PROOF, "pw")
        assertFalse(c.canSubmit())
        assertEquals("mobile.profile.saving", CredentialRules.heldBack(c.state.value, p.state.value)?.key)
        c.submit()
        holds("held back by the save") { sent.size == 1 }
        save.complete(Unit)
        p.state.await("saved") { it.busy == null }
        assertTrue(c.canSubmit())
    }

    @Test
    fun okClosesTheSheetSaysSoAndTheProfileShowsTheAnswer() = runBlocking<Unit> {
        val (p, c) = models()
        opened(c, CredentialKind.EMAIL)
        assertTrue(c.type(CredentialField.ADDRESS, "  new@example.org "))
        c.submit()
        val s = c.state.await("closed") { it.kind == null }
        same("form", CredentialForm(), s.form)
        val one = sent.single()
        assertEquals("email", one.call)
        same("address", "new@example.org", one.value)
        assertNull(one.proof)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.email_changed", posted.single().key)
        assertTrue(allTexts(posted.single()).contains("new@example.org"))
        val shown = p.state.await("new profile") { it.profile?.email?.address == "new@example.org" }
        assertEquals(false, shown.profile!!.email!!.verified)
        // A password: "changed".
        posted.clear()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Another-1234")
        c.submit()
        c.state.await("closed") { it.kind == null }
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.password_changed", posted.single().key)
    }

    @Test
    fun aWrongProofEmptiesOnlyTheProof() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        c.type(CredentialField.PROOF, "wrong")
        changeAnswer = { throw FfiException.TwoFactorInvalid() }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.fieldError != null }
        assertEquals(CredentialKind.PASSWORD, s.kind)
        same("new password", "Secret-123", s.form.newPassword)
        same("confirmation", "Secret-123", s.form.confirm)
        assertEquals("", s.form.proof)
        assertEquals(CredentialField.PROOF, s.fieldError!!.first)
        assertEquals("mobile.profile.wrong_password", s.fieldError!!.second.key)
        assertFalse(c.canSubmit())
        // Typing a new proof clears its error; nothing was sent again.
        c.type(CredentialField.PROOF, "right")
        assertNull(c.state.value.fieldError)
        holds("sent once") { sent.size == 1 }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun tooManyWrongCodesAskForANewOne() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.EMAIL)
        val (_, c) = models()
        opened(c, CredentialKind.EMAIL)
        c.type(CredentialField.ADDRESS, "new@example.org")
        c.requestCode()
        c.state.await("sent") { it.code == CodeStep.SENT }
        c.type(CredentialField.PROOF, "111111")
        changeAnswer = { throw FfiException.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED) }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.fieldError != null }
        assertEquals(CodeStep.NOT_SENT, s.code)
        assertEquals("", s.form.proof)
        same("address", "new@example.org", s.form.address)
        assertEquals("mobile.error.two_factor_attempts", s.fieldError!!.second.key)
        assertEquals(1, codeRequests.get())
        // The proof field is not drawn now: its line is said under the code's button, in every sheet.
        assertFalse(CredentialRules.showsProof(s.factor, s.code))
        assertEquals(s.fieldError!!.second, CredentialRules.codeStepError(s))
        // A new code sent: the field is back, the line gone.
        c.requestCode()
        val again = c.state.await("sent again") { it.code == CodeStep.SENT }
        assertNull(CredentialRules.codeStepError(again))
        assertTrue(CredentialRules.showsProof(again.factor, again.code))
        c.close()
        for (kind in listOf(CredentialKind.PASSWORD, CredentialKind.ENCRYPTION_RESET)) {
            opened(c, kind)
            if (kind == CredentialKind.PASSWORD) typePassword(c)
            c.requestCode()
            c.state.await("sent $kind") { it.code == CodeStep.SENT }
            c.type(CredentialField.PROOF, "111111")
            c.submit()
            val t = c.state.await("answered $kind") { !it.sending && it.fieldError != null }
            assertEquals(CodeStep.NOT_SENT, t.code)
            assertEquals(text("mobile.error.two_factor_attempts"), CredentialRules.codeStepError(t))
            c.requestCode()
            assertNull(CredentialRules.codeStepError(c.state.await("new code $kind") { it.code == CodeStep.SENT }))
            c.close()
        }
        // Where the field shows, its own line says it: nothing under the button.
        assertNull(CredentialRules.codeStepError(CredentialState()))
    }

    @Test
    fun anotherFactorReadsTheProfileAgainAndChangesThePrompt() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        c.type(CredentialField.PROOF, "Current-pw")
        changeAnswer = {
            // The facade read the own record before it answered: the profile names the new factor.
            current = credProfile(CredentialFactor.TOTP)
            throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)
        }
        val reads = profileReads.get()
        c.submit()
        val s = c.state.await("new prompt") { !it.sending && !it.loading && it.factor == CredentialFactor.TOTP }
        assertTrue(profileReads.get() > reads)
        assertTrue(s.again)
        assertEquals("", s.form.proof)
        same("new password", "Secret-123", s.form.newPassword)
        assertNull(s.said)
        // The next tap sends the new factor with its proof; nothing was sent again by itself.
        holds("sent once") { sent.size == 1 }
        changeAnswer = {}
        c.type(CredentialField.PROOF, " 654321 ")
        c.submit()
        c.state.await("closed") { it.kind == null }
        assertEquals(CredentialFactor.TOTP, sent[1].factor)
        same("code", "654321", sent[1].proof)
    }

    @Test
    fun aRejectedPasswordIsSaidAtItsFieldAndThePolicyReadAgain() = runBlocking<Unit> {
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        assertEquals(1, policyReads.get())
        typePassword(c, "Secret-123")
        changeAnswer = { throw FfiException.Refused(Refusal.PASSWORD_REJECTED) }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.fieldError != null }
        assertEquals(CredentialField.NEW_PASSWORD, s.fieldError!!.first)
        assertEquals("mobile.refusal.password_rejected", s.fieldError!!.second.key)
        waitUntil("policy read again") { policyReads.get() == 2 }
        same("new password", "Secret-123", c.state.value.form.newPassword)
    }

    @Test
    fun eachOtherAnswerHasItsSentence() = runBlocking<Unit> {
        val (_, c) = models()
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "account.password_locked",
            FfiException.RateLimited(5_000u) to "account.err_rate_limited",
            FfiException.InvalidArgument("x") to "account.err_password_policy",
            FfiException.NotConnected() to "mobile.admin.not_connected",
            FfiException.NotSignedIn() to "mobile.error.not_signed_in",
        )
        for ((error, key) in cases) {
            opened(c, CredentialKind.PASSWORD)
            typePassword(c)
            changeAnswer = { throw error }
            c.submit()
            val s = c.state.await("answered $key") { !it.sending && (it.said != null || it.fieldError != null) }
            assertEquals(key, (s.said ?: s.fieldError!!.second).key)
            c.close()
        }
        assertEquals(cases.size, sent.size)
    }

    @Test
    fun anUnknownAnswerKeepsTheFormAndSendsNothingAgain() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        c.type(CredentialField.PROOF, "Current-pw")
        changeAnswer = { throw FfiException.Timeout() }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.said != null }
        assertEquals("mobile.profile.password_maybe", s.said!!.key)
        same("form", CredentialForm("Secret-123", "Secret-123", "", "Current-pw"), s.form)
        assertNull(s.fieldError)
        // Nothing again: not by itself, not when the screen is drawn again (a rotation re-reads
        // the model, it calls nothing), not from a new visit.
        p.open()
        holds("sent once") { sent.size == 1 }
        c.close()
        opened(c, CredentialKind.PASSWORD)
        holds("sent once") { sent.size == 1 }
    }

    @Test
    fun closingDoesNotStopAChangeAndItsAnswerIsASnackbar() = runBlocking<Unit> {
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        changeAnswer = { throw FfiException.Refused(Refusal.PASSWORD_REJECTED) }
        c.submit()
        waitUntil("sent") { sent.size == 1 }
        c.close()
        same("form", CredentialForm(), c.state.value.form)
        // Opened again while it runs: this visit cannot send, and the old answer does not reach it.
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Other-1234")
        assertFalse(c.canSubmit())
        gate.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.password_failed_why", posted.single().key)
        assertNull(c.state.value.fieldError)
        same("this visit's text", "Other-1234", c.state.value.form.newPassword)
        p.state.await("slot free") { it.busy == null }
        assertTrue(c.canSubmit())
        // An Ok after closing: said as well, the sheet stays closed.
        c.close()
        posted.clear()
        changeAnswer = {}
        val ok = CompletableDeferred<Unit>().also { changeGate = it }
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.submit()
        waitUntil("sent") { sent.size == 2 }
        c.close()
        ok.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.password_changed", posted.single().key)
        assertNull(c.state.value.kind)
    }

    // The own encryption keys' reset: the same second factor's turn.

    @Test
    fun theResetAsksEachFactorAsAChangeDoesAndSendsItsProof() = runBlocking<Unit> {
        for (factor in CredentialFactor.entries) {
            current = credProfile(factor, password = FieldState.LOCKED, email = FieldState.LOCKED)
            val (_, c) = models()
            val s = opened(c, CredentialKind.ENCRYPTION_RESET)
            assertEquals(factor, s.factor)
            // Nothing to type for `None`: its one tap after the warning; a proof otherwise.
            assertEquals("$factor", factor == CredentialFactor.NONE, c.canSubmit())
            if (factor == CredentialFactor.EMAIL) {
                c.requestCode()
                c.state.await("sent") { it.code == CodeStep.SENT }
            }
            if (factor != CredentialFactor.NONE) assertTrue(c.type(CredentialField.PROOF, " 123456 "))
            assertTrue("$factor", c.canSubmit())
            val before = sent.size
            c.submit()
            c.state.await("closed") { it.kind == null }
            val last = sent.last()
            assertEquals(before + 1, sent.size)
            assertEquals("reset", last.call)
            assertEquals(factor, last.factor)
            same("proof", CredentialRules.proof(factor, " 123456 "), last.proof)
        }
        // Each success is the reset's end on the login screen: no notice of the sheet's.
        waitUntil("every reset said") { resets.get() == CredentialFactor.entries.size }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aWrongCodeKeepsThePersonInTheTurn() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (p, c) = models()
        opened(c, CredentialKind.ENCRYPTION_RESET)
        c.type(CredentialField.PROOF, "000000")
        changeAnswer = { throw FfiException.TwoFactorInvalid() }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.fieldError != null }
        assertEquals(CredentialKind.ENCRYPTION_RESET, s.kind)
        assertEquals("", s.form.proof)
        assertEquals(CredentialField.PROOF to text("account.tfa_invalid"), s.fieldError!!.first to s.fieldError!!.second)
        assertFalse(c.canSubmit())
        // The slot is free again and nothing ended.
        p.state.await("slot free") { it.busy == null }
        assertEquals(0, resets.get())
        // Too many attempts, another factor wanted: said, the turn kept.
        c.type(CredentialField.PROOF, "111111")
        changeAnswer = { throw FfiException.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED) }
        c.submit()
        c.state.await("attempts") { !it.sending && it.fieldError?.second == text("mobile.profile.too_many_attempts") }
        c.type(CredentialField.PROOF, "222222")
        changeAnswer = { throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED) }
        c.submit()
        c.state.await("asked again") { !it.sending && it.again && it.kind == CredentialKind.ENCRYPTION_RESET }
        // Encryption off or a reset under way: the desktop's sentence.
        c.state.await("read again") { !it.loading }
        c.type(CredentialField.PROOF, "333333")
        changeAnswer = { throw FfiException.Refused(Refusal.ENCRYPTION_NOT_WAITING) }
        c.submit()
        c.state.await("not ready") { !it.sending && it.said == text("e2e.reset_not_ready") }
        // A lost answer: the reset may have happened.
        changeAnswer = { throw FfiException.Network("x") }
        c.submit()
        c.state.await("maybe") { !it.sending && it.said == text("mobile.e2e.reset_maybe") }
        // Refusals with no field in the reset's sheet: their line, said in the sheet.
        for (r in listOf(Refusal.OTHER, Refusal.PASSWORD_REJECTED)) {
            c.type(CredentialField.PROOF, "444444")
            changeAnswer = { throw FfiException.Refused(r) }
            c.submit()
            val refused = c.state.await("refused $r") { !it.sending && it.said != text("mobile.e2e.reset_maybe") }
            assertEquals(ErrorText.refusal(r, null), refused.said)
            assertNull(refused.fieldError)
            assertEquals(CredentialKind.ENCRYPTION_RESET, refused.kind)
            assertEquals(
                text("mobile.e2e.reset_failed_why", "why" to ErrorText.refusal(r, null)),
                CredentialRules.notice(
                    CredentialKind.ENCRYPTION_RESET,
                    CredentialRules.outcome(CredentialKind.ENCRYPTION_RESET, CredentialFactor.TOTP, FfiException.Refused(r)),
                ),
            )
        }
        assertEquals(0, resets.get())
        assertEquals(7, sent.size)
        assertTrue(posted.isEmpty())
        // Closed while it runs: a refusal is a notice in the reset's words.
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        changeAnswer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        c.submit()
        c.state.await("sending") { it.sending }
        c.close()
        gate.complete(Unit)
        waitUntil("the notice") { posted.size == 1 }
        assertEquals(text("mobile.e2e.reset_failed_why", "why" to text("admin.not_allowed")), posted[0])
        for (k in listOf("mobile.e2e.reset_maybe", "e2e.reset_not_ready", "mobile.e2e.resetting", "e2e.account_reset", "e2e.account_reset_title")) assertResolvable(text(k))
        assertResolvable(posted[0])
    }

    @Test
    fun aLockedSheetSendsNothing() = runBlocking<Unit> {
        current = credProfile(password = FieldState.LOCKED, email = FieldState.LOCKED)
        val (_, c) = models()
        // The reset is not the password's or the address's: its offer is the encryption state's.
        for (kind in listOf(CredentialKind.PASSWORD, CredentialKind.EMAIL)) {
            opened(c, kind)
            typePassword(c)
            c.type(CredentialField.ADDRESS, "new@example.org")
            assertFalse(c.canSubmit())
            c.submit()
            c.close()
        }
        holds("nothing sent") { sent.isEmpty() }
    }

    // The app's screens to the background: the secret fields are emptied, the sheet stays.

    @Test
    fun theBackgroundEmptiesThePasswordsAndKeepsTheSheet() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        assertTrue(c.type(CredentialField.PROOF, "Current-1"))
        assertTrue(c.canSubmit())
        // Nothing is emptied without it.
        holds("kept") { c.state.value.form.proof == "Current-1" && c.state.value.form.newPassword == "Secret-123" }
        val before = c.state.value
        c.background()
        val s = c.state.value
        assertEquals(CredentialKind.PASSWORD, s.kind)
        same("form", CredentialForm(), s.form)
        assertTrue(s.typed.isEmpty())
        // The fields start again hidden.
        assertEquals(before.hidden + 1, s.hidden)
        // Said until the next letter; a second trip changes nothing of that.
        assertFalse(before.cleared)
        assertTrue(s.cleared)
        c.background()
        assertTrue(c.state.value.cleared)
        // The check follows the emptied fields: no "required" before the person types again.
        same("checked", "" to "", lastCheck)
        assertNull(CredentialRules.error(s, CredentialField.NEW_PASSWORD))
        assertFalse(c.canSubmit())
        // The sheet takes text again.
        typePassword(c, "Again-1234")
        assertTrue(c.type(CredentialField.PROOF, "Current-2"))
        assertTrue(c.canSubmit())
        assertTrue(sent.isEmpty())
    }

    @Test
    fun theBackgroundEmptiesTheCodeAndKeepsTheNewAddress() = runBlocking<Unit> {
        for (factor in listOf(CredentialFactor.TOTP, CredentialFactor.EMAIL)) {
            current = credProfile(factor)
            val (_, c) = models()
            opened(c, CredentialKind.EMAIL)
            assertTrue(c.type(CredentialField.ADDRESS, "new@example.org"))
            if (factor == CredentialFactor.EMAIL) {
                c.requestCode()
                c.state.await("sent") { it.code == CodeStep.SENT }
            }
            assertTrue(c.type(CredentialField.PROOF, "123456"))
            c.background()
            val s = c.state.value
            assertEquals(CredentialKind.EMAIL, s.kind)
            same("address", "new@example.org", s.form.address)
            assertEquals("$factor", "", s.form.proof)
            assertEquals(setOf(CredentialField.ADDRESS), s.typed)
            // An e-mailed code already sent stays sent: the person types it again.
            if (factor == CredentialFactor.EMAIL) assertEquals(CodeStep.SENT, s.code)
            assertFalse(c.canSubmit())
            c.close()
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun theBackgroundEmptiesTheResetsProof() = runBlocking<Unit> {
        for (factor in listOf(CredentialFactor.PASSWORD, CredentialFactor.TOTP)) {
            current = credProfile(factor, password = FieldState.LOCKED, email = FieldState.LOCKED)
            val (_, c) = models()
            opened(c, CredentialKind.ENCRYPTION_RESET)
            assertTrue(c.type(CredentialField.PROOF, "proof-1"))
            assertTrue(c.canSubmit())
            c.background()
            val s = c.state.value
            assertEquals(CredentialKind.ENCRYPTION_RESET, s.kind)
            assertEquals("$factor", "", s.form.proof)
            assertTrue(s.typed.isEmpty())
            assertFalse(c.canSubmit())
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aChangeUnderWayGoesOnThroughTheBackgroundAndIsSaid() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "Secret-123")
        assertTrue(c.type(CredentialField.PROOF, "Current-1"))
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        changeAnswer = { throw FfiException.Refused(Refusal.PASSWORD_REJECTED) }
        c.submit()
        waitUntil("sent") { sent.size == 1 }
        c.background()
        val s = c.state.value
        assertTrue(s.sending)
        assertEquals(CredentialKind.PASSWORD, s.kind)
        same("form", CredentialForm(), s.form)
        gate.complete(Unit)
        // Said in the sheet, at its field, as without the trip; nothing sent again.
        val after = c.state.await("answered") { !it.sending }
        assertEquals(CredentialField.NEW_PASSWORD to "mobile.refusal.password_rejected", after.fieldError!!.first to after.fieldError!!.second.key)
        same("form", CredentialForm(), after.form)
        p.state.await("slot free") { it.busy == null }
        holds("sent once") { sent.size == 1 }
        // An Ok under way: the sheet closes and says so.
        changeAnswer = {}
        val ok = CompletableDeferred<Unit>().also { changeGate = it }
        typePassword(c, "Secret-456")
        assertTrue(c.type(CredentialField.PROOF, "Current-1"))
        c.submit()
        waitUntil("sent") { sent.size == 2 }
        c.background()
        ok.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.password_changed", posted.single().key)
        assertNull(c.state.value.kind)
    }

    /** No JVM test drives the activity: a guard that the app's trip to the background reaches every account's sheet. */
    @Test
    fun theAppsBackgroundReachesTheCredentialsSheet() {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/app/AppCore.kt"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).first { it.isFile }
        val code = SourceGuard.stripComments(file.readText())
        val at = code.indexOf("fun appHidden(")
        assertTrue(at >= 0)
        val body = code.substring(at, code.indexOf("\n    }\n", at))
        assertTrue(body.contains("accountsFlow.value.forEach {"))
        assertTrue(body.contains("it.credentials.background()"))
    }

    @Test
    fun theBackgroundLeavesAClosedSheetClosed() = runBlocking<Unit> {
        val (_, c) = models()
        c.background()
        assertEquals(CredentialState(), c.state.value)
    }

    @Test
    fun aRestoredModelIsClosedEmptyAndSendsNothing() = runBlocking<Unit> {
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "MARK-NEW-PASSWORD")
        // After a process death the model is made anew: nothing of the old one comes back.
        val restored = CredentialModel(calls, p, scope, appScope, post = { posted += it }, log = { logs += it })
        val s = restored.state.value
        assertNull(s.kind)
        same("form", CredentialForm(), s.form)
        restored.submit()
        restored.requestCode()
        holds("nothing sent") { sent.isEmpty() && codeRequests.get() == 0 }
    }

    @Test
    fun noSecretInAStateALogLineOrASnackbar() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD, address = "OLD-ADDRESS-MARK@example.org")
        val (p, c) = models()
        val marks = listOf("NEWPW-MARK-1", "ADDRESS-MARK", "PROOF-MARK", "OLD-ADDRESS-MARK")
        fun clean(where: String, text: String) {
            for (m in marks) assertFalse("a secret in $where", text.contains(m))
        }
        fun cleanNow() {
            clean("the state", c.state.value.toString())
            clean("the model", c.toString())
            clean("the profile's state", p.state.value.toString())
            for (l in logs) clean("a log line", l)
            for (t in posted) for (s in allTexts(t)) clean("a snackbar", s)
        }
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, marks[0])
        c.type(CredentialField.PROOF, marks[2])
        cleanNow()
        for (error in listOf(FfiException.Network("x"), FfiException.TwoFactorInvalid(), FfiException.Refused(Refusal.PASSWORD_REJECTED))) {
            changeAnswer = { throw error }
            if (c.state.value.form.proof.isEmpty()) c.type(CredentialField.PROOF, marks[2])
            c.submit()
            c.state.await("answered") { !it.sending && (it.said != null || it.fieldError != null) }
            cleanNow()
        }
        // Closed with a change under way: its snackbar names no secret either.
        changeAnswer = { throw FfiException.Server("x") }
        if (c.state.value.form.proof.isEmpty()) c.type(CredentialField.PROOF, marks[2])
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        c.submit()
        waitUntil("sent") { sent.size == 4 }
        c.close()
        gate.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        changeGate = null
        // An e-mail change that fails: the typed address is in no line.
        opened(c, CredentialKind.EMAIL)
        c.type(CredentialField.ADDRESS, marks[1] + "@example.org")
        c.type(CredentialField.PROOF, marks[2])
        changeAnswer = { throw FfiException.Refused(Refusal.OTHER) }
        c.submit()
        c.state.await("answered") { !it.sending && it.fieldError != null }
        cleanNow()
        assertTrue(logs.any { it.contains("change failed") })
    }

    @Test
    fun theNewPasswordIsSentAsTyped() = runBlocking<Unit> {
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c, "  Secret-123 ")
        c.submit()
        c.state.await("closed") { it.kind == null }
        same("new password, spaces and all", "  Secret-123 ", sent.single().value)
    }

    @Test
    fun aFactorChangeFoundByTheReReadEmptiesWhatWasTypedMeanwhile() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.type(CredentialField.PROOF, "123456")
        val reread = CompletableDeferred<Unit>()
        changeAnswer = {
            current = credProfile(CredentialFactor.PASSWORD)
            readGates += reread
            throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)
        }
        c.submit()
        c.state.await("reading again") { !it.sending && it.loading && it.again }
        // Typed into the old prompt while the profile is read again: never sent with the new factor.
        assertTrue(c.type(CredentialField.PROOF, "654321"))
        reread.complete(Unit)
        val s = c.state.await("new factor") { !it.loading && it.factor == CredentialFactor.PASSWORD }
        assertEquals("", s.form.proof)
        assertFalse(c.canSubmit())
    }

    @Test
    fun noCodeIsAskedWhileTheProfileIsReadAgainOrAChangeIsSent() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.EMAIL)
        val (_, c) = models()
        opened(c, CredentialKind.EMAIL)
        c.requestCode()
        c.state.await("sent") { it.code == CodeStep.SENT }
        c.type(CredentialField.ADDRESS, "new@example.org")
        c.type(CredentialField.PROOF, "111111")
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        c.submit()
        waitUntil("sent") { sent.size == 1 }
        c.requestCode()
        holds("no code while a change is sent") { codeRequests.get() == 1 }
        // The change answers that the factor is another one: the profile is read again.
        val reread = CompletableDeferred<Unit>()
        changeAnswer = {
            readGates += reread
            throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)
        }
        gate.complete(Unit)
        c.state.await("reading again") { !it.sending && it.loading }
        c.requestCode()
        holds("no code while the profile is read again") { codeRequests.get() == 1 }
        reread.complete(Unit)
        c.state.await("read") { !it.loading }
        c.requestCode()
        waitUntil("a code now") { codeRequests.get() == 2 }
    }

    @Test
    fun aReadOfAnEarlierVisitIsIgnored() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        val first = CompletableDeferred<Unit>()
        val second = CompletableDeferred<Unit>()
        readGates += first
        c.open(CredentialKind.EMAIL)
        waitUntil("first read") { profileReads.get() == 1 }
        c.close()
        current = credProfile(CredentialFactor.TOTP)
        readGates += second
        c.open(CredentialKind.EMAIL)
        waitUntil("second read") { profileReads.get() == 2 }
        second.complete(Unit)
        c.state.await("read") { !it.loading && it.factor == CredentialFactor.TOTP }
        first.complete(Unit)
        holds("the earlier visit's read is ignored") { c.state.value.factor == CredentialFactor.TOTP }
    }

    @Test
    fun aCodeRefusedForAnotherFactorReadsTheProfileAgain() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.EMAIL)
        val (_, c) = models()
        opened(c, CredentialKind.EMAIL)
        current = credProfile(CredentialFactor.PASSWORD)
        codeError = FfiException.InvalidArgument("x")
        c.requestCode()
        val s = c.state.await("new prompt") { !it.loading && it.factor == CredentialFactor.PASSWORD }
        assertTrue(s.again)
        assertEquals(CodeStep.NOT_SENT, s.code)
    }

    @Test
    fun anEmptiedPasswordSaysRequiredAndTheFieldsKeepTheirBound() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        assertNull(CredentialRules.error(c.state.value, CredentialField.NEW_PASSWORD))
        c.type(CredentialField.NEW_PASSWORD, "a")
        c.type(CredentialField.NEW_PASSWORD, "")
        assertEquals("account.err_required", CredentialRules.error(c.state.value, CredentialField.NEW_PASSWORD)!!.key)
        // Typing stops at the bound: 1,024 units for a password, 64 for a code.
        c.type(CredentialField.NEW_PASSWORD, "x".repeat(2000))
        assertEquals(CredentialRules.MAX_PASSWORD, c.state.value.form.newPassword.length)
        c.type(CredentialField.PROOF, "1".repeat(100))
        assertEquals(CredentialRules.MAX_CODE, c.state.value.form.proof.length)
        c.close()
        current = credProfile(CredentialFactor.PASSWORD)
        opened(c, CredentialKind.EMAIL)
        c.type(CredentialField.PROOF, "p".repeat(2000))
        assertEquals(CredentialRules.MAX_PASSWORD, c.state.value.form.proof.length)
    }

    @Test
    fun aCurrentPasswordOverTheFacadesLimitIsSaidAtItsField() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        // 600 units, 1,200 bytes of UTF-8: within the field's bound, over the facade's.
        c.type(CredentialField.PROOF, "\u00e9".repeat(600))
        changeAnswer = { throw FfiException.InvalidArgument("x") }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.fieldError != null }
        assertEquals(CredentialField.PROOF, s.fieldError!!.first)
        assertEquals("mobile.profile.password_too_long", s.fieldError!!.second.key)
    }

    @Test
    fun theAccountsEndAfterAChangeWasSentMayHaveChangedIt() = runBlocking<Unit> {
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        changeAnswer = { throw FfiException.AccountStopped() }
        c.submit()
        val s = c.state.await("answered") { !it.sending && it.said != null }
        assertEquals("mobile.error.account_stopped", s.said!!.key)
        assertEquals("mobile.profile.password_maybe", s.maybe!!.key)
        // Closed meanwhile: the snackbar says it may have changed, not that it did not.
        c.close()
        val gate = CompletableDeferred<Unit>().also { changeGate = it }
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.submit()
        waitUntil("sent") { sent.size == 2 }
        c.close()
        gate.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals("mobile.profile.password_maybe", posted.single().key)
    }

    @Test
    fun aFailedReReadHoldsTheChangeBackSaysWhyAndRetryReadsAgain() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.type(CredentialField.PROOF, "pw")
        changeAnswer = {
            profileError = FfiException.NotConnected()
            throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)
        }
        c.submit()
        val s = c.state.await("read failed") { !it.sending && !it.loading && it.readFailure != null }
        // The old profile stays, but the change does not take a tap, and the line says why.
        c.type(CredentialField.PROOF, "pw")
        assertFalse(c.canSubmit())
        assertEquals(s.readFailure, CredentialRules.heldBack(c.state.value, p.state.value))
        profileError = null
        current = credProfile(CredentialFactor.TOTP)
        c.retryRead()
        val again = c.state.await("read") { !it.loading && it.readFailure == null && it.factor == CredentialFactor.TOTP }
        assertNull(CredentialRules.heldBack(again, p.state.value))
        holds("sent once") { sent.size == 1 }
    }

    @Test
    fun aKeystrokeOfTheOldPromptNeverReachesTheNewOne() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        val old = "Current-pw"
        assertTrue(c.type(CredentialField.PROOF, old, InputKind.CURRENT_PASSWORD))
        changeAnswer = {
            current = credProfile(CredentialFactor.TOTP)
            throw FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)
        }
        c.submit()
        c.state.await("new prompt") { !it.loading && !it.sending && it.factor == CredentialFactor.TOTP }
        // The old secure field, still drawn for a frame, delivers a keystroke: refused.
        assertFalse(c.type(CredentialField.PROOF, old + "x", InputKind.CURRENT_PASSWORD))
        assertEquals("", c.state.value.form.proof)
        assertFalse(c.canSubmit())
        // The new field takes its code.
        assertTrue(c.type(CredentialField.PROOF, "123456", InputKind.APP_CODE))
        assertTrue(c.canSubmit())
    }

    @Test
    fun theBoundCutsWhatAnEditPutsInAndWhatIsSentIsWhatIsHeld() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        val max = CredentialRules.MAX_PASSWORD
        // At the bound: taken whole; one past it: the extra unit is not taken (digits: the policy asks for one).
        val full = "7".repeat(max)
        assertTrue(c.type(CredentialField.NEW_PASSWORD, full))
        assertEquals(max, c.state.value.form.newPassword.length)
        c.type(CredentialField.NEW_PASSWORD, full + "b")
        same("one past the bound", full, c.state.value.form.newPassword)
        // A paste across the bound keeps what fits, and never half of a surrogate pair.
        val start = "7".repeat(max - 3)
        c.type(CredentialField.NEW_PASSWORD, start)
        c.type(CredentialField.NEW_PASSWORD, start + "xy\uD83D\uDE00zz")
        same("a paste across the bound", start + "xy", c.state.value.form.newPassword)
        c.type(CredentialField.NEW_PASSWORD, start + "x\uD83D\uDE00zz")
        same("a pair at the bound", start + "x\uD83D\uDE00", c.state.value.form.newPassword)
        // A code: 64 units.
        val code = "1".repeat(CredentialRules.MAX_CODE - 2)
        c.type(CredentialField.PROOF, code)
        c.type(CredentialField.PROOF, code + "23456")
        same("a code across the bound", code + "23", c.state.value.form.proof)
        // What is sent is what the model holds (the field shows the same cut).
        val held = c.state.value.form
        c.type(CredentialField.CONFIRM, held.newPassword)
        c.submit()
        waitUntil("sent") { sent.size == 1 }
        same("new password", held.newPassword, sent.single().value)
        same("code", held.proof, sent.single().proof)
    }

    @Test
    fun theScreensFailedReadIsSaidWithRetryAndRetryReadsAgain() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        typePassword(c)
        c.type(CredentialField.PROOF, "123456")
        assertTrue(c.canSubmit())
        // Signed out, or reconnecting: the screen reads again and fails.
        screenError = FfiException.NotSignedIn()
        p.stateChanged()
        val screen = p.state.await("screen read failed") { it.profile == null && it.readFailure != null }
        assertFalse(c.canSubmit())
        assertEquals(screen.readFailure, CredentialRules.heldBack(c.state.value, screen))
        assertTrue(CredentialRules.retries(c.state.value, screen))
        screenError = null
        p.retryRead()
        val back = p.state.await("read again") { it.profile != null && !it.loading }
        assertNull(CredentialRules.heldBack(c.state.value, back))
        assertTrue(c.canSubmit())
    }

    @Test
    fun theChangeWaitsForTheConnectionAndSaysSoEvenWithEmptyFields() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (p, c) = models()
        opened(c, CredentialKind.PASSWORD)
        p.connected(false)
        // Empty fields: the line says why already.
        assertEquals("mobile.invite.not_connected", CredentialRules.heldBack(c.state.value, p.state.value)?.key)
        typePassword(c)
        c.type(CredentialField.PROOF, "123456")
        assertFalse(c.canSubmit())
        c.submit()
        holds("nothing sent while not connected") { sent.isEmpty() }
        p.connected(true)
        assertNull(CredentialRules.heldBack(c.state.value, p.state.value))
        assertTrue(c.canSubmit())
        c.submit()
        waitUntil("sent") { sent.size == 1 }
    }

    @Test
    fun aBurstOfKeystrokesReachesTheModelWholeAndInOrder() = runBlocking<Unit> {
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        // The field hands each edit to the model as it is made (its input transformation): each
        // prefix in turn, as fast as the test can, every one taken and held.
        val pw = "PassB8yu-" + "x".repeat(200)
        for (i in 1..pw.length) {
            assertTrue(c.type(CredentialField.CONFIRM, pw.substring(0, i), InputKind.NEW_PASSWORD))
            assertEquals(i, c.state.value.form.confirm.length)
        }
        same("the burst", pw, c.state.value.form.confirm)
    }

    @Test
    fun onlyWhatWasEmptiedIsSaidUntilTheNextLetter() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.TOTP)
        val (_, c) = models()
        opened(c, CredentialKind.EMAIL)
        c.type(CredentialField.ADDRESS, "new@example.org")
        // The address stays: nothing to say.
        c.background()
        assertFalse(c.state.value.cleared)
        c.type(CredentialField.PROOF, "123456")
        c.background()
        assertTrue(c.state.value.cleared)
        assertTrue(c.type(CredentialField.ADDRESS, "newer@example.org"))
        assertFalse(c.state.value.cleared)
        c.type(CredentialField.PROOF, "1")
        c.background()
        c.close()
        assertFalse(c.state.value.cleared)
    }

    @Test
    fun doneSaysAnUnmetRuleAtTheNewPassword() = runBlocking<Unit> {
        current = credProfile(CredentialFactor.PASSWORD)
        val (_, c) = models()
        opened(c, CredentialKind.PASSWORD)
        // Nothing typed yet, or every rule met: nothing to say.
        c.sayUnmet()
        assertNull(c.state.value.fieldError)
        typePassword(c, "short")
        assertTrue(c.state.value.check!!.unmet.isNotEmpty())
        c.sayUnmet()
        assertEquals(text("account.err_password_policy"), CredentialRules.error(c.state.value, CredentialField.NEW_PASSWORD))
        // Typing takes it back.
        typePassword(c, "Secret-123")
        assertNull(c.state.value.fieldError)
        c.sayUnmet()
        assertNull(c.state.value.fieldError)
        assertTrue(sent.isEmpty())
    }
}
