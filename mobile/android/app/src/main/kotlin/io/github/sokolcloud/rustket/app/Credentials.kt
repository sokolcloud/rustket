package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.PasswordRule
import io.github.sokolcloud.rustket.ffi.Refusal
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** The facade's calls for the own password and e-mail (docs/mobile.md, "Own password and e-mail"); tests answer them. */
interface CredentialCalls {
    suspend fun profile(): OwnProfile

    suspend fun passwordPolicy(): PasswordPolicy

    /** Synchronous and cheap: called on every change of the two password fields. */
    fun checkPassword(new: String, confirm: String): PasswordCheck

    suspend fun requestProfileCode()

    suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile

    suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile

    /** `encryption_reset_keys`: the own encryption keys reset, the account signed out. */
    suspend fun resetKeys(factor: CredentialFactor, proof: String?)

    companion object {
        fun of(account: Account): CredentialCalls = object : CredentialCalls {
            override suspend fun profile(): OwnProfile = account.profile()

            override suspend fun passwordPolicy(): PasswordPolicy = account.passwordPolicy()

            override fun checkPassword(new: String, confirm: String): PasswordCheck = account.checkPassword(new, confirm)

            override suspend fun requestProfileCode() = account.requestProfileCode()

            override suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile =
                account.changePassword(newPassword, factor, proof)

            override suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile =
                account.changeEmail(address, factor, proof)

            override suspend fun resetKeys(factor: CredentialFactor, proof: String?) = account.encryptionResetKeys(factor, proof)
        }
    }
}

/** How a field of the sheet takes text: its security, keyboard, autofill hint and bound follow from it. */
enum class InputKind { NEW_PASSWORD, CURRENT_PASSWORD, APP_CODE, EMAIL_CODE, ADDRESS }

/** The keyboard of a field (mapped to Compose's `KeyboardType` by the sheet). */
enum class Keys { PASSWORD, NUMBER, ASCII, EMAIL }

/**
 * What the sheet changes, one per visit: the password, the e-mail address, or the own encryption
 * keys' reset ([ENCRYPTION_RESET]: nothing to type but the second factor, after the warning).
 */
enum class CredentialKind { PASSWORD, EMAIL, ENCRYPTION_RESET }

/** A field of the sheet; [PROOF]: the current password or the code its factor asks for. */
enum class CredentialField { NEW_PASSWORD, CONFIRM, ADDRESS, PROOF }

/** The e-mailed code of the `Email` factor: none asked yet, asked (the person's tap), sent. */
enum class CodeStep { NOT_SENT, SENDING, SENT }

/** What the person typed. Every field is a secret: never written out, [toString] says only which are filled. */
data class CredentialForm(
    val newPassword: String = "",
    val confirm: String = "",
    val address: String = "",
    val proof: String = "",
) {
    fun of(field: CredentialField): String = when (field) {
        CredentialField.NEW_PASSWORD -> newPassword
        CredentialField.CONFIRM -> confirm
        CredentialField.ADDRESS -> address
        CredentialField.PROOF -> proof
    }

    fun with(field: CredentialField, text: String): CredentialForm = when (field) {
        CredentialField.NEW_PASSWORD -> copy(newPassword = text)
        CredentialField.CONFIRM -> copy(confirm = text)
        CredentialField.ADDRESS -> copy(address = text)
        CredentialField.PROOF -> copy(proof = text)
    }

    override fun toString(): String = "CredentialForm(filled=${CredentialField.entries.filter { of(it).isNotEmpty() }})"
}

/** A rule of the server's policy as the list under the password shows it: its sentence and whether the password meets it. */
data class RuleLine(val rule: PasswordRule, val text: LocalizedText, val met: Boolean)

/**
 * How a change ended other than `Ok`: a sentence at [field] (null: the sheet's own line), or
 * [unsure] (the answer is not known: the "may have been changed" line); what is emptied
 * ([clearProof]; [newCode]: an e-mailed code must be asked for again); [reread]: the factor
 * changed, read the profile again and show its prompt; [policyAgain]: read the policy again.
 */
data class CredentialOutcome(
    val field: CredentialField?,
    val text: LocalizedText,
    val unsure: Boolean = false,
    val clearProof: Boolean = false,
    val newCode: Boolean = false,
    val reread: Boolean = false,
    val policyAgain: Boolean = false,
)

object CredentialRules {
    /** Whether a gesture may close the sheet of [s] ([SheetRules.closesByGesture]). */
    fun closesByGesture(s: CredentialState): Boolean = SheetRules.closesByGesture(s.sending, CredentialField.entries.map(s.form::of))

    /** The most UTF-16 code units of a password field (the facade takes 1,024 bytes of UTF-8 at most). */
    const val MAX_PASSWORD = 1024

    /** The most UTF-16 code units of a code field. */
    const val MAX_CODE = 64

