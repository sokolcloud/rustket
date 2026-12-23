package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountDeletion
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.CredentialRights
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnEmail
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.PasswordRule
import io.github.sokolcloud.rustket.ffi.Refusal
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A profile whose credentials are [password] and [email] with [factor]; the current address [address]. */
fun credProfile(
    factor: CredentialFactor = CredentialFactor.NONE,
    password: FieldState = FieldState.EDITABLE,
    email: FieldState = FieldState.EDITABLE,
    address: String? = "alice@example.org",
    canSend: Boolean = true,
): OwnProfile = ownProfile(canSend = canSend).copy(
    email = address?.let { OwnEmail(it, true) },
    credentials = CredentialRights(email, password, factor),
)

fun passwordCheck(
    known: Boolean = true,
    unmet: List<PasswordRule> = emptyList(),
    mismatch: Boolean = false,
    empty: Boolean = false,
    tooLong: Boolean = false,
) = PasswordCheck(known, unmet, mismatch, empty, tooLong)

/**
 * The credentials sheet's pure rules: the prompt of each factor, the rules list from the facade's
 * check (absent while the policy is not known), the errors at their fields, Submit exactly as
 * decided, the proof sent, each outcome (what stays, what is emptied, what is read again), the
 * snackbars, a locked section without its button, and no secret in a `toString`.
 */
class CredentialRulesTest {
    private fun sheet(
        kind: CredentialKind,
        factor: CredentialFactor = CredentialFactor.NONE,
        form: CredentialForm = CredentialForm(),
        check: PasswordCheck? = if (kind == CredentialKind.PASSWORD) passwordCheck() else null,
        code: CodeStep = CodeStep.NOT_SENT,
        profile: OwnProfile = credProfile(factor),
        typed: Set<CredentialField> = emptySet(),
    ) = CredentialState(kind = kind, visit = 1, profile = profile, factor = factor, form = form, check = check, code = code, typed = typed)

    @Test
    fun eachFactorHasItsPrompt() {
        // None: no prompt.
        assertFalse(CredentialRules.showsProof(CredentialFactor.NONE, CodeStep.SENT))
        assertFalse(CredentialRules.asksForCode(CredentialFactor.NONE))
        assertNull(CredentialRules.proofHelp(CredentialFactor.NONE, CodeStep.NOT_SENT, "alice"))
        // The current password: its field and its help line.
        assertTrue(CredentialRules.showsProof(CredentialFactor.PASSWORD, CodeStep.NOT_SENT))
        assertFalse(CredentialRules.asksForCode(CredentialFactor.PASSWORD))
        assertEquals("account.current_password", CredentialRules.proofLabel(CredentialFactor.PASSWORD).key)
        assertEquals("account.tfa_password_help", CredentialRules.proofHelp(CredentialFactor.PASSWORD, CodeStep.NOT_SENT, "alice")!!.key)
        // An authenticator code.
        assertTrue(CredentialRules.showsProof(CredentialFactor.TOTP, CodeStep.NOT_SENT))
        assertFalse(CredentialRules.asksForCode(CredentialFactor.TOTP))
        assertEquals("account.tfa_code", CredentialRules.proofLabel(CredentialFactor.TOTP).key)
        assertEquals("account.tfa_totp_help", CredentialRules.proofHelp(CredentialFactor.TOTP, CodeStep.NOT_SENT, "alice")!!.key)
        // An e-mailed code: "Send code" first, the field only once one was sent, then "Send a new code".
        assertTrue(CredentialRules.asksForCode(CredentialFactor.EMAIL))
        assertFalse(CredentialRules.showsProof(CredentialFactor.EMAIL, CodeStep.NOT_SENT))
        assertFalse(CredentialRules.showsProof(CredentialFactor.EMAIL, CodeStep.SENDING))
        assertTrue(CredentialRules.showsProof(CredentialFactor.EMAIL, CodeStep.SENT))
        assertEquals("mobile.profile.send_code", CredentialRules.codeButton(CodeStep.NOT_SENT).key)
        assertEquals("account.tfa_resend", CredentialRules.codeButton(CodeStep.SENT).key)
        assertEquals("mobile.profile.code_by_email", CredentialRules.proofHelp(CredentialFactor.EMAIL, CodeStep.NOT_SENT, "alice")!!.key)
        val sent = CredentialRules.proofHelp(CredentialFactor.EMAIL, CodeStep.SENT, "alice")!!
        assertEquals("account.tfa_email_help", sent.key)
        assertEquals("mobile.login.tfa_email_help_unknown", CredentialRules.proofHelp(CredentialFactor.EMAIL, CodeStep.SENT, null)!!.key)
        assertFalse(CredentialRules.showsProof(null, CodeStep.SENT))
    }

