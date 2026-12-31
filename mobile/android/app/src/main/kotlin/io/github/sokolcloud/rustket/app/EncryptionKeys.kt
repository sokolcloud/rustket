package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PassphraseRuleKind
import io.github.sokolcloud.rustket.ffi.PassphraseRules
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** The facade's calls on the own encryption keys (docs/mobile.md, "Changing the keys"); tests answer them. */
interface KeyCalls {
    /** `encryption_passphrase_rules`: synchronous, as the person types. */
    fun rules(candidate: String): PassphraseRules

    suspend fun change(passphrase: String)

    suspend fun reset(factor: CredentialFactor, proof: String?)

    companion object {
        fun of(account: Account): KeyCalls = object : KeyCalls {
            override fun rules(candidate: String): PassphraseRules = account.encryptionPassphraseRules(candidate)

            override suspend fun change(passphrase: String) = account.encryptionChangePassphrase(passphrase)

            override suspend fun reset(factor: CredentialFactor, proof: String?) = account.encryptionResetKeys(factor, proof)
        }
    }
}

/**
 * What the account's encryption section offers: "Change passphrase" ([change]), else the
 * desktop's line why not ([changeUnavailable]); "Reset encryption key" ([reset]).
 */
data class KeySection(val change: Boolean, val changeUnavailable: LocalizedText?, val reset: Boolean)

/** A line of the passphrase's rules: the desktop's sentence and whether the facade says it is met. */
data class KeyRuleLine(val text: LocalizedText, val met: Boolean)

/** A failed change: its line, and the error's own sentence ([detail]). */
data class ChangeOutcome(val said: LocalizedText, val detail: LocalizedText?)

object KeyRules {
    /** Whether a gesture may close the change's sheet [s] ([SheetRules.closesByGesture]). */
    fun closesByGesture(s: ChangeState): Boolean = SheetRules.closesByGesture(s.busy, listOf(s.typed.value, s.confirm.value))

    /**
     * The section's offers in state [e] of a signed-in account ([signedIn]), as the facade allows
     * them (`encryption_change_passphrase`: `Ready` or `PassphraseToSave`): the change; while the
     * passphrase is needed, the desktop's line that it must be entered first. Nothing for a
     * signed-out account.
     */
    fun section(e: Encryption, signedIn: Boolean): KeySection = KeySection(
        change = signedIn && changeAllowed(e),
        changeUnavailable = if (signedIn && e is Encryption.PassphraseNeeded) text("e2e.account_change_unavailable") else null,
        reset = signedIn && resetAllowed(e),
    )

    /**
     * The states in which the facade takes the own keys' reset (any but `Off` and `ReadOnly`), less
     * `Loading` (the server's settings may not be known yet: refused then).
     */
    fun resetAllowed(e: Encryption): Boolean = e != Encryption.Off && e != Encryption.ReadOnly && e != Encryption.Loading

    /** The reset's warning: everything it does, in the desktop's words. */
    fun resetWarning(): List<LocalizedText> = listOf(text("e2e.account_reset_help"), text("e2e.account_reset_confirm"))

    /**
     * The login screen's line after a sign-out: the reset's own words when this account's reset
     * ended it ([keysReset], whatever reason the server gave), else the reason's sentence.
     */
    fun signedOutLine(reason: SignedOutReason?, keysReset: Boolean): LocalizedText? =
        if (keysReset) {
            text("mobile.e2e.reset_done", "done" to text("e2e.account_reset_done"), "then" to text("e2e.account_reset_done_body"))
        } else {
            StatusText.signedOut(reason)
        }

    /** Whether the account counts as signed in for the section: a suspended session is still the person's. */
    fun signedIn(phase: AccountPhase): Boolean = phase == AccountPhase.SignedIn || phase == AccountPhase.Suspended

    /** The states in which the facade takes a change. */
    fun changeAllowed(e: Encryption): Boolean = e == Encryption.Ready || e == Encryption.PassphraseToSave

    /** A rule's sentence: the desktop's. */
    fun ruleText(kind: PassphraseRuleKind): LocalizedText = when (kind) {
        PassphraseRuleKind.LENGTH -> text("e2e.account_rule_length")
        PassphraseRuleKind.LOWERCASE -> text("e2e.account_rule_lower")
        PassphraseRuleKind.UPPERCASE -> text("e2e.account_rule_upper")
        PassphraseRuleKind.DIGIT -> text("e2e.account_rule_digit")
        PassphraseRuleKind.SPECIAL -> text("e2e.account_rule_special")
        PassphraseRuleKind.ASCII -> text("e2e.account_rule_ascii")
    }

    /** The rules' lines in the facade's order, each with whether it is met; none before the first answer. */
    fun ruleLines(rules: PassphraseRules?): List<KeyRuleLine> = rules?.rules.orEmpty().map { KeyRuleLine(ruleText(it.rule), it.met) }