    /** How [field] takes text while the change needs [factor]. */
    fun input(field: CredentialField, factor: CredentialFactor?): InputKind = when (field) {
        CredentialField.NEW_PASSWORD, CredentialField.CONFIRM -> InputKind.NEW_PASSWORD
        CredentialField.ADDRESS -> InputKind.ADDRESS
        CredentialField.PROOF -> when (factor) {
            CredentialFactor.PASSWORD -> InputKind.CURRENT_PASSWORD
            CredentialFactor.EMAIL -> InputKind.EMAIL_CODE
            else -> InputKind.APP_CODE
        }
    }

    /**
     * Whether the field is a secure one (obfuscated, no copy or cut, a show toggle): passwords only.
     * A code is a plain field, shown as typed, as on the login screen: a secure field tells autofill
     * it takes a password, and a saved password must never go out as a code.
     */
    fun secure(kind: InputKind): Boolean = kind == InputKind.NEW_PASSWORD || kind == InputKind.CURRENT_PASSWORD

    /** The platform's autofill hint (Android's `View.AUTOFILL_HINT_*` names): codes are one-time codes, never a password. */
    fun autofillHint(kind: InputKind): String = when (kind) {
        InputKind.NEW_PASSWORD -> "newPassword"
        InputKind.CURRENT_PASSWORD -> "password"
        InputKind.APP_CODE -> "2faAppOTPCode"
        InputKind.EMAIL_CODE -> "emailOTPCode"
        InputKind.ADDRESS -> "emailAddress"
    }

    /** The keyboard: the password keyboard for passwords; for codes and the address the login screen's (no autocorrect). */
    fun keys(kind: InputKind): Keys = when (kind) {
        InputKind.NEW_PASSWORD, InputKind.CURRENT_PASSWORD -> Keys.PASSWORD
        InputKind.EMAIL_CODE -> Keys.NUMBER
        InputKind.APP_CODE -> Keys.ASCII
        InputKind.ADDRESS -> Keys.EMAIL
    }

    /** Whether [heldBack] is a failed read that "Retry" can read again (the sheet's or the screen's). */
    fun retries(s: CredentialState, screen: ProfileState): Boolean =
        s.readFailure != null || screen.profile == null && screen.readFailure != null

    /**
     * [new] as an edit of [old] in a field of [kind], cut to its bound: what the edit put in is cut
     * at the bound (a paste across it keeps what fits), never inside a surrogate pair. The field
     * and the model cut alike, so what is sent is what the field shows.
     */
    fun fit(kind: InputKind, old: String, new: String): String {
        val max = maxLength(kind) ?: return new
        return ProfileRules.fit(old, new, max)
    }

    /** Whether a proof is over the facade's limit of 1,024 bytes of UTF-8. */
    fun proofTooLong(proof: String?): Boolean = (proof?.toByteArray(Charsets.UTF_8)?.size ?: 0) > MAX_PASSWORD

    /** The most UTF-16 code units the field takes; null: no bound of the app's own (the facade judges the address). */
    fun maxLength(kind: InputKind): Int? = when (kind) {
        InputKind.NEW_PASSWORD, InputKind.CURRENT_PASSWORD -> MAX_PASSWORD
        InputKind.APP_CODE, InputKind.EMAIL_CODE -> MAX_CODE
        InputKind.ADDRESS -> null
    }

    /**
     * Why the change does not take a tap though the form may be complete, for a line in the sheet;
     * null when nothing holds it back. [screen]: the profile screen's state, whose write slot and
     * connection the change needs.
     */
    fun heldBack(s: CredentialState, screen: ProfileState): LocalizedText? = when {
        s.readFailure != null -> s.readFailure
        !screen.connected -> text("mobile.invite.not_connected")
        // The screen's own profile is gone (signed out, or reconnecting): its failure, or not connected.
        screen.profile == null -> screen.readFailure ?: if (screen.loading) null else text("mobile.invite.not_connected")
        screen.profile?.canSend == false || s.profile?.canSend == false -> text("mobile.invite.not_connected")
        else -> screen.busy?.takeUnless { s.sending && it in setOf(ProfileWrite.PASSWORD, ProfileWrite.EMAIL, ProfileWrite.KEYS) }?.let(::busyText)
    }

    /** What the profile screen's one write slot is busy with. */
    fun busyText(write: ProfileWrite): LocalizedText = when (write) {
        ProfileWrite.SAVE -> text("mobile.profile.saving")
        ProfileWrite.AVATAR, ProfileWrite.RESET -> text("mobile.profile.avatar_saving")
        ProfileWrite.PASSWORD -> text("mobile.profile.changing_password")
        ProfileWrite.EMAIL -> text("mobile.profile.changing_email")
        ProfileWrite.KEYS -> text("mobile.e2e.resetting")
        ProfileWrite.DELETE -> text("mobile.delete.running")
    }

    /** Whether [kind] may change on this server for this user. */
    fun rights(profile: OwnProfile, kind: CredentialKind): FieldState = when (kind) {
        CredentialKind.PASSWORD -> profile.credentials.password
        CredentialKind.EMAIL -> profile.credentials.email
        // Offered by the encryption state ([KeyRules.section]); the facade decides at the call.
        CredentialKind.ENCRYPTION_RESET -> FieldState.EDITABLE
    }

    /** The section's button opens the sheet only for an editable one; a locked one shows its line instead. */
    fun offered(profile: OwnProfile, kind: CredentialKind): Boolean = rights(profile, kind) == FieldState.EDITABLE

