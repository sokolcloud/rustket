package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PassphraseRuleCheck
import io.github.sokolcloud.rustket.ffi.PassphraseRuleKind
import io.github.sokolcloud.rustket.ffi.PassphraseRules
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The account's encryption section and the passphrase change: what is offered per state, the
 * facade's rules as they are, the action only for all rules met and both fields equal, each
 * failure's line (a lost answer: "may have been applied"), the sheet following the state, the
 * background, one call per tap, and the screens' wiring.
 */
class PassphraseChangeTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val candidates = CopyOnWriteArrayList<String>()
    private val changes = AtomicInteger()

    @Volatile private var changeAnswer: suspend (String) -> Unit = {}

    @After
    fun stop() = scope.cancel()

    /** The facade's word, faked: met when the candidate is "Good" or longer; never the app's own rule. */
    private fun facadeRules(candidate: String): PassphraseRules {
        val met = candidate.startsWith("Good")
        return PassphraseRules(PassphraseRuleKind.entries.map { PassphraseRuleCheck(it, met) }, met)
    }

    private val calls = object : KeyCalls {
        override fun rules(candidate: String): PassphraseRules {
            candidates += candidate
            return facadeRules(candidate)
        }

        override suspend fun change(passphrase: String) {
            changes.incrementAndGet()
            changeAnswer(passphrase)
        }

        override suspend fun reset(factor: CredentialFactor, proof: String?) = error("not here")
    }

    private fun model() = KeysModel(calls, scope, post = { posted += it }, log = {})

    private val states = listOf(
        Encryption.Off,
        Encryption.Loading,
        Encryption.PassphraseNeeded(false),
        Encryption.PassphraseNeeded(true),
        Encryption.PassphraseToSave,
        Encryption.Ready,
        Encryption.ReadOnly,
        Encryption.Failed(EncryptionFailure.NETWORK, false),
    )

    @Test
    fun theSectionOffersTheChangeWhereTheFacadeTakesIt() {
        for (e in states) {
            for (signedIn in listOf(false, true)) {
                val s = KeyRules.section(e, signedIn)
                val takes = e == Encryption.Ready || e == Encryption.PassphraseToSave
                assertEquals("$e $signedIn", signedIn && takes, s.change)
                assertEquals("$e $signedIn", if (signedIn && e is Encryption.PassphraseNeeded) text("e2e.account_change_unavailable") else null, s.changeUnavailable)
                // The reset: any state but off, read-only and not known yet (part D's own test has the rest).
                val resets = e != Encryption.Off && e != Encryption.ReadOnly && e != Encryption.Loading
                assertEquals("$e $signedIn", signedIn && resets, s.reset)
            }
        }
        assertTrue(KeyRules.signedIn(AccountPhase.SignedIn))
        assertTrue(KeyRules.signedIn(AccountPhase.Suspended))
        assertFalse(KeyRules.signedIn(AccountPhase.SignedOut(null)))
        assertFalse(KeyRules.signedIn(AccountPhase.Restoring))
        assertFalse(KeyRules.signedIn(AccountPhase.WaitingForSecrets))
        assertResolvable(text("e2e.account_change_unavailable"))
        assertResolvable(text("e2e.account_change_title"))
    }

    @Test
    fun theRulesAreTheFacadesInItsOrder() {
        val keys = mapOf(
            PassphraseRuleKind.LENGTH to "e2e.account_rule_length",
            PassphraseRuleKind.LOWERCASE to "e2e.account_rule_lower",
            PassphraseRuleKind.UPPERCASE to "e2e.account_rule_upper",
            PassphraseRuleKind.DIGIT to "e2e.account_rule_digit",
            PassphraseRuleKind.SPECIAL to "e2e.account_rule_special",
            PassphraseRuleKind.ASCII to "e2e.account_rule_ascii",
        )
        for ((k, key) in keys) {
            assertEquals(text(key), KeyRules.ruleText(k))
            assertResolvable(text(key))
        }
        assertEquals(emptyList<KeyRuleLine>(), KeyRules.ruleLines(null))
        val mixed = PassphraseRules(
            listOf(PassphraseRuleCheck(PassphraseRuleKind.ASCII, true), PassphraseRuleCheck(PassphraseRuleKind.LENGTH, false)),
            false,
        )
        assertEquals(
            listOf(KeyRuleLine(text("e2e.account_rule_ascii"), true), KeyRuleLine(text("e2e.account_rule_length"), false)),
            KeyRules.ruleLines(mixed),
        )
    }

    @Test
    fun theActionNeedsTheFacadesRulesAndBothFieldsEqual() {
        val good = Secret.of("Good one")
        val other = Secret.of("Good two")
        val base = ChangeState(open = true, visit = 1, typed = good, confirm = good, rules = facadeRules("Good one"))
        assertTrue(KeyRules.canChange(base))
        assertNull(KeyRules.mismatch(base))
        // The facade says no for this text (whatever the app may think of it).
        assertFalse(KeyRules.canChange(base.copy(rules = PassphraseRules(emptyList(), false))))
        assertFalse(KeyRules.canChange(base.copy(rules = null)))
        assertFalse(KeyRules.canChange(base.copy(confirm = other)))
        assertEquals(text("e2e.account_mismatch"), KeyRules.mismatch(base.copy(confirm = other)))
        assertFalse(KeyRules.canChange(base.copy(confirm = Secret.EMPTY)))
        assertNull("no mismatch line before the confirmation is typed", KeyRules.mismatch(base.copy(confirm = Secret.EMPTY)))
        assertFalse(KeyRules.canChange(base.copy(typed = Secret.EMPTY, confirm = Secret.EMPTY, rules = PassphraseRules(emptyList(), true))))
        assertFalse(KeyRules.canChange(base.copy(busy = true)))
        assertFalse(KeyRules.canChange(base.copy(waiting = true)))
        assertFalse(KeyRules.canChange(base.copy(open = false)))
        assertResolvable(text("e2e.account_mismatch"))
        // Never a typed value in a written-out state.
        assertFalse(base.toString().contains("Good"))
    }

    @Test
    fun eachFailureHasItsLine() {
        val maybe = ChangeOutcome(text("mobile.e2e.change_maybe_applied"), null)
        assertEquals(maybe, KeyRules.changeOutcome(FfiException.NotConnected()))
        assertEquals(maybe, KeyRules.changeOutcome(FfiException.Network("x")))
        assertEquals(maybe, KeyRules.changeOutcome(FfiException.Server("x")))
        assertEquals(ChangeOutcome(text("mobile.refusal.encryption_passphrase_weak"), null), KeyRules.changeOutcome(FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WEAK)))
        assertEquals(ChangeOutcome(text("e2e.err_not_ready"), null), KeyRules.changeOutcome(FfiException.Refused(Refusal.ENCRYPTION_NOT_WAITING)))
        // The manager stopped after the server may have taken the new backup: maybe applied.
        assertEquals(maybe, KeyRules.changeOutcome(FfiException.NotSignedIn()))
        assertEquals(maybe, KeyRules.changeOutcome(FfiException.AccountStopped()))
        assertEquals(ChangeOutcome(text("mobile.e2e.change_failed"), text("mobile.error.internal")), KeyRules.changeOutcome(IllegalStateException("x")))
        assertEquals(text("mobile.e2e.change_failed"), KeyRules.changeOutcome(FfiException.Timeout()).said)
        for (k in listOf("mobile.e2e.change_maybe_applied", "mobile.e2e.change_failed", "e2e.account_changed")) assertResolvable(text(k))
    }

    @Test
    fun theSheetOpensOnlyWhereOfferedAndFollowsTheState() {
        val m = model()
        m.stateChanged(Encryption.PassphraseNeeded(false), signedIn = true)
        assertFalse(m.openChange())
        m.stateChanged(Encryption.Ready, signedIn = false)
        assertFalse(m.openChange())
        m.stateChanged(Encryption.Ready, signedIn = true)
        assertTrue(m.openChange())
        assertEquals(listOf(""), candidates.toList())
        assertTrue(m.typeNew("Good one"))
        assertEquals("Good one", candidates.last())
        assertTrue(m.change.value.rules!!.allMet)
        // Loading: the sheet stays, its action off; the keys back: on again.
        m.stateChanged(Encryption.Loading, signedIn = true)
        assertTrue(m.change.value.open && m.change.value.waiting)
        m.stateChanged(Encryption.PassphraseToSave, signedIn = true)
        assertTrue(m.change.value.open && !m.change.value.waiting)
        assertEquals("Good one", m.change.value.typed.value)
        // The background empties the fields, the sheet stays.
        m.background()
        assertTrue(m.change.value.open)
        assertTrue(m.change.value.typed.isEmpty && m.change.value.confirm.isEmpty)
        assertFalse(m.change.value.rules!!.allMet)
        // Said until the next letter, in either field.
        assertTrue(m.change.value.cleared)
        m.background()
        assertTrue(m.change.value.cleared)
        m.typeConfirm("x")
        assertFalse(m.change.value.cleared)
        m.background()
        assertTrue(m.change.value.cleared)
        m.typeNew("x")
        assertFalse(m.change.value.cleared)
        // A state where no change is taken closes it; so does a sign-out.
        m.stateChanged(Encryption.PassphraseNeeded(false), signedIn = true)
        assertFalse(m.change.value.open)
        m.stateChanged(Encryption.Ready, signedIn = true)
        assertTrue(m.openChange())
        m.stateChanged(Encryption.Ready, signedIn = false)
        assertFalse(m.change.value.open)
        // Closed: nothing is taken.
        assertFalse(m.typeNew("x"))
        assertFalse(m.typeConfirm("x"))
    }

    @Test
    fun aChangeRunsOncePerTapAndSaysHowItEnded() = runBlocking<Unit> {
        val m = model()
        m.stateChanged(Encryption.Ready, signedIn = true)
        m.openChange()
        // Not taken: rules unmet, or fields that differ.
        m.typeNew("weak")
        m.typeConfirm("weak")
        m.submitChange()
        m.typeNew("Good one")
        m.typeConfirm("Good two")
        m.submitChange()
        assertEquals(0, changes.get())
        val held = CompletableDeferred<Unit>()
        changeAnswer = { held.await() }
        m.typeConfirm("Good one")
        m.submitChange()
        m.change.await("busy") { it.busy }
        m.submitChange()
        assertFalse(m.typeNew("Good other"))
        held.complete(Unit)
        m.change.await("closed") { !it.open }
        assertEquals(1, changes.get())
        waitUntil("the sentence") { posted.toList() == listOf(text("e2e.account_changed")) }
        // A lost answer: the sheet stays with the "may have been applied" line, the values kept.
        changeAnswer = { throw FfiException.Network("x") }
        m.openChange()
        m.typeNew("Good one")
        m.typeConfirm("Good one")
        m.submitChange()
        m.change.await("its line") { !it.busy && it.said == text("mobile.e2e.change_maybe_applied") }
        assertTrue(m.change.value.open)
        assertEquals(1, posted.size)
        // Closed while it runs: the answer is a notice.
        val late = CompletableDeferred<Unit>()
        changeAnswer = {
            late.await()
            throw FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WEAK)
        }
        m.submitChange()
        m.change.await("busy again") { it.busy }
        m.closeChange()
        late.complete(Unit)
        waitUntil("the notice") { posted.size == 2 }
        assertEquals(text("mobile.refusal.encryption_passphrase_weak"), posted[1])
        assertEquals(3, changes.get())
        // A state that closes the sheet while it says "may have been applied": that line, as a notice.
        changeAnswer = { throw FfiException.NotSignedIn() }
        m.openChange()
        m.typeNew("Good one")
        m.typeConfirm("Good one")
        m.submitChange()
        m.change.await("maybe again") { !it.busy && it.said == text("mobile.e2e.change_maybe_applied") }
        m.stateChanged(Encryption.Failed(EncryptionFailure.NETWORK, false), signedIn = true)
        assertFalse(m.change.value.open)
        assertEquals(text("mobile.e2e.change_maybe_applied"), posted.getOrNull(2))
        // Any other line goes with its sheet.
        m.stateChanged(Encryption.Ready, signedIn = true)
        changeAnswer = { throw FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WEAK) }
        m.openChange()
        m.typeNew("Good one")
        m.typeConfirm("Good one")
        m.submitChange()
        m.change.await("weak") { !it.busy && it.said == text("mobile.refusal.encryption_passphrase_weak") }
        m.stateChanged(Encryption.Ready, signedIn = false)
        assertFalse(m.change.value.open)
        assertEquals(3, posted.size)
    }

    @Test
    fun aChangeUnderWayLivesThroughTheBackground() = runBlocking<Unit> {
        val m = model()
        m.stateChanged(Encryption.Ready, signedIn = true)
        m.openChange()
        m.typeNew("Good one")
        m.typeConfirm("Good one")
        val held = CompletableDeferred<Unit>()
        changeAnswer = {
            held.await()
            throw FfiException.Server("x")
        }
        m.submitChange()
        m.change.await("busy") { it.busy }
        m.background()
        held.complete(Unit)
        m.change.await("said in the sheet") { !it.busy && it.said == text("mobile.e2e.change_maybe_applied") }
        assertTrue(m.change.value.open)
    }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    private fun function(code: String, start: String): String {
        val at = code.indexOf(start)
        assertTrue("$start not found", at >= 0)
        return code.substring(at, code.indexOf("\n}\n", at))
    }

    /** No JVM test draws the account screen or the sheet: a guard that they follow the rules. */
    @Test
    fun theScreensFollowTheRules() {
        val home = source("ui/HomeScreen.kt")
        assertTrue(home.contains("KeySectionRows(core, entry, snapshot.encryption, signedIn = KeyRules.signedIn(snapshot.phase))"))
        val ui = source("ui/Encryption.kt")
        val rows = function(ui, "fun KeySectionRows(")
        assertTrue(rows.contains("val section = KeyRules.section(e, signedIn)"))
        assertTrue(rows.contains("if (section.change) {"))
        assertTrue(rows.contains("core.openPassphraseChange(entry.serverId)"))
        val host = function(ui, "fun EncryptionHost(")
        assertTrue(host.contains("if (change.open) ChangeSheet(entry.keys)"))
        val sheet = function(ui, "private fun ChangeSheet(")
        assertTrue(sheet.contains("properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),"))
        assertTrue(sheet.contains("take = model::typeNew,"))
        assertTrue(sheet.contains("take = model::typeConfirm,"))
        assertTrue(sheet.contains("for (line in KeyRules.ruleLines(s.rules)) {"))
        assertTrue(sheet.contains("stateDescription = if (line.met) met else notMet"))
        assertTrue(sheet.contains("error = KeyRules.mismatch(s)?.let { tr(it) },"))
        assertTrue(sheet.contains("enabled = SubmitRules.enabled(s.busy, KeyRules.canChange(s))"))
        assertTrue(sheet.contains("s.said?.let { ErrorLine(tr(it)) }"))
        val core = source("app/AppCore.kt")
        assertTrue(core.contains("entry.timedFlow.map { it.snapshot.encryption to KeyRules.signedIn(it.snapshot.phase) }"))
        assertTrue(core.contains(".collect { (e, signedIn) -> entry.keys.stateChanged(e, signedIn) }"))
        assertTrue(core.contains("it.keys.background()"))
        assertTrue(core.contains("entry.keys.closeScreens()"))
        assertTrue(core.contains("if (nav.accountScreen != e.serverId) e.keys.closeUnless { navFlow.value.accountScreen == e.serverId }"))
    }
}