    @Test
    fun theProofIsTheTypedPasswordOrTheTrimmedCode() {
        assertNull(CredentialRules.proof(CredentialFactor.NONE, "x"))
        assertEquals(" pw ", CredentialRules.proof(CredentialFactor.PASSWORD, " pw "))
        assertEquals("123456", CredentialRules.proof(CredentialFactor.TOTP, " 123456 "))
        assertEquals("123456", CredentialRules.proof(CredentialFactor.EMAIL, "123456\n"))
    }

    @Test
    fun theRulesListComesFromTheCheckAndIsAbsentWhileThePolicyIsNotKnown() {
        val policy = PasswordPolicy(listOf(PasswordRule.MinLength(8u), PasswordRule.Uppercase, PasswordRule.Number))
        assertNull(CredentialRules.rules(null, passwordCheck()))
        assertNull(CredentialRules.rules(policy, null))
        assertNull(CredentialRules.rules(policy, passwordCheck(known = false)))
        val lines = CredentialRules.rules(policy, passwordCheck(unmet = listOf(PasswordRule.MinLength(8u), PasswordRule.Number)))!!
        assertEquals(listOf(false, true, false), lines.map { it.met })
        assertEquals(listOf("account.pw_min_length", "account.pw_uppercase", "account.pw_number"), lines.map { it.text.key })
        // A policy without rules: an empty list, not "the server will check".
        assertEquals(emptyList<RuleLine>(), CredentialRules.rules(PasswordPolicy(emptyList()), passwordCheck()))
        // Every rule's sentence, with its number.
        val all = listOf(
            PasswordRule.MinLength(8u) to "account.pw_min_length",
            PasswordRule.MaxLength(64u) to "account.pw_max_length",
            PasswordRule.MaxRepeating(3u) to "account.pw_max_repeating",
            PasswordRule.Lowercase to "account.pw_lowercase",
            PasswordRule.Uppercase to "account.pw_uppercase",
            PasswordRule.Number to "account.pw_number",
            PasswordRule.Special to "account.pw_special",
        )
        for ((rule, key) in all) assertEquals(key, CredentialRules.ruleText(rule).key)
        assertEquals("64", CredentialRules.ruleText(PasswordRule.MaxLength(64u)).args.single().let { (it.value as io.github.sokolcloud.rustket.ffi.TextValue.Count).value.toString() })
    }

    @Test
    fun theChecksErrorsShowAtTheirFields() {
        val p = CredentialKind.PASSWORD
        // Empty only once typed into; a mismatch only once the confirmation has text.
        assertNull(CredentialRules.checkError(sheet(p, check = passwordCheck(empty = true, mismatch = true)), CredentialField.NEW_PASSWORD))
        assertEquals(
            "account.err_required",
            CredentialRules.checkError(sheet(p, check = passwordCheck(empty = true), typed = setOf(CredentialField.NEW_PASSWORD)), CredentialField.NEW_PASSWORD)!!.key,
        )
        assertNull(CredentialRules.checkError(sheet(p, check = passwordCheck(mismatch = true), form = CredentialForm(newPassword = "a")), CredentialField.CONFIRM))
        assertEquals(
            "account.err_password_mismatch",
            CredentialRules.checkError(sheet(p, check = passwordCheck(mismatch = true), form = CredentialForm(newPassword = "a", confirm = "b")), CredentialField.CONFIRM)!!.key,
        )
        assertEquals("mobile.profile.password_too_long", CredentialRules.checkError(sheet(p, check = passwordCheck(tooLong = true)), CredentialField.NEW_PASSWORD)!!.key)
        // An answer's error at a field comes first.
        val answered = sheet(p, check = passwordCheck(tooLong = true)).copy(fieldError = CredentialField.NEW_PASSWORD to text("mobile.refusal.password_rejected"))
        assertEquals("mobile.refusal.password_rejected", CredentialRules.error(answered, CredentialField.NEW_PASSWORD)!!.key)
        // An e-mail sheet has no password check.
        assertNull(CredentialRules.checkError(sheet(CredentialKind.EMAIL, check = passwordCheck(tooLong = true)), CredentialField.NEW_PASSWORD))
    }