    /** The line of a locked section. */
    fun lockedText(kind: CredentialKind): LocalizedText = when (kind) {
        CredentialKind.PASSWORD -> text("account.password_locked")
        CredentialKind.EMAIL -> text("account.locked")
        CredentialKind.ENCRYPTION_RESET -> text("admin.not_allowed")
    }

    /**
     * The line of a locked section for this person: without a password on the server (signed in
     * only through another service, whose deletion the user name confirms) nothing is switched
     * off, there is none to change.
     */
    fun lockedText(profile: OwnProfile, kind: CredentialKind): LocalizedText =
        if (kind == CredentialKind.PASSWORD && profile.deletion.confirm == DeletionConfirm.USERNAME) text("mobile.profile.no_password") else lockedText(kind)

    /** The write of the profile screen's one slot that [kind] takes. */
    fun write(kind: CredentialKind): ProfileWrite = when (kind) {
        CredentialKind.PASSWORD -> ProfileWrite.PASSWORD
        CredentialKind.EMAIL -> ProfileWrite.EMAIL
        CredentialKind.ENCRYPTION_RESET -> ProfileWrite.KEYS
    }

    /** Whether the proof field shows: the current password, an authenticator code, or an e-mailed code once one was sent. */
    fun showsProof(factor: CredentialFactor?, code: CodeStep): Boolean = when (factor) {
        CredentialFactor.PASSWORD, CredentialFactor.TOTP -> true
        CredentialFactor.EMAIL -> code == CodeStep.SENT
        CredentialFactor.NONE, null -> false
    }

    /** Whether the "Send code" step shows (the `Email` factor): the first tap asks for a code, a later one for a new code. */
    fun asksForCode(factor: CredentialFactor?): Boolean = factor == CredentialFactor.EMAIL

    /**
     * The proof field's error where that field is not drawn (the e-mailed code back to "not sent",
     * as after too many wrong codes): said under the code's button until a new code is sent.
     */
    fun codeStepError(s: CredentialState): LocalizedText? =
        if (asksForCode(s.factor) && !showsProof(s.factor, s.code)) error(s, CredentialField.PROOF) else null

    /**
     * Whether the second factor stands before the new password's fields: the e-mailed code, for
     * which the person leaves the app, and what was typed is emptied then ([CredentialModel.background]).
     */
    fun codeFirst(kind: CredentialKind, factor: CredentialFactor?): Boolean = kind == CredentialKind.PASSWORD && factor == CredentialFactor.EMAIL

    /** The sheet's last field, whose keyboard says Done. */
    fun lastField(kind: CredentialKind, factor: CredentialFactor?): CredentialField = when {
        kind == CredentialKind.PASSWORD && (codeFirst(kind, factor) || factor == CredentialFactor.NONE) -> CredentialField.CONFIRM
        kind == CredentialKind.EMAIL && factor == CredentialFactor.NONE -> CredentialField.ADDRESS
        else -> CredentialField.PROOF
    }

    /** Whether Done must say that the new password does not meet the rules (the button alone is just off). */
    fun saysUnmet(s: CredentialState): Boolean {
        val c = s.check ?: return false
        return s.kind == CredentialKind.PASSWORD && !s.sending && !c.empty && c.policyKnown && c.unmet.isNotEmpty()
    }

    /** The proof field's label. */
    fun proofLabel(factor: CredentialFactor): LocalizedText = when (factor) {
        CredentialFactor.PASSWORD -> text("account.current_password")
        else -> text("account.tfa_code")
    }

    /** The line that says what the factor asks for. */
    fun proofHelp(factor: CredentialFactor, code: CodeStep, username: String?): LocalizedText? = when (factor) {
        CredentialFactor.NONE -> null
        CredentialFactor.PASSWORD -> text("account.tfa_password_help")
        CredentialFactor.TOTP -> text("account.tfa_totp_help")
        CredentialFactor.EMAIL -> when {
            code != CodeStep.SENT -> text("mobile.profile.code_by_email")
            username != null -> text("account.tfa_email_help", "who" to username)
            else -> text("mobile.login.tfa_email_help_unknown")
        }
    }

    /** The button of the code step: "Send code" first, "Send a new code" once one was sent. */
    fun codeButton(code: CodeStep): LocalizedText =
        if (code == CodeStep.SENT) text("account.tfa_resend") else text("mobile.profile.send_code")

    /** What the change sends as its proof: nothing for `None`, the current password as typed, a code trimmed. */
    fun proof(factor: CredentialFactor, typed: String): String? = when (factor) {
        CredentialFactor.NONE -> null
        CredentialFactor.PASSWORD -> typed
        CredentialFactor.TOTP, CredentialFactor.EMAIL -> typed.trim()
    }