    /** The mismatch line: once the confirmation has something in it and the two differ. */
    fun mismatch(s: ChangeState): LocalizedText? =
        if (!s.confirm.isEmpty && s.typed.value != s.confirm.value) text("e2e.account_mismatch") else null

    /**
     * "Change password" takes a tap only when the facade says every rule is met for what is in the
     * first field, the confirmation is the same, the state is known and nothing runs.
     */
    fun canChange(s: ChangeState): Boolean =
        s.open && !s.busy && !s.waiting && s.rules?.allMet == true && !s.typed.isEmpty && s.typed.value == s.confirm.value

    /**
     * A change's failure: after `NotConnected`, `Network` or `Server` the server may hold the new
     * passphrase all the same (its answer was lost): the line says so, and the state shows the rest;
     * a refusal its own sentence; anything else "could not be changed" with the error's sentence.
     */
    fun changeOutcome(e: Throwable): ChangeOutcome {
        val info = (e as? FfiException)?.let { ErrorText.info(it) } ?: return ChangeOutcome(text("mobile.e2e.change_failed"), text("mobile.error.internal"))
        return when (val k = info.kind) {
            ErrorKind.NotConnected, ErrorKind.Network, ErrorKind.Server, ErrorKind.NotSignedIn, ErrorKind.AccountStopped ->
                ChangeOutcome(text("mobile.e2e.change_maybe_applied"), null)
            is ErrorKind.Refused -> ChangeOutcome(ErrorText.refusal(k.refusal, null), null)
            else -> ChangeOutcome(text("mobile.e2e.change_failed"), EncryptionRules.detail(e))
        }
    }
}

/**
 * The passphrase change's sheet: [open] and its [visit]; the new passphrase ([typed]) and its
 * confirmation ([confirm]), only here, in memory; the facade's [rules] for [typed]; [busy] while
 * the change runs; [waiting] while the state is `Loading`; what a failed change said ([said],
 * [detail]); [cleared]: what was typed went with a trip to the background (until the next letter).
 */
data class ChangeState(
    val open: Boolean = false,
    val visit: Long = 0,
    val typed: Secret = Secret.EMPTY,
    val confirm: Secret = Secret.EMPTY,
    val rules: PassphraseRules? = null,
    val busy: Boolean = false,
    val waiting: Boolean = false,
    val said: LocalizedText? = null,
    val detail: LocalizedText? = null,
    val cleared: Boolean = false,
) {
    // Never a typed value; the rules say only which are met.
    override fun toString(): String =
        "ChangeState(open=$open, visit=$visit, typed=$typed, confirm=$confirm, allMet=${rules?.allMet}, busy=$busy, " +
            "waiting=$waiting, said=${said?.key}, detail=${detail?.key}, cleared=$cleared)"
}

/**
 * The account's own keys (docs/mobile.md, "Changing the keys"), following the facade's state
 * ([stateChanged]) and never ahead of it. The change's sheet opens only where the section offers
 * it; the rules are the facade's for every edit of the first field; one
 * `encryption_change_passphrase` per tap, in [actionScope] (the app's): closing the sheet does
 * not stop it, and its answer is then a notice ([post]). Success says the desktop's sentence and
 * closes the sheet. `Loading` keeps the sheet (its action off); a state that settles where no
 * change is taken closes it. The typed values live only in [change], in memory: never saved or
 * logged, emptied when the app goes to the background (the sheet stays, a change under way goes
 * on and says how it ended) and dropped when the sheet closes.
 */