    @Test
    fun submitTakesATapExactlyAsDecided() {
        val p = CredentialKind.PASSWORD
        val e = CredentialKind.EMAIL
        val pw = CredentialForm(newPassword = "Secret-1", confirm = "Secret-1")
        // A password without a factor: the check decides.
        assertTrue(CredentialRules.canSubmit(sheet(p, form = pw), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw), takes = false))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw).copy(sending = true), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw).copy(loading = true), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, check = null), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, check = passwordCheck(unmet = listOf(PasswordRule.Number))), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, check = passwordCheck(mismatch = true)), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, check = passwordCheck(empty = true)), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, check = passwordCheck(tooLong = true)), takes = true))
        // Not known: the server checks; nothing else of the app's own.
        assertTrue(CredentialRules.canSubmit(sheet(p, form = CredentialForm(newPassword = "a", confirm = "a"), check = passwordCheck(known = false)), takes = true))
        // A factor: its proof is needed.
        assertFalse(CredentialRules.canSubmit(sheet(p, CredentialFactor.PASSWORD, form = pw), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(p, CredentialFactor.PASSWORD, form = pw.copy(proof = " ")), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, CredentialFactor.TOTP, form = pw.copy(proof = "  ")), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(p, CredentialFactor.TOTP, form = pw.copy(proof = "123456")), takes = true))
        // An e-mailed code only once one was sent.
        assertFalse(CredentialRules.canSubmit(sheet(p, CredentialFactor.EMAIL, form = pw.copy(proof = "123456")), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(p, CredentialFactor.EMAIL, form = pw.copy(proof = "123456"), code = CodeStep.SENT), takes = true))
        // Not before the profile and its factor are known; not when locked.
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw).copy(profile = null), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw).copy(factor = null), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw, profile = credProfile(password = FieldState.LOCKED)), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(p, form = pw).copy(kind = null), takes = true))
        // An address: not empty, not the current one (compared trimmed).
        assertFalse(CredentialRules.canSubmit(sheet(e, form = CredentialForm(address = "  ")), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(e, form = CredentialForm(address = " alice@example.org ")), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(e, form = CredentialForm(address = "new@example.org")), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(e, form = CredentialForm(address = "new@example.org"), profile = credProfile(address = null)), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(e, form = CredentialForm(address = "new@example.org"), profile = credProfile(email = FieldState.LOCKED)), takes = true))
        assertFalse(CredentialRules.canSubmit(sheet(e, CredentialFactor.PASSWORD, form = CredentialForm(address = "new@example.org")), takes = true))
        assertTrue(CredentialRules.canSubmit(sheet(e, CredentialFactor.PASSWORD, form = CredentialForm(address = "new@example.org", proof = "pw")), takes = true))
    }

    @Test
    fun aLockedSectionShowsNoButtonButItsLine() {
        assertTrue(CredentialRules.offered(credProfile(), CredentialKind.PASSWORD))
        assertTrue(CredentialRules.offered(credProfile(), CredentialKind.EMAIL))
        assertFalse(CredentialRules.offered(credProfile(password = FieldState.LOCKED), CredentialKind.PASSWORD))
        assertTrue(CredentialRules.offered(credProfile(password = FieldState.LOCKED), CredentialKind.EMAIL))
        assertFalse(CredentialRules.offered(credProfile(email = FieldState.LOCKED), CredentialKind.EMAIL))
        assertEquals("account.password_locked", CredentialRules.lockedText(CredentialKind.PASSWORD).key)
        assertEquals("account.locked", CredentialRules.lockedText(CredentialKind.EMAIL).key)
        // The server switched it off, or the person has no password there: each its own sentence.
        val none = ownProfile(deletion = AccountDeletion(false, DeletionConfirm.USERNAME))
        assertEquals("account.password_locked", CredentialRules.lockedText(ownProfile(), CredentialKind.PASSWORD).key)
        assertEquals("mobile.profile.no_password", CredentialRules.lockedText(none, CredentialKind.PASSWORD).key)
        assertEquals("account.locked", CredentialRules.lockedText(none, CredentialKind.EMAIL).key)
        assertResolvable(text("mobile.profile.no_password"))
    }

    @Test
    fun eachOutcomeAsDecided() {
        val p = CredentialKind.PASSWORD
        val e = CredentialKind.EMAIL
        fun o(kind: CredentialKind, factor: CredentialFactor, x: Throwable) = CredentialRules.outcome(kind, factor, x)

        // A wrong proof: at the proof, emptied, nothing else.
        o(p, CredentialFactor.PASSWORD, FfiException.TwoFactorInvalid()).let {
            assertEquals(CredentialField.PROOF, it.field)
            assertEquals("mobile.profile.wrong_password", it.text.key)
            assertTrue(it.clearProof)
            assertFalse(it.newCode || it.reread || it.unsure || it.policyAgain)
        }
        assertEquals("account.tfa_invalid", o(e, CredentialFactor.TOTP, FfiException.TwoFactorInvalid()).text.key)
        // Too many wrong codes: emptied; an e-mailed code must be asked for again.
        o(p, CredentialFactor.EMAIL, FfiException.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED)).let {
            assertEquals(CredentialField.PROOF, it.field)
            assertEquals("mobile.error.two_factor_attempts", it.text.key)
            assertTrue(it.clearProof && it.newCode)
        }
        o(p, CredentialFactor.TOTP, FfiException.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED)).let {
            assertEquals("mobile.profile.too_many_attempts", it.text.key)
            assertTrue(it.clearProof)
            assertFalse(it.newCode)
        }
        // Another factor now: read again, prompt emptied, "Confirm the change again."
        o(p, CredentialFactor.PASSWORD, FfiException.Refused(Refusal.SECOND_FACTOR_REQUIRED)).let {
            assertNull(it.field)
            assertEquals("mobile.refusal.second_factor_required", it.text.key)
            assertTrue(it.reread && it.clearProof && it.newCode)
            assertFalse(it.unsure)
        }
        // The password refused: at the new password, the policy read again.
        o(p, CredentialFactor.NONE, FfiException.Refused(Refusal.PASSWORD_REJECTED)).let {
            assertEquals(CredentialField.NEW_PASSWORD, it.field)
            assertEquals("mobile.refusal.password_rejected", it.text.key)
            assertTrue(it.policyAgain)
            assertFalse(it.clearProof)
        }
        assertEquals("account.password_locked", o(p, CredentialFactor.NONE, FfiException.Refused(Refusal.NOT_ALLOWED)).text.key)
        assertEquals("account.locked", o(e, CredentialFactor.NONE, FfiException.Refused(Refusal.NOT_ALLOWED)).text.key)
        o(e, CredentialFactor.NONE, FfiException.Refused(Refusal.OTHER)).let {
            assertEquals(CredentialField.ADDRESS, it.field)
            assertEquals("mobile.profile.email_refused", it.text.key)
        }
        // A wait, not a failure.
        o(p, CredentialFactor.NONE, FfiException.RateLimited(42_100u)).let {
            assertNull(it.field)
            assertEquals("account.err_rate_limited", it.text.key)
            assertFalse(it.unsure || it.clearProof)
        }
        assertEquals("account.err_rate_limited_soon", o(p, CredentialFactor.NONE, FfiException.RateLimited(null)).text.key)
        o(e, CredentialFactor.NONE, FfiException.InvalidArgument("x")).let {
            assertEquals(CredentialField.ADDRESS, it.field)
            assertEquals("account.err_email", it.text.key)
        }
        assertEquals(CredentialField.NEW_PASSWORD, o(p, CredentialFactor.NONE, FfiException.InvalidArgument("x")).field)
        assertEquals("mobile.admin.not_connected", o(p, CredentialFactor.NONE, FfiException.NotConnected()).text.key)
        // The proof over the facade's limit: at its own field, not at the new password.
        CredentialRules.outcome(p, CredentialFactor.PASSWORD, FfiException.InvalidArgument("x"), proofTooLong = true).let {
            assertEquals(CredentialField.PROOF, it.field)
            assertEquals("mobile.profile.password_too_long", it.text.key)
        }
        // The account's end while a change ran: it may have been applied.
        o(e, CredentialFactor.NONE, FfiException.AccountStopped()).let {
            assertEquals("mobile.error.account_stopped", it.text.key)
            assertTrue(it.unsure)
        }
        o(p, CredentialFactor.NONE, FfiException.NotSignedIn()).let {
            assertEquals("mobile.error.not_signed_in", it.text.key)
            // A change sent before the sign-out may have been applied.
            assertTrue(it.unsure)
            assertEquals("mobile.profile.password_maybe", CredentialRules.maybeLine(p, it)!!.key)
        }
        // Not known: the form stays (nothing emptied), the "may have been changed" line.
        for (x in listOf(FfiException.Network("x"), FfiException.Timeout(), FfiException.Server("x"), FfiException.Internal("x"), IllegalStateException())) {
            o(p, CredentialFactor.PASSWORD, x).let {
                assertTrue(it.unsure)
                assertNull(it.field)
                assertFalse(it.clearProof || it.newCode || it.reread || it.policyAgain)
                assertEquals("mobile.profile.password_maybe", it.text.key)
                assertNull(CredentialRules.maybeLine(p, it))
            }
            assertEquals("mobile.profile.email_maybe", o(e, CredentialFactor.NONE, x).text.key)
        }
    }

    @Test
    fun theSnackbarsSayWhatChangedOrWhyNot() {
        assertEquals("mobile.profile.password_changed", CredentialRules.done(CredentialKind.PASSWORD, "").key)
        val mail = CredentialRules.done(CredentialKind.EMAIL, "new@example.org")
        assertEquals("mobile.profile.email_changed", mail.key)
        val refused = CredentialRules.outcome(CredentialKind.PASSWORD, CredentialFactor.PASSWORD, FfiException.TwoFactorInvalid())
        assertEquals("mobile.profile.password_failed_why", CredentialRules.notice(CredentialKind.PASSWORD, refused).key)
        val email = CredentialRules.outcome(CredentialKind.EMAIL, CredentialFactor.NONE, FfiException.Refused(Refusal.OTHER))
        assertEquals("mobile.profile.email_failed_why", CredentialRules.notice(CredentialKind.EMAIL, email).key)
        val unknown = CredentialRules.outcome(CredentialKind.EMAIL, CredentialFactor.NONE, FfiException.Timeout())
        assertEquals("mobile.profile.email_maybe", CredentialRules.notice(CredentialKind.EMAIL, unknown).key)
        // A code request: a wait in seconds, rounded up.
        val wait = CredentialRules.codeError(FfiException.RateLimited(1_001u))
        assertEquals("account.tfa_rate_limited", wait.key)
        assertEquals(2L, (wait.args.single().value as io.github.sokolcloud.rustket.ffi.TextValue.Count).value)
        assertEquals("account.tfa_rate_limited_soon", CredentialRules.codeError(FfiException.RateLimited(null)).key)
        assertEquals("mobile.admin.not_connected", CredentialRules.codeError(FfiException.NotConnected()).key)
        assertEquals("errors.network", CredentialRules.codeError(FfiException.Network("x")).key)
    }

    @Test
    fun noSecretInAToString() {
        val marks = listOf("NEWPW-MARK", "CONFIRM-MARK", "ADDRESS-MARK", "PROOF-MARK")
        val form = CredentialForm(marks[0], marks[1], marks[2], marks[3])
        val s = CredentialState(
            kind = CredentialKind.PASSWORD,
            profile = credProfile(address = "OLD-ADDRESS-MARK"),
            factor = CredentialFactor.PASSWORD,
            form = form,
            fieldError = CredentialField.PROOF to text("account.tfa_invalid"),
            said = CredentialRules.done(CredentialKind.EMAIL, marks[2]),
        )
        for (t in listOf(form.toString(), s.toString())) {
            for (m in marks + "OLD-ADDRESS-MARK") assertFalse("a secret in a toString", t.contains(m))
        }
    }

    /**
     * The sheet's composables keep what is typed only in remembered (never saved) state, and the
     * sheet is a secure window: a guard over its source, since no JVM test draws it.
     */
    @Test
    fun theSheetSavesNothingAndIsASecureWindow() {
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/ui/CredentialSheet.kt"
        val file = listOf(java.io.File(path), java.io.File("app/$path")).firstOrNull { it.isFile } ?: error("$path not found")
        val source = file.readText()
        // The proof field's line where the field is not drawn: under the code's button.
        val drawn = SourceGuard.stripComments(source)
        val step = drawn.indexOf("if (CredentialRules.asksForCode(factor)) {")
        assertTrue(step >= 0)
        val line = drawn.indexOf("CredentialRules.codeStepError(s)?.let { ErrorLine(tr(it)) }")
        // One place, before the new password's fields for a mailed code, else after the form.
        assertTrue(drawn.indexOf("if (codeFirst) Proof(") in 0 until drawn.indexOf("Input(model, s, CredentialField.NEW_PASSWORD"))
        assertTrue(drawn.indexOf("if (!codeFirst) Proof(") > drawn.indexOf("CredentialKind.ENCRYPTION_RESET -> Text("))
        assertTrue(line > step && line < drawn.indexOf("if (CredentialRules.showsProof(factor, s.code)) {"))
        val banned = listOf(
            "rememberTextFieldState", "SavedStateHandle", "Log.", "Clipboard", "SaveableStateHolder",
            "SaveableStateRegistry", "registerProvider", "println(", "Timber",
        )
        for (saved in banned) {
            assertFalse("$saved in the credentials sheet", source.contains(saved))
        }
        // A saved value, or a saver, only under a name of this short list (none of them a secret).
        val allowed = setOf<String>()
        val saved = Regex("""val\s+(\w+)[^\n=]*=\s*rememberSaveable|(\w*Saver\w*)""").findAll(source)
            .map { m -> m.groupValues[1].ifEmpty { m.groupValues[2] } }
            .toList()
        val unknown = saved.filter { it !in allowed }
        assertTrue("a saved value or a saver outside the allowed names: $unknown", unknown.isEmpty())
        // Any other use of rememberSaveable (not assigned to a named value) is refused as well.
        val uses = Regex("rememberSaveable").findAll(source).count()
        val named = Regex("""val\s+\w+[^\n=]*=\s*rememberSaveable""").findAll(source).count()
        assertEquals(named, uses)
        // Every remember-style call is one of these (a helper of another file that saves would need a new name here).
        // `rememberReaderStop`: a place on screen for a screen reader, without a text.
        val remembers = setOf("remember", "rememberScrollState", "rememberSheetState", "rememberReaderStop", "rememberUpdatedState", "rememberCoroutineScope")
        val code = source.replace(Regex("""/\*[\s\S]*?\*/"""), "").replace(Regex("""//[^\n]*"""), "")
        val called = Regex("""\b(remember\w*)\s*[({]""").findAll(code).map { it.groupValues[1] }.toSet()
        assertTrue("remember calls outside the allowed list: ${called - remembers}", (called - remembers).isEmpty())
        // The functions of the main source set that save, themselves or through another of them
        // (by simple name: a name shared with a function that saves counts as saving): the sheet
        // calls none of them.
        val (saving, target) = SourceGuard.savingFunctions(java.io.File(file.path.substringBefore("io${java.io.File.separator}github")))
        val calls = Regex("""\b(\w+)\s*[({]""").findAll(code).map { target(file, it.groupValues[1]) }.toSet()
        assertTrue("the sheet calls functions that save: ${calls intersect saving}", (calls intersect saving).isEmpty())
        assertTrue(source.contains("securePolicy = SecureFlagPolicy.SecureOn"))
    }


    @Test
    fun theProofsByteLimitIsExact() {
        assertFalse(CredentialRules.proofTooLong(null))
        assertFalse(CredentialRules.proofTooLong("a".repeat(1024)))
        assertTrue(CredentialRules.proofTooLong("a".repeat(1025)))
        // 512 two-byte characters are 1,024 bytes; one more byte is over.
        assertFalse(CredentialRules.proofTooLong("\u00e9".repeat(512)))
        assertTrue(CredentialRules.proofTooLong("\u00e9".repeat(512) + "a"))
    }

    @Test
    fun theButtonsReasonLine() {
        val shown = credProfile(CredentialFactor.TOTP)
        val sheet = CredentialState(kind = CredentialKind.PASSWORD, profile = shown, factor = CredentialFactor.TOTP)
        val screen = ProfileState(open = true, profile = shown)
        assertNull(CredentialRules.heldBack(sheet, screen))
        // The sheet's failed read.
        val failed = LocalizedText("mobile.error.not_signed_in", emptyList())
        assertEquals(failed, CredentialRules.heldBack(sheet.copy(readFailure = failed), screen))
        assertTrue(CredentialRules.retries(sheet.copy(readFailure = failed), screen))
        // The screen's profile gone: its failure (with "Retry"), not connected, or nothing while it reads.
        assertEquals(failed, CredentialRules.heldBack(sheet, screen.copy(profile = null, readFailure = failed)))
        assertTrue(CredentialRules.retries(sheet, screen.copy(profile = null, readFailure = failed)))
        assertEquals("mobile.invite.not_connected", CredentialRules.heldBack(sheet, screen.copy(profile = null))?.key)
        assertFalse(CredentialRules.retries(sheet, screen.copy(profile = null)))
        assertNull(CredentialRules.heldBack(sheet, screen.copy(profile = null, loading = true)))
        // Not able to send, the screen's or the sheet's copy.
        val offline = shown.copy(canSend = false)
        assertEquals("mobile.invite.not_connected", CredentialRules.heldBack(sheet, screen.copy(profile = offline))?.key)
        assertEquals("mobile.invite.not_connected", CredentialRules.heldBack(sheet.copy(profile = offline), screen)?.key)
        // The screen's other writes; the sheet's own change says itself.
        assertEquals("mobile.profile.saving", CredentialRules.heldBack(sheet, screen.copy(busy = ProfileWrite.SAVE))?.key)
        assertEquals("mobile.profile.avatar_saving", CredentialRules.heldBack(sheet, screen.copy(busy = ProfileWrite.AVATAR))?.key)
        assertEquals("mobile.profile.avatar_saving", CredentialRules.heldBack(sheet, screen.copy(busy = ProfileWrite.RESET))?.key)
        assertEquals("mobile.profile.changing_email", CredentialRules.heldBack(sheet, screen.copy(busy = ProfileWrite.EMAIL))?.key)
        assertNull(CredentialRules.heldBack(sheet.copy(sending = true), screen.copy(busy = ProfileWrite.PASSWORD)))
    }

    @Test
    fun aCodeIsAPlainFieldWithAOneTimeCodeHintAndOnlyPasswordsAreSecure() {
        val proof = CredentialField.PROOF
        assertEquals(InputKind.NEW_PASSWORD, CredentialRules.input(CredentialField.NEW_PASSWORD, CredentialFactor.TOTP))
        assertEquals(InputKind.NEW_PASSWORD, CredentialRules.input(CredentialField.CONFIRM, null))
        assertEquals(InputKind.ADDRESS, CredentialRules.input(CredentialField.ADDRESS, CredentialFactor.EMAIL))
        assertEquals(InputKind.CURRENT_PASSWORD, CredentialRules.input(proof, CredentialFactor.PASSWORD))
        assertEquals(InputKind.EMAIL_CODE, CredentialRules.input(proof, CredentialFactor.EMAIL))
        assertEquals(InputKind.APP_CODE, CredentialRules.input(proof, CredentialFactor.TOTP))
        assertEquals(setOf(InputKind.NEW_PASSWORD, InputKind.CURRENT_PASSWORD), InputKind.entries.filter(CredentialRules::secure).toSet())
        // No password hint on a code or the address: a password manager never offers a password there.
        for (k in listOf(InputKind.APP_CODE, InputKind.EMAIL_CODE, InputKind.ADDRESS)) {
            assertFalse(k.name, CredentialRules.autofillHint(k).contains("assword"))
        }
        assertEquals("2faAppOTPCode", CredentialRules.autofillHint(InputKind.APP_CODE))
        assertEquals("emailOTPCode", CredentialRules.autofillHint(InputKind.EMAIL_CODE))
        assertEquals("newPassword", CredentialRules.autofillHint(InputKind.NEW_PASSWORD))
        assertEquals("password", CredentialRules.autofillHint(InputKind.CURRENT_PASSWORD))
        // The keyboards: the password keyboard for passwords; the login screen's for codes; e-mail for the address.
        assertEquals(Keys.PASSWORD, CredentialRules.keys(InputKind.NEW_PASSWORD))
        assertEquals(Keys.PASSWORD, CredentialRules.keys(InputKind.CURRENT_PASSWORD))
        assertEquals(Keys.NUMBER, CredentialRules.keys(InputKind.EMAIL_CODE))
        assertEquals(Keys.ASCII, CredentialRules.keys(InputKind.APP_CODE))
        assertEquals(Keys.EMAIL, CredentialRules.keys(InputKind.ADDRESS))
        // The bounds.
        assertEquals(1024, CredentialRules.maxLength(InputKind.NEW_PASSWORD))
        assertEquals(1024, CredentialRules.maxLength(InputKind.CURRENT_PASSWORD))
        assertEquals(64, CredentialRules.maxLength(InputKind.APP_CODE))
        assertEquals(64, CredentialRules.maxLength(InputKind.EMAIL_CODE))
        assertNull(CredentialRules.maxLength(InputKind.ADDRESS))
    }

    @Test
    fun theMailedCodeComesFirstAndTheLastFieldSaysDone() {
        val p = CredentialKind.PASSWORD
        val e = CredentialKind.EMAIL
        for (kind in CredentialKind.entries) for (factor in CredentialFactor.entries) {
            assertEquals(kind == p && factor == CredentialFactor.EMAIL, CredentialRules.codeFirst(kind, factor))
        }
        assertFalse(CredentialRules.codeFirst(p, null))
        assertEquals(CredentialField.CONFIRM, CredentialRules.lastField(p, CredentialFactor.EMAIL))
        assertEquals(CredentialField.CONFIRM, CredentialRules.lastField(p, CredentialFactor.NONE))
        assertEquals(CredentialField.PROOF, CredentialRules.lastField(p, CredentialFactor.PASSWORD))
        assertEquals(CredentialField.PROOF, CredentialRules.lastField(p, CredentialFactor.TOTP))
        assertEquals(CredentialField.ADDRESS, CredentialRules.lastField(e, CredentialFactor.NONE))
        assertEquals(CredentialField.PROOF, CredentialRules.lastField(e, CredentialFactor.EMAIL))
        assertEquals(CredentialField.PROOF, CredentialRules.lastField(CredentialKind.ENCRYPTION_RESET, CredentialFactor.TOTP))
    }

    @Test
    fun theOwnAddressTypedAgainSaysSo() {
        fun error(address: String, kind: CredentialKind = CredentialKind.EMAIL) =
            CredentialRules.error(sheet(kind, form = CredentialForm(address = address)), CredentialField.ADDRESS)
        assertEquals(text("mobile.profile.same_email"), error(" alice@example.org "))
        assertNull(error("bob@example.org"))
        assertNull(error(""))
        assertNull(error("alice@example.org", CredentialKind.PASSWORD))
        // An answer's own sentence wins.
        val said = sheet(CredentialKind.EMAIL, form = CredentialForm(address = "alice@example.org")).copy(fieldError = CredentialField.ADDRESS to text("app.error"))
        assertEquals(text("app.error"), CredentialRules.error(said, CredentialField.ADDRESS))
        assertNull(CredentialRules.error(sheet(CredentialKind.EMAIL, form = CredentialForm(address = "alice@example.org")), CredentialField.PROOF))
    }

    @Test
    fun anUnmetRuleIsSaidOnlyWhereItIsKnown() {
        val p = CredentialKind.PASSWORD
        val unmet = listOf(PasswordRule.Number)
        assertTrue(CredentialRules.saysUnmet(sheet(p, check = passwordCheck(unmet = unmet))))
        assertFalse(CredentialRules.saysUnmet(sheet(p, check = passwordCheck())))
        assertFalse(CredentialRules.saysUnmet(sheet(p, check = passwordCheck(unmet = unmet, empty = true))))
        assertFalse(CredentialRules.saysUnmet(sheet(p, check = passwordCheck(known = false, unmet = unmet))))
        assertFalse(CredentialRules.saysUnmet(sheet(p, check = passwordCheck(unmet = unmet)).copy(sending = true)))
        assertFalse(CredentialRules.saysUnmet(sheet(p, check = null)))
        assertFalse(CredentialRules.saysUnmet(sheet(CredentialKind.EMAIL, check = passwordCheck(unmet = unmet))))
    }
}