    fun ruleText(rule: PasswordRule): LocalizedText = when (rule) {
        is PasswordRule.MinLength -> text("account.pw_min_length", "n" to rule.min.toLong())
        is PasswordRule.MaxLength -> text("account.pw_max_length", "n" to rule.max.toLong())
        is PasswordRule.MaxRepeating -> text("account.pw_max_repeating", "n" to rule.max.toLong())
        PasswordRule.Lowercase -> text("account.pw_lowercase")
        PasswordRule.Uppercase -> text("account.pw_uppercase")
        PasswordRule.Number -> text("account.pw_number")
        PasswordRule.Special -> text("account.pw_special")
    }

    /**
     * The policy's rules, each marked met or not by the facade's [check] (nothing else decides);
     * null (the list is absent, "the server will check the password" instead) while the policy is
     * not known: not read, its read failed, or the check says the facade keeps none.
     */
    fun rules(policy: PasswordPolicy?, check: PasswordCheck?): List<RuleLine>? {
        if (policy == null || check == null || !check.policyKnown) return null
        return policy.rules.map { RuleLine(it, ruleText(it), it !in check.unmet) }
    }

    /** The check's error at [field]: a too long or (once typed into) empty password, a confirmation that differs (once typed). */
    fun checkError(s: CredentialState, field: CredentialField): LocalizedText? {
        val check = s.check ?: return null
        if (s.kind != CredentialKind.PASSWORD) return null
        return when (field) {
            CredentialField.NEW_PASSWORD -> when {
                check.tooLong -> text("mobile.profile.password_too_long")
                check.empty && field in s.typed -> text("account.err_required")
                else -> null
            }
            CredentialField.CONFIRM -> if (check.mismatch && s.form.confirm.isNotEmpty()) text("account.err_password_mismatch") else null
            else -> null
        }
    }

    /** Whether the new address is the one the account has (compared trimmed). */
    private fun sameAddress(s: CredentialState): Boolean {
        val a = s.form.address.trim()
        return s.kind == CredentialKind.EMAIL && a.isNotEmpty() && a == s.profile?.email?.address?.trim()
    }

    /** The error shown at [field]: the last answer's, else the check's; for the address, that it is the current one. */
    fun error(s: CredentialState, field: CredentialField): LocalizedText? =
        s.fieldError?.takeIf { it.first == field }?.second
            ?: checkError(s, field)
            ?: if (field == CredentialField.ADDRESS && sameAddress(s)) text("mobile.profile.same_email") else null

    /**
     * Whether the change takes a tap: the sheet's profile read and [kind][CredentialState.kind]
     * editable; for a password the facade's check with no unmet rule it knows, no mismatch, not
     * empty, not too long; for an address a non-empty one that is not the current one; a proof
     * when the factor asks for one; nothing being sent ([takes]: the profile screen's one slot is
     * free and it can send).
     */
    fun canSubmit(s: CredentialState, takes: Boolean): Boolean {
        val kind = s.kind ?: return false
        val p = s.profile ?: return false
        val factor = s.factor ?: return false
        if (!takes || s.sending || s.loading || s.readFailure != null || rights(p, kind) != FieldState.EDITABLE) return false
        val formOk = when (kind) {
            CredentialKind.PASSWORD -> {
                val c = s.check
                c != null && !c.empty && !c.mismatch && !c.tooLong && c.unmet.isEmpty()
            }
            CredentialKind.EMAIL -> {
                val a = s.form.address.trim()
                a.isNotEmpty() && !sameAddress(s)
            }
            // Nothing to type: the warning was confirmed before the sheet opened.
            CredentialKind.ENCRYPTION_RESET -> true
        }
        if (!formOk) return false
        return factor == CredentialFactor.NONE || (showsProof(factor, s.code) && !proof(factor, s.form.proof).isNullOrEmpty())
    }

    /** The snackbar of a change that answered `Ok`; the new address may be shown. */
    fun done(kind: CredentialKind, address: String): LocalizedText = when (kind) {
        CredentialKind.PASSWORD -> text("mobile.profile.password_changed")
        CredentialKind.EMAIL -> text("mobile.profile.email_changed", "address" to address)
        CredentialKind.ENCRYPTION_RESET -> text("e2e.account_reset_done")
    }

    private fun maybe(kind: CredentialKind): LocalizedText = when (kind) {
        CredentialKind.PASSWORD -> text("mobile.profile.password_maybe")
        CredentialKind.EMAIL -> text("mobile.profile.email_maybe")
        CredentialKind.ENCRYPTION_RESET -> text("mobile.e2e.reset_maybe")
    }