class KeysModel(
    private val calls: KeyCalls,
    private val actionScope: CoroutineScope,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var visits = 0L
    private var state: Encryption = Encryption.Off
    private var signedIn = false
    private val changeFlow = MutableStateFlow(ChangeState())
    private val askFlow = MutableStateFlow(false)

    val change: StateFlow<ChangeState> = changeFlow.asStateFlow()

    /** The reset's warning is shown (in memory only: never restored after a process death). */
    val resetAsk: StateFlow<Boolean> = askFlow.asStateFlow()

    /** The account's encryption state and whether it is signed in, as the facade published them. */
    fun stateChanged(e: Encryption, signedIn: Boolean) {
        val kept = synchronized(lock) {
            state = e
            this.signedIn = signedIn
            // The warning stays through `Loading` (its button off) and goes where no reset is taken.
            if (askFlow.value && e != Encryption.Loading && !KeyRules.section(e, signedIn).reset) askFlow.value = false
            val c = changeFlow.value
            if (!c.open) return
            val next = when {
                !signedIn -> ChangeState(visit = c.visit)
                e == Encryption.Loading -> c.copy(waiting = true)
                KeyRules.changeAllowed(e) -> c.copy(waiting = false)
                else -> ChangeState(visit = c.visit)
            }
            changeFlow.value = next
            // A sheet closed here while it said the change may have been applied: that line stays, as a notice.
            c.said?.takeIf { !next.open && !c.busy && it.key == "mobile.e2e.change_maybe_applied" }
        }
        kept?.let(post)
    }

    /** Opens the change's sheet where the section offers it; false otherwise. */
    fun openChange(): Boolean = synchronized(lock) {
        if (!KeyRules.section(state, signedIn).change) return false
        if (changeFlow.value.open) return true
        changeFlow.value = ChangeState(open = true, visit = ++visits, rules = calls.rules(""))
        true
    }

    /** Closes the sheet: what was typed goes; a change under way goes on and says how it ended in a notice. */
    fun closeChange(): Unit = synchronized(lock) {
        val c = changeFlow.value
        if (c.open) changeFlow.value = ChangeState(visit = c.visit)
    }

    /** The first field holds [value] (the facade's rules follow it); false when the sheet does not take it now. */
    fun typeNew(value: String): Boolean = synchronized(lock) {
        val c = changeFlow.value
        if (!c.open || c.busy) return false
        val fitted = ProfileRules.fit(c.typed.value, value, EncryptionRules.MAX_PASSPHRASE)
        changeFlow.value = c.copy(typed = Secret.of(fitted), rules = calls.rules(fitted), said = null, detail = null, cleared = false)
        true
    }

    /** The confirmation holds [value]; false when the sheet does not take it now. */
    fun typeConfirm(value: String): Boolean = synchronized(lock) {
        val c = changeFlow.value
        if (!c.open || c.busy) return false
        val fitted = ProfileRules.fit(c.confirm.value, value, EncryptionRules.MAX_PASSPHRASE)
        changeFlow.value = c.copy(confirm = Secret.of(fitted), said = null, detail = null, cleared = false)
        true
    }

    /** "Change password": one call per tap, only when [KeyRules.canChange]. */
    fun submitChange() {
        val value: String
        val visit: Long
        synchronized(lock) {
            val c = changeFlow.value
            if (!KeyRules.canChange(c) || !KeyRules.changeAllowed(state)) return
            value = c.typed.value
            visit = c.visit
            changeFlow.value = c.copy(busy = true, said = null, detail = null)
        }
        actionScope.launch {
            val error = try {
                calls.change(value)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            if (error != null) log("encryption passphrase change failed: ${error.javaClass.simpleName}")
            val notice = synchronized(lock) {
                val c = changeFlow.value
                val here = c.open && c.visit == visit
                if (error == null) {
                    if (here) changeFlow.value = ChangeState(visit = c.visit)
                    text("e2e.account_changed")
                } else {
                    val o = KeyRules.changeOutcome(error)
                    if (here) {
                        changeFlow.value = c.copy(busy = false, said = o.said, detail = o.detail)
                        null
                    } else {
                        o.said
                    }
                }
            }
            notice?.let(post)
        }
    }

    /** The app went to the background: the typed values are emptied; the sheet and a change under way stay. */
    fun background(): Unit = synchronized(lock) {
        val c = changeFlow.value
        if (c.open && (!c.typed.isEmpty || !c.confirm.isEmpty)) {
            changeFlow.value = c.copy(typed = Secret.EMPTY, confirm = Secret.EMPTY, rules = calls.rules(""), cleared = true)
        }
    }

    /** "Reset E2E password" or "Forgot your E2E password?": shows the warning where the reset is offered; false otherwise. */
    fun askReset(): Boolean = synchronized(lock) {
        if (!KeyRules.section(state, signedIn).reset) return false
        askFlow.value = true
        true
    }

    /** The warning's Cancel (or Back). */
    fun cancelReset(): Unit = synchronized(lock) { askFlow.value = false }

    /** The warning's confirmation: true (the second factor's turn may open) only while it is shown and the reset is offered. */
    fun confirmReset(): Boolean = synchronized(lock) {
        val ok = askFlow.value && KeyRules.section(state, signedIn).reset
        // While the state is `Loading` the warning stays (a tap the snapshot let through): its state decides.
        if (ok || state != Encryption.Loading) askFlow.value = false
        ok
    }

    /** Closes the reset's warning unless [shown] (the profile screen is on display), decided under the lock. */
    fun cancelResetUnless(shown: () -> Boolean): Unit = synchronized(lock) {
        if (!shown()) askFlow.value = false
    }

    /** Closes every sheet (the account goes). */
    fun closeScreens(): Unit = synchronized(lock) {
        closeChange()
        askFlow.value = false
    }

    /**
     * Closes the sheets unless [shown] (the account's screen is on display), decided under the
     * model's lock against the navigation as it is then: a late pass of the navigation's collector
     * cannot close what was opened since.
     */
    fun closeUnless(shown: () -> Boolean): Unit = synchronized(lock) {
        if (!shown()) closeChange()
    }

    override fun toString(): String = "KeysModel(${changeFlow.value})"
}