    /**
     * How a change of [kind] sent with [factor] ended with [e]. Only a refusal, a rate limit, a
     * wrong proof, too many attempts, `NotConnected`, the cleartext rule, `Unsupported` and
     * `InvalidArgument` mean nothing changed ([proofTooLong]: the proof is over the facade's limit,
     * said at its own field). `NotSignedIn` and `AccountStopped` can come for a change already sent
     * (a sign-out or the account's end while it ran): said with the "may have been changed" line.
     * `Network`, `Timeout`, `Server`, `Internal` and anything else: the answer is not known. The
     * app never sends a change again by itself.
     */
    fun outcome(kind: CredentialKind, factor: CredentialFactor, e: Throwable, proofTooLong: Boolean = false): CredentialOutcome {
        val info = (e as? FfiException)?.let { ErrorText.info(it) } ?: return CredentialOutcome(null, maybe(kind), unsure = true)
        val password = kind == CredentialKind.PASSWORD
        return when (val k = info.kind) {
            ErrorKind.TwoFactorInvalid -> CredentialOutcome(
                CredentialField.PROOF,
                if (factor == CredentialFactor.PASSWORD) text("mobile.profile.wrong_password") else text("account.tfa_invalid"),
                clearProof = true,
            )
            is ErrorKind.Unauthorized -> when (k.rejection) {
                AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED -> CredentialOutcome(
                    CredentialField.PROOF,
                    if (factor == CredentialFactor.EMAIL) text("mobile.error.two_factor_attempts") else text("mobile.profile.too_many_attempts"),
                    clearProof = true,
                    newCode = factor == CredentialFactor.EMAIL,
                )
                else -> CredentialOutcome(null, ErrorText.of(info))
            }
            is ErrorKind.Refused -> when (k.refusal) {
                Refusal.SECOND_FACTOR_REQUIRED -> CredentialOutcome(
                    null,
                    text("mobile.refusal.second_factor_required"),
                    clearProof = true,
                    newCode = true,
                    reread = true,
                )
                // The reset's sheet has no field for these: its line, in the sheet or the notice.
                Refusal.PASSWORD_REJECTED -> if (kind == CredentialKind.ENCRYPTION_RESET) {
                    CredentialOutcome(null, ErrorText.refusal(k.refusal, null))
                } else {
                    CredentialOutcome(CredentialField.NEW_PASSWORD, text("mobile.refusal.password_rejected"), policyAgain = true)
                }
                // A reset while encryption is off or another reset runs.
                Refusal.ENCRYPTION_NOT_WAITING -> CredentialOutcome(null, text("e2e.reset_not_ready"))
                Refusal.NOT_ALLOWED -> CredentialOutcome(null, lockedText(kind))
                Refusal.OTHER -> if (password || kind == CredentialKind.ENCRYPTION_RESET) {
                    CredentialOutcome(null, ErrorText.refusal(k.refusal, null))
                } else {
                    CredentialOutcome(CredentialField.ADDRESS, text("mobile.profile.email_refused"))
                }
                else -> CredentialOutcome(null, ErrorText.refusal(k.refusal, null))
            }
            is ErrorKind.RateLimited -> CredentialOutcome(null, ProfileRules.rateLimitText(k.retryAfterMs))
            // The proof over the facade's 1,024 bytes: at its own field.
            ErrorKind.InvalidArgument -> if (proofTooLong) {
                CredentialOutcome(CredentialField.PROOF, text("mobile.profile.password_too_long"))
            } else if (kind == CredentialKind.ENCRYPTION_RESET) {
                CredentialOutcome(CredentialField.PROOF, text("account.tfa_invalid"), clearProof = true)
            } else if (password) {
                CredentialOutcome(CredentialField.NEW_PASSWORD, text("account.err_password_policy"))
            } else {
                CredentialOutcome(CredentialField.ADDRESS, text("account.err_email"))
            }
            ErrorKind.NotConnected -> CredentialOutcome(null, text("mobile.admin.not_connected"))
            ErrorKind.NotSignedIn -> CredentialOutcome(null, text("mobile.error.not_signed_in"), unsure = true)
            // As `NotSignedIn`: the account's end also answers a change already sent.
            ErrorKind.AccountStopped -> CredentialOutcome(null, text("mobile.error.account_stopped"), unsure = true)
            ErrorKind.CleartextNotAllowed -> CredentialOutcome(null, text("mobile.add_server.https_only"))
            ErrorKind.Unsupported -> CredentialOutcome(null, text("mobile.status.unsupported"))
            else -> CredentialOutcome(null, maybe(kind), unsure = true)
        }
    }

    /** The "may have been changed" line of an answer not known, under [o]'s own sentence when that is another. */
    fun maybeLine(kind: CredentialKind, o: CredentialOutcome): LocalizedText? =
        if (o.unsure && o.text != maybe(kind)) maybe(kind) else null

    /** [o] as a snackbar once the sheet is closed: what did not change and why, or the "may have been changed" line. */
    fun notice(kind: CredentialKind, o: CredentialOutcome): LocalizedText = when {
        o.unsure -> maybe(kind)
        kind == CredentialKind.PASSWORD -> text("mobile.profile.password_failed_why", "why" to o.text)
        kind == CredentialKind.ENCRYPTION_RESET -> text("mobile.e2e.reset_failed_why", "why" to o.text)
        else -> text("mobile.profile.email_failed_why", "why" to o.text)
    }

    /** The sentence of a code request that failed (nothing to keep: the person taps again). */
    fun codeError(e: Throwable): LocalizedText {
        val info = (e as? FfiException)?.let { ErrorText.info(it) } ?: return text("mobile.error.internal")
        return when (val k = info.kind) {
            is ErrorKind.RateLimited -> {
                val ms = k.retryAfterMs?.toSafeLong()?.takeIf { it > 0 } ?: return text("account.tfa_rate_limited_soon")
                text("account.tfa_rate_limited", "s" to Countdown.seconds(ms))
            }
            ErrorKind.NotConnected -> text("mobile.admin.not_connected")
            ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
            else -> ErrorText.room(info)
        }
    }
}

/**
 * The sheet that changes the own password or e-mail address ([CredentialKind]) over the profile
 * screen: open or closed ([CredentialState.kind]), the profile read when it opens (for the
 * second factor its change needs, `credentials.factor`) and again after the factor changed, the
 * server's password policy read when a password sheet opens, the facade's check of the two
 * password fields on every change, the e-mailed code asked for only by the person's tap
 * ([requestCode]), and the change: one call per tap ([submit]) with the factor the shown prompt
 * was for, in the profile screen's one write slot ([ProfileModel.beginCredential]: one call at a
 * time across this sheet and the screen's save and avatar), in [actionScope] (the app's), so
 * closing the sheet does not stop it; its answer then comes as a snackbar ([post]). Never sent
 * again by the app.
 *
 * What was typed lives only here, in memory: it is never saved, logged or written out, and it is
 * dropped when the sheet closes and when a change answers `Ok`; the secret fields (not a new
 * address) are emptied when the app's screens go to the background ([background]). A rotation keeps it (the model
 * outlives the activity); a process death does not (the sheet comes back closed).
 */
class CredentialModel(
    private val calls: CredentialCalls,
    private val profile: ProfileModel,
    private val scope: CoroutineScope,
    private val actionScope: CoroutineScope,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    private val keysReset: () -> Unit = {},
) {
    private val lock = Any()
    private var visits = 0L
    private var readJob: Job? = null
    private var policyJob: Job? = null
    private val stateFlow = MutableStateFlow(CredentialState())

    val state: StateFlow<CredentialState> = stateFlow.asStateFlow()

    /** Whether the change takes a tap now ([CredentialRules.canSubmit] with the profile screen's slot). */
    fun canSubmit(s: CredentialState = stateFlow.value): Boolean = CredentialRules.canSubmit(s, profile.takesATap())

    /** Opens the sheet for [kind]: reads the profile (and, for a password, the policy). A sheet already open stays as it is. */
    fun open(kind: CredentialKind): Unit = synchronized(lock) {
        if (stateFlow.value.kind != null) return
        val visit = ++visits
        val fresh = CredentialState(kind = kind, visit = visit, loading = true, policyReading = kind == CredentialKind.PASSWORD)
        stateFlow.value = fresh.copy(check = check(fresh))
        readProfile(visit)
        if (kind == CredentialKind.PASSWORD) readPolicy(visit)
    }

    /** A test's seam: runs first in [closeUnless], before the lock (a test stalls the navigation's collector there). */
    @Volatile internal var deciding: (() -> Unit)? = null

    /** Closes the sheet: what was typed goes; a change under way goes on (its answer comes as a snackbar). */
    fun close(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.kind == null) return
        readJob?.cancel()
        policyJob?.cancel()
        stateFlow.value = CredentialState(visit = s.visit)
    }

    /**
     * The navigation's collector: closes the sheet unless [shown] (read under the lock, against the
     * navigation as it is now), so that a late pass for an older state cannot close a sheet opened since.
     */
    fun closeUnless(shown: () -> Boolean): Unit {
        deciding?.invoke()
        synchronized(lock) { if (!shown()) close() }
    }

    /**
     * The app's screens went to the background: what was typed into the secret fields goes (a new
     * password and its confirmation, the current password or the code) and the fields' "show"
     * toggles go back to hidden ([CredentialState.hidden]); the sheet, a new address and a change
     * under way stay (its answer is said as usual).
     */
    fun background(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.kind == null) return
        val next = s.copy(
            form = s.form.copy(newPassword = "", confirm = "", proof = ""),
            typed = s.typed - setOf(CredentialField.NEW_PASSWORD, CredentialField.CONFIRM, CredentialField.PROOF),
            hidden = s.hidden + 1,
            cleared = s.cleared || s.form.newPassword.isNotEmpty() || s.form.confirm.isNotEmpty() || s.form.proof.isNotEmpty(),
        )
        stateFlow.value = next.copy(check = check(next))
    }

    /** "Retry" after the profile could not be read: reads it again. */
    fun retryRead(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.kind == null || s.readFailure == null || s.loading) return
        readProfile(s.visit)
    }

    /**
     * The person changed [field] to [text]; false when the sheet does not take it now (closed, or
     * the change is being sent). Text past the field's bound ([CredentialRules.maxLength]) is not taken.
     */
    fun type(field: CredentialField, text: String, drawn: InputKind? = null): Boolean = synchronized(lock) {
        val s = stateFlow.value
        val kind = CredentialRules.input(field, s.factor)
        // Text the sheet took in a field drawn for another factor (a keystroke in the frame of a
        // factor change) never goes into this one: the current password must not become a code.
        if (drawn != null && drawn != kind) return false
        if (s.kind == null || s.sending) return false
        val fitted = CredentialRules.fit(kind, s.form.of(field), text)
        val next = s.copy(
            form = s.form.with(field, fitted),
            typed = s.typed + field,
            fieldError = s.fieldError?.takeIf { it.first != field },
            cleared = false,
        )
        stateFlow.value = next.copy(check = check(next))
        true
    }

    /** "Send code" / "Send a new code" (the `Email` factor): one `request_profile_code` per tap. */
    fun requestCode() {
        val visit: Long
        val before: CodeStep
        synchronized(lock) {
            val s = stateFlow.value
            if (s.kind == null || s.sending || s.loading || !CredentialRules.asksForCode(s.factor) || s.code == CodeStep.SENDING) return
            visit = s.visit
            before = s.code
            stateFlow.value = s.copy(code = CodeStep.SENDING, codeSaid = null)
        }
        actionScope.launch {
            val error = try {
                calls.requestProfileCode()
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            if (error != null) log("profile code request failed: ${error.javaClass.simpleName}")
            synchronized(lock) {
                val s = stateFlow.value
                if (s.kind == null || s.visit != visit) return@launch
                when {
                    error == null -> stateFlow.value =
                        s.copy(code = CodeStep.SENT, codeSaid = null, fieldError = s.fieldError?.takeIf { it.first != CredentialField.PROOF })
                    // Another factor now (the facade sends a code only for `Email`): read it and show its prompt.
                    (error as? FfiException)?.let { ErrorText.info(it).kind } == ErrorKind.InvalidArgument -> {
                        stateFlow.value = s.copy(code = CodeStep.NOT_SENT, again = true)
                        readProfile(visit)
                    }
                    else -> stateFlow.value = s.copy(code = before, codeSaid = CredentialRules.codeError(error))
                }
            }
        }
    }

    /** The keyboard's Done where the change takes no tap: says why at the new password when a rule is not met. */
    fun sayUnmet(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (CredentialRules.saysUnmet(s)) stateFlow.value = s.copy(fieldError = CredentialField.NEW_PASSWORD to text("account.err_password_policy"))
    }

    /** The change: one `change_password` or `change_email` with the shown prompt's factor and its proof, only when [canSubmit]. */
    fun submit() {
        val kind: CredentialKind
        val factor: CredentialFactor
        val value: String
        val proof: String?
        val visit: Long
        synchronized(lock) {
            val s = stateFlow.value
            // The form's part here; the profile screen's slot (free, able to send) is taken at once
            // by beginCredential, whose answer alone decides.
            if (!CredentialRules.canSubmit(s, takes = true)) return
            kind = s.kind ?: return
            factor = s.factor ?: return
            if (!profile.beginCredential(CredentialRules.write(kind))) return
            value = when (kind) {
                CredentialKind.PASSWORD -> s.form.newPassword
                CredentialKind.EMAIL -> s.form.address.trim()
                CredentialKind.ENCRYPTION_RESET -> ""
            }
            proof = CredentialRules.proof(factor, s.form.proof)
            visit = s.visit
            stateFlow.value = s.copy(sending = true, said = null, maybe = null, again = false, fieldError = null, codeSaid = null)
        }
        actionScope.launch {
            var answer: Result<OwnProfile?>? = null
            try {
                answer = try {
                    Result.success(
                        when (kind) {
                            CredentialKind.PASSWORD -> calls.changePassword(value, factor, proof)
                            CredentialKind.EMAIL -> calls.changeEmail(value, factor, proof)
                            CredentialKind.ENCRYPTION_RESET -> {
                                calls.resetKeys(factor, proof)
                                null
                            }
                        },
                    )
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Result.failure(e)
                }
            } finally {
                // The app is going away: the slot is free again, nothing else is said.
                if (answer == null) profile.endCredential(CredentialRules.write(kind), null)
            }
            finish(kind, factor, value, proof, visit, answer)
        }
    }

    private fun finish(kind: CredentialKind, factor: CredentialFactor, value: String, proof: String?, visit: Long, answer: Result<OwnProfile?>) {
        val error = answer.exceptionOrNull()
        // Only the kind: never a value.
        if (error != null) log("own ${kind.name.lowercase()} change failed: ${error.javaClass.simpleName}")
        profile.endCredential(CredentialRules.write(kind), answer.getOrNull())
        val notice: LocalizedText? = synchronized(lock) {
            val s = stateFlow.value
            val here = s.kind != null && s.visit == visit
            if (error == null) {
                // Changed: the sheet closes and what was typed goes.
                if (here) {
                    readJob?.cancel()
                    policyJob?.cancel()
                    stateFlow.value = CredentialState(visit = s.visit)
                }
                // The reset ended signed out: the login screen says it (also after the server's own
                // end of the session came first), no notice.
                if (kind == CredentialKind.ENCRYPTION_RESET) return@synchronized null
                return@synchronized CredentialRules.done(kind, value)
            }
            val o = CredentialRules.outcome(kind, factor, error, proofTooLong = CredentialRules.proofTooLong(proof))
            if (!here) return@synchronized CredentialRules.notice(kind, o)
            val form = if (o.clearProof) s.form.copy(proof = "") else s.form
            val next = s.copy(
                sending = false,
                form = form,
                typed = if (o.clearProof) s.typed - CredentialField.PROOF else s.typed,
                fieldError = o.field?.let { it to o.text },
                said = if (o.field == null && !o.reread) o.text else null,
                maybe = CredentialRules.maybeLine(kind, o),
                again = o.reread,
                code = if (o.newCode) CodeStep.NOT_SENT else s.code,
            )
            stateFlow.value = next.copy(check = check(next))
            if (o.reread) readProfile(visit)
            if (o.policyAgain) readPolicy(visit)
            null
        }
        if (error == null && kind == CredentialKind.ENCRYPTION_RESET) keysReset()
        notice?.let(post)
    }

    /** Under [lock]: the facade's check of the two password fields (a password sheet only). */
    private fun check(s: CredentialState): PasswordCheck? =
        if (s.kind == CredentialKind.PASSWORD) calls.checkPassword(s.form.newPassword, s.form.confirm) else null

    /** Under [lock]: reads the profile for the factor; a factor other than the shown one empties the proof and asks for a new code. */
    private fun readProfile(visit: Long) {
        readJob?.cancel()
        stateFlow.update { it.copy(loading = true, readFailure = null) }
        readJob = scope.launch {
            val answer = try {
                Result.success(calls.profile())
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            synchronized(lock) {
                val s = stateFlow.value
                if (s.kind == null || s.visit != visit) return@launch
                answer.fold(
                    onSuccess = { p ->
                        val factor = p.credentials.factor
                        val changed = s.factor != null && s.factor != factor
                        stateFlow.value = s.copy(
                            profile = p,
                            factor = factor,
                            loading = false,
                            readFailure = null,
                            form = if (changed) s.form.copy(proof = "") else s.form,
                            code = if (changed) CodeStep.NOT_SENT else s.code,
                        )
                    },
                    onFailure = { e ->
                        log("own profile read failed: ${e.javaClass.simpleName}")
                        val why = (e as? FfiException)?.let(ProfileRules::readFailure) ?: text("mobile.error.internal")
                        stateFlow.value = s.copy(loading = false, readFailure = why)
                    },
                )
            }
        }
    }

    /** Under [lock]: reads the policy; a failed read leaves it unknown (the server checks the password). */
    private fun readPolicy(visit: Long) {
        policyJob?.cancel()
        stateFlow.update { it.copy(policy = null, policyReading = true) }
        policyJob = scope.launch {
            val policy = try {
                calls.passwordPolicy()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("password policy read failed: ${e.javaClass.simpleName}")
                null
            }
            synchronized(lock) {
                val s = stateFlow.value
                if (s.kind == null || s.visit != visit) return@launch
                val next = s.copy(policy = policy, policyReading = false)
                stateFlow.value = next.copy(check = check(next))
            }
        }
    }

    override fun toString(): String = "CredentialModel(${stateFlow.value})"
}

/**
 * The credentials' sheet: [kind] (null: closed) and its [visit]; the [profile] read when it
 * opened ([loading]; [readFailure]) and its [factor]; the password [policy] ([policyReading]);
 * what was typed ([form]; [typed]: the fields typed into) and the facade's [check] of it; the
 * e-mailed [code] step and its line ([codeSaid]); [sending] the change; how it ended: a sentence
 * at a field ([fieldError]) or the sheet's own line ([said]), [maybe] the "may have been changed"
 * line, [again] "Confirm the change again." (the factor changed); [hidden]: how many times the app's
 * screens went to the background while the sheet was open (its fields start again from the model,
 * hidden); [cleared]: that emptied something, until the next letter.
 */
data class CredentialState(
    val kind: CredentialKind? = null,
    val visit: Long = 0,
    val profile: OwnProfile? = null,
    val loading: Boolean = false,
    val readFailure: LocalizedText? = null,
    val factor: CredentialFactor? = null,
    val policy: PasswordPolicy? = null,
    val policyReading: Boolean = false,
    val form: CredentialForm = CredentialForm(),
    val typed: Set<CredentialField> = emptySet(),
    val check: PasswordCheck? = null,
    val code: CodeStep = CodeStep.NOT_SENT,
    val codeSaid: LocalizedText? = null,
    val sending: Boolean = false,
    val fieldError: Pair<CredentialField, LocalizedText>? = null,
    val said: LocalizedText? = null,
    val maybe: LocalizedText? = null,
    val again: Boolean = false,
    val hidden: Long = 0,
    val cleared: Boolean = false,
) {
    // What was typed and the profile's values are never written out.
    override fun toString(): String =
        "CredentialState(kind=$kind, visit=$visit, profile=${profile != null}, loading=$loading, readFailure=${readFailure?.key}, " +
            "factor=$factor, policy=${policy?.rules?.size}, policyReading=$policyReading, form=$form, typed=$typed, " +
            "check=${check?.let { "known=${it.policyKnown}, unmet=${it.unmet.size}, mismatch=${it.mismatch}, empty=${it.empty}, tooLong=${it.tooLong}" }}, " +
            "code=$code, codeSaid=${codeSaid?.key}, sending=$sending, fieldError=${fieldError?.let { it.first to it.second.key }}, " +
            "said=${said?.key}, maybe=${maybe?.key}, again=$again, hidden=$hidden, cleared=$cleared)"
}
