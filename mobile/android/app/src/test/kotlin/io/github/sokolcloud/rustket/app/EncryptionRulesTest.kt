package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.EncryptedBody
import io.github.sokolcloud.rustket.ffi.EncryptedMark
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The encryption screens' rules: the banner per state and its "Later" and Retry, the account's
 * state in words, each placeholder reason and row mark, the composer's line per block, the room's
 * body per `body`, an unlock's outcomes, the copy's sensitive mark and line, the warnings' texts,
 * no secret in a `toString`, and the screens' source saving nothing and being secure windows.
 */
class EncryptionRulesTest {
    private val allStates = listOf(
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
    fun theBannerFollowsTheState() {
        for (e in listOf(Encryption.Off, Encryption.Loading, Encryption.Ready)) {
            assertNull("$e", EncryptionRules.banner(e, hidden = false, retryInFlight = false))
        }
        val enter = EncryptionRules.banner(Encryption.PassphraseNeeded(false), hidden = false, retryInFlight = false)!!
        assertEquals(EncryptionBannerKind.ENTER, enter.kind)
        // The desktop's "read and send": both are true.
        assertEquals(text("e2e.banner_enter_password"), enter.text)
        assertEquals(text("e2e.banner_enter_password_action"), enter.action)
        assertTrue(enter.later)
        assertEquals(EncryptionOpen.UNLOCK, EncryptionRules.opens(Encryption.PassphraseNeeded(true)))
        // "Later" hides it.
        assertNull(EncryptionRules.banner(Encryption.PassphraseNeeded(true), hidden = true, retryInFlight = false))
        // The passphrase to save is never hidden.
        val save = EncryptionRules.banner(Encryption.PassphraseToSave, hidden = true, retryInFlight = false)!!
        assertEquals(EncryptionBannerKind.SAVE, save.kind)
        assertEquals(text("e2e.banner_save_password"), save.text)
        assertEquals(text("e2e.banner_save_password_action"), save.action)
        assertFalse(save.later)
        assertEquals(EncryptionOpen.SAVE, EncryptionRules.opens(Encryption.PassphraseToSave))
        // Failed: why, and Retry, off only while one of ours runs.
        val failed = EncryptionRules.banner(Encryption.Failed(EncryptionFailure.STORAGE, false), hidden = false, retryInFlight = false)!!
        assertEquals(EncryptionBannerKind.FAILED, failed.kind)
        assertEquals(text("e2e.banner_error"), failed.text)
        assertEquals(text("e2e.err_secret"), failed.detail)
        assertEquals(text("e2e.retry"), failed.action)
        assertTrue(failed.actionEnabled)
        assertNull(EncryptionRules.opens(Encryption.Failed(EncryptionFailure.STORAGE, false)))
        assertTrue(EncryptionRules.banner(Encryption.Failed(EncryptionFailure.STORAGE, true), false, false)!!.actionEnabled)
        assertFalse(EncryptionRules.banner(Encryption.Failed(EncryptionFailure.STORAGE, false), false, true)!!.actionEnabled)
        val readOnly = EncryptionRules.banner(Encryption.ReadOnly, hidden = false, retryInFlight = false)!!
        assertEquals(text("e2e.banner_disabled_by_admin"), readOnly.text)
        assertNull(readOnly.action)
        for (e in allStates) {
            EncryptionRules.banner(e, false, false)?.let { b -> listOfNotNull(b.text, b.detail, b.action).forEach(::assertResolvable) }
        }
    }

    @Test
    fun eachFailureHasItsOwnFixedSentence() {
        val texts = EncryptionFailure.entries.map(EncryptionRules::failureText)
        assertEquals(texts.size, texts.toSet().size)
        texts.forEach(::assertResolvable)
    }

    @Test
    fun theAccountsStateInWords() {
        val words = allStates.filter { it != Encryption.PassphraseNeeded(true) }.map(EncryptionRules::stateText)
        assertEquals(words.size, words.toSet().size)
        words.forEach(::assertResolvable)
        assertEquals(text("e2e.account_state_locked"), EncryptionRules.stateText(Encryption.PassphraseNeeded(true)))
        assertEquals(text("e2e.account_state_ready"), EncryptionRules.stateText(Encryption.Ready))
        // Only the two states with a screen open one.
        assertEquals(listOf(EncryptionOpen.UNLOCK, EncryptionOpen.UNLOCK, EncryptionOpen.SAVE), allStates.mapNotNull(EncryptionRules::opens))
    }

    @Test
    fun eachReasonHasItsPlaceholder() {
        val expected = mapOf(
            EncryptedReason.LOCKED to "e2e.msg_locked",
            EncryptedReason.WAITING to "e2e.msg_waiting",
            EncryptedReason.NO_KEY to "e2e.msg_no_key",
            EncryptedReason.KEY_ERROR to "e2e.msg_key_error",
            EncryptedReason.UNSUPPORTED to "e2e.msg_unsupported",
            EncryptedReason.TOO_LARGE to "e2e.encrypted_message",
        )
        val all = EncryptionRules.hiddenWords(Encryption.PassphraseNeeded(false), RoomKeyState.WAITING_KEYS, explained = false)
        for (r in EncryptedReason.entries) {
            assertEquals("$r", text(expected.getValue(r)), EncryptionRules.placeholder(r, all))
            assertEquals(text(expected.getValue(r)), RowTexts.placeholder(MessageBody.Encrypted(r), all))
            assertResolvable(EncryptionRules.placeholder(r, all))
        }
        // Only a locked message, and only while the passphrase is needed, opens the sheet.
        for (r in EncryptedReason.entries) {
            for (e in allStates) {
                assertEquals(
                    "$r in $e",
                    r == EncryptedReason.LOCKED && e is Encryption.PassphraseNeeded,
                    EncryptionRules.placeholderOpens(MessageBody.Encrypted(r), e),
                )
            }
        }
        assertFalse(EncryptionRules.placeholderOpens(plain("x"), Encryption.PassphraseNeeded(false)))
        for (r in EncryptedReason.entries) assertEquals("$r", r == EncryptedReason.LOCKED, EncryptionRules.placeholderUnlocks(MessageBody.Encrypted(r)))
        assertFalse(EncryptionRules.placeholderUnlocks(plain("x")))
    }

    /** A locked row names the password only while the account asks for it, a waiting one its key only once the room's handshake ended. */
    @Test
    fun aHiddenRowSaysOnlyWhatIsTrue() {
        val short = text("e2e.encrypted_message")
        for (account in allStates) {
            for (key in RoomKeyState.entries + null) {
                val words = EncryptionRules.hiddenWords(account, key, explained = false)
                val at = "$account, $key"
                val password = account is Encryption.PassphraseNeeded
                assertEquals(at, if (password) text("e2e.msg_locked") else short, EncryptionRules.placeholder(EncryptedReason.LOCKED, words))
                val waits = key != RoomKeyState.ESTABLISHING
                assertEquals(at, if (waits) text("e2e.msg_waiting") else short, EncryptionRules.placeholder(EncryptedReason.WAITING, words))
                assertFalse(words.oneLine)
                // Where the body says why, neither; the other reasons keep their sentence in both.
                val explained = EncryptionRules.hiddenWords(account, key, explained = true)
                assertTrue(explained.oneLine)
                for (r in EncryptedReason.entries) {
                    if (r == EncryptedReason.LOCKED || r == EncryptedReason.WAITING) {
                        assertEquals("$r, $at", short, EncryptionRules.placeholder(r, explained))
                    } else {
                        assertEquals("$r, $at", EncryptionRules.placeholder(r, words), EncryptionRules.placeholder(r, explained))
                    }
                }
            }
        }
    }

    @Test
    fun onlyAMarkedRowCarriesTheLock() {
        val clear = message("a", 1)
        assertFalse(EncryptionRules.locked(clear))
        assertNull(EncryptionRules.note(clear))
        val decrypted = clear.copy(encrypted = EncryptedMark.DECRYPTED)
        assertTrue(EncryptionRules.locked(decrypted))
        assertNull(EncryptionRules.note(decrypted))
        val edited = clear.copy(encrypted = EncryptedMark.DECRYPTED_PLAINTEXT_EDITED)
        assertTrue(EncryptionRules.locked(edited))
        assertEquals(text("e2e.msg_plaintext_edit"), EncryptionRules.note(edited))
        // A placeholder is not a decrypted row.
        assertFalse(EncryptionRules.locked(message("b", 2, body = MessageBody.Encrypted(EncryptedReason.LOCKED))))
        listOf(EncryptionRules.lockLabel(RowLock.CLOSED), EncryptionRules.note(edited)!!).forEach(::assertResolvable)
    }

    @Test
    fun theComposersLinePerBlock() {
        val expected = mapOf(
            EncryptionBlock.SETTINGS_UNKNOWN to "e2e.composer_settings_unknown",
            EncryptionBlock.ROOM_UNKNOWN to "e2e.composer_room_unknown",
            EncryptionBlock.LOCKED to "e2e.composer_locked",
            EncryptionBlock.WAITING_KEYS to "e2e.composer_waiting",
            EncryptionBlock.UNAVAILABLE to "e2e.composer_unavailable",
            EncryptionBlock.KEYS_LOADING to "e2e.account_state_loading",
        )
        for (b in EncryptionBlock.entries) {
            assertEquals("$b", text(expected.getValue(b)), EncryptionRules.blockText(b))
            assertEquals(text(expected.getValue(b)), SendText.blocked(SendAvailability.EncryptionRequired(b)))
            assertResolvable(EncryptionRules.blockText(b))
            for (e in allStates) {
                val line = EncryptionRules.composer(b, e)
                // The field stays while the keys load.
                assertEquals("$b in $e", b == EncryptionBlock.KEYS_LOADING, line == null)
                if (line == null) continue
                val unlocks = b == EncryptionBlock.LOCKED && e is Encryption.PassphraseNeeded
                assertEquals("$b in $e", if (unlocks) EncryptionOpen.UNLOCK else null, line.opens)
                assertEquals(if (unlocks) text("e2e.banner_enter_password_action") else null, line.action)
            }
        }
        // A refused send says the header's block, or that encryption is not ready.
        assertEquals(text("e2e.composer_locked"), SendText.encryptionRequired(SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED)))
        assertEquals(text("e2e.composer_unavailable"), SendText.encryptionRequired(SendAvailability.Allowed))
        assertEquals(text("e2e.composer_unavailable"), SendText.encryptionRequired(null))
    }

    @Test
    fun theRoomsBodyPerBody() {
        assertNull(EncryptionRules.body(RoomEncryption(true, RoomKeyState.READY, null, SendEncryption.ENCRYPTED), "Room"))
        val enter = EncryptionRules.body(RoomEncryption(true, RoomKeyState.LOCKED, EncryptedBody.ENTER_PASSPHRASE, SendEncryption.OFF), "Room")!!
        assertEquals(text("e2e.body_encrypted_title", "room" to "Room"), enter.title)
        assertEquals(text("e2e.body_enter_password"), enter.text)
        assertEquals(EncryptionOpen.UNLOCK, enter.opens)
        val save = EncryptionRules.body(RoomEncryption(true, RoomKeyState.READY, EncryptedBody.SAVE_PASSPHRASE, SendEncryption.ENCRYPTED), "Room")!!
        assertEquals(text("e2e.body_save_password"), save.text)
        assertEquals(EncryptionOpen.SAVE, save.opens)
        assertEquals(text("e2e.banner_save_password_action"), save.action)
        val waiting = EncryptionRules.body(RoomEncryption(true, RoomKeyState.WAITING_KEYS, EncryptedBody.WAITING_KEYS, SendEncryption.OFF), "Room")!!
        assertEquals(text("e2e.body_waiting_title"), waiting.title)
        assertEquals(text("e2e.body_waiting", "room" to "Room"), waiting.text)
        assertNull(waiting.opens)
        assertNull(waiting.action)
        for (b in listOf(enter, save, waiting)) listOfNotNull(b.title, b.text, b.action).forEach(::assertResolvable)
    }

    @Test
    fun anUnlocksOutcomes() {
        val wrong = EncryptionRules.unlockOutcome(FfiException.Refused(Refusal.ENCRYPTION_PASSPHRASE_WRONG))
        assertEquals(text("e2e.wrong_password"), wrong.said)
        assertTrue(wrong.clear)
        assertTrue(wrong.wrong)
        val notConnected = EncryptionRules.unlockOutcome(FfiException.NotConnected())
        assertEquals(text("mobile.admin.not_connected"), notConnected.said)
        assertFalse(notConnected.clear)
        val signedOut = EncryptionRules.unlockOutcome(FfiException.NotSignedIn())
        assertEquals(text("mobile.error.not_signed_in"), signedOut.said)
        assertFalse(signedOut.clear)
        val notWaiting = EncryptionRules.unlockOutcome(FfiException.Refused(Refusal.ENCRYPTION_NOT_WAITING))
        assertEquals(text("e2e.unlock_failed"), notWaiting.said)
        assertEquals(text("e2e.err_not_ready"), notWaiting.detail)
        assertFalse(notWaiting.clear)
        // A fixed text of the core is never shown.
        val server = EncryptionRules.unlockOutcome(FfiException.Server("SERVER-REASON"))
        assertEquals(text("mobile.error.server_generic"), server.detail)
        assertEquals(text("mobile.error.internal"), EncryptionRules.unlockOutcome(IllegalStateException("x")).detail)
        for (o in listOf(wrong, notConnected, signedOut, notWaiting, server)) listOfNotNull(o.said, o.detail).forEach(::assertResolvable)
    }

    @Test
    fun theCopyIsSensitiveAndSaidOnlyWhereTheSystemSaysNothing() {
        assertEquals(mapOf("android.content.extra.IS_SENSITIVE" to true), EncryptionRules.clipExtras())
        assertEquals(text("e2e.copied"), EncryptionRules.copied(32))
        assertNull(EncryptionRules.copied(33))
        assertResolvable(text("e2e.copied"))
    }

    @Test
    fun aDecryptedRowsCopyIsSensitive() {
        val clear = message("a", 1)
        assertEquals(emptyMap<String, Boolean>(), EncryptionRules.copyExtras(clear))
        for (m in EncryptedMark.entries) {
            assertEquals("$m", EncryptionRules.clipExtras(), EncryptionRules.copyExtras(clear.copy(encrypted = m)))
        }
    }

    @Test
    fun theSheetsAndTheScreensSmallTexts() {
        // Every combination: no line before a wrong passphrase; after one, the line names no other
        // app where the sheet offers the reset, and the web or desktop app where it does not.
        for (wrong in listOf(false, true)) {
            for (offered in listOf(false, true)) {
                val expected = when {
                    !wrong -> null
                    offered -> text("mobile.e2e.lost_password_reset_hint")
                    else -> text("mobile.e2e.lost_password_hint")
                }
                assertEquals("$wrong $offered", expected, EncryptionRules.lostHint(UnlockState(open = true, wrong = wrong), offered))
            }
        }
        assertEquals(text("mobile.e2e.saved_confirm_body"), EncryptionRules.savedConfirmBody())
        // Only what is known to be in memory alone is said to go with the app.
        assertEquals(text("mobile.e2e.until_closed"), EncryptionRules.untilClosed(SecretsBackend.MEMORY))
        assertNull(EncryptionRules.untilClosed(SecretsBackend.PLATFORM))
        assertNull(EncryptionRules.untilClosed(null))
        assertEquals(text("mobile.profile.show_password"), EncryptionRules.toggleLabel(false))
        assertEquals(text("mobile.profile.hide_password"), EncryptionRules.toggleLabel(true))
        // Not one of Android's autofill hints for credentials.
        assertFalse(EncryptionRules.AUTOFILL_HINT.contains("assword", ignoreCase = true))
        assertFalse(EncryptionRules.AUTOFILL_HINT.contains("username", ignoreCase = true))
        listOf(
            EncryptionRules.lostHint(UnlockState(wrong = true), resetOffered = false)!!,
            EncryptionRules.lostHint(UnlockState(wrong = true), resetOffered = true)!!,
            EncryptionRules.savedConfirmBody(),
            EncryptionRules.toggleLabel(true),
        ).forEach(::assertResolvable)
    }

    @Test
    fun theWarningsTexts() {
        // The account's own generated passphrase can be shown: the desktop's texts and hint.
        assertEquals(text("e2e.sign_out_warning_body"), EncryptionRules.leaveBody(Leave.LOGOUT, showable = true))
        assertEquals(text("e2e.remove_warning_body"), EncryptionRules.leaveBody(Leave.REMOVE, showable = true))
        assertEquals(text("e2e.sign_out_warning_hint"), EncryptionRules.leaveHint(true))
        // It cannot: no claim the ask does not know, no hint that cannot be followed.
        assertEquals(text("mobile.e2e.sign_out_unsure"), EncryptionRules.leaveBody(Leave.LOGOUT, showable = false))
        assertEquals(text("mobile.e2e.remove_unsure"), EncryptionRules.leaveBody(Leave.REMOVE, showable = false))
        assertNull(EncryptionRules.leaveHint(false))
        // A signed-out account's removal says where it is and how to see it.
        assertEquals(text("mobile.e2e.remove_signed_out_body"), EncryptionRules.leaveBody(Leave.REMOVE, showable = false, signedOut = true))
        assertEquals(text("mobile.e2e.sign_out_unsure"), EncryptionRules.leaveBody(Leave.LOGOUT, showable = false, signedOut = true))
        assertEquals(text("e2e.sign_out_anyway"), EncryptionRules.leaveConfirm(Leave.LOGOUT))
        assertEquals(text("e2e.remove_anyway"), EncryptionRules.leaveConfirm(Leave.REMOVE))
        for (l in Leave.entries) {
            for (show in listOf(true, false)) for (out in listOf(true, false)) assertResolvable(EncryptionRules.leaveBody(l, show, out))
            assertResolvable(EncryptionRules.leaveConfirm(l))
        }
        listOf("e2e.sign_out_warning_title", "e2e.sign_out_warning_hint", "e2e.cancel", "e2e.later", "e2e.insecure_server", "e2e.account_title")
            .forEach { assertResolvable(text(it)) }
    }

    /** Before an account is left: the question names the kinds that are there and no other. */
    @Test
    fun theQuestionNamesWhatGoes() {
        val d = text("mobile.leave.drafts")
        val m = text("mobile.leave.messages")
        val f = text("mobile.leave.files")
        val two = { a: LocalizedText, b: LocalizedText -> text("mobile.leave.two", "first" to a, "second" to b) }
        val cases = mapOf(
            UnsentKinds(drafts = true, messages = false, files = false) to d,
            UnsentKinds(drafts = false, messages = true, files = false) to m,
            UnsentKinds(drafts = false, messages = false, files = true) to f,
            UnsentKinds(drafts = true, messages = true, files = false) to two(d, m),
            UnsentKinds(drafts = true, messages = false, files = true) to two(d, f),
            UnsentKinds(drafts = false, messages = true, files = true) to two(m, f),
            UnsentKinds.UNKNOWN to text("mobile.leave.three", "first" to d, "second" to m, "third" to f),
        )
        for ((kinds, what) in cases) {
            assertEquals(text("mobile.leave.unsent_title", "what" to what), kinds.title())
            assertEquals(text("mobile.leave.unsent", "what" to what), kinds.sentence())
            assertResolvable(kinds.title())
            assertResolvable(kinds.sentence())
        }
        assertFalse(UnsentKinds.NONE.any)
    }

    @Test
    fun noPassphraseInAToString() {
        val mark = "PASSPHRASE-MARK"
        val secret = Secret.of(mark)
        val unlock = UnlockState(open = true, typed = secret, said = text("e2e.wrong_password"))
        val save = SaveState(open = true, passphrase = secret)
        for (t in listOf(secret.toString(), unlock.toString(), save.toString(), unlock.copy().toString())) {
            assertFalse("a passphrase in $t", t.contains(mark))
        }
        assertEquals("Secret(empty)", Secret.EMPTY.toString())
        assertTrue(Secret.of("").isEmpty)
    }

    /**
     * The sheet and the save screen keep the passphrase only in remembered (never saved) state,
     * log nothing, are secure windows, and copy only at "Copy", marked sensitive: a guard over
     * their source, since no JVM test draws them.
     */
    @Test
    fun theScreensSaveNothingAndAreSecureWindows() {
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/ui/Encryption.kt"
        val file = listOf(java.io.File(path), java.io.File("app/$path")).firstOrNull { it.isFile } ?: error("$path not found")
        val source = file.readText()
        val code = SourceGuard.stripComments(source)
        for (banned in listOf("rememberSaveable", "rememberTextFieldState", "SavedStateHandle", "Log.", "println(", "Timber", "Saver")) {
            assertFalse("$banned in the encryption screens", code.contains(banned))
        }
        // `rememberReaderStop`: a place on screen for a screen reader, without a text; `rememberQuestionArming`: a time.
        val remembers = setOf("remember", "rememberScrollState", "rememberSheetState", "rememberReaderStop", "rememberCoroutineScope", "rememberQuestionArming")
        val called = Regex("""\b(remember\w*)\s*[({]""").findAll(code).map { it.groupValues[1] }.toSet()
        assertTrue("remember calls outside the allowed list: ${called - remembers}", (called - remembers).isEmpty())
        val (saving, target) = SourceGuard.savingFunctions(java.io.File(file.path.substringBefore("io${java.io.File.separator}github")))
        val calls = Regex("""\b(\w+)\s*[({]""").findAll(code).map { target(file, it.groupValues[1]) }.toSet()
        assertTrue("the screens call functions that save: ${calls intersect saving}", (calls intersect saving).isEmpty())
        // The passphrase sheet, the save screen and the change's sheet are secure windows.
        assertEquals(3, Regex("""securePolicy = SecureFlagPolicy\.SecureOn""").findAll(code).count())
        // One clipboard write, behind the model's copyText (the person's tap), with the sensitive extras.
        assertEquals(1, Regex("""setClipEntry""").findAll(code).count())
        assertTrue(code.contains("val text = model.copyText() ?: return@OutlinedButton"))
        assertTrue(code.contains("clipboard.setClipEntry(ClipEntry(clipOf(null, text, EncryptionRules.clipExtras())))"))
        assertTrue(code.contains("for ((k, v) in extras) putBoolean(k, v)"))
        // The block cannot be selected: a selection's own "Copy" would write an unmarked clip.
        assertFalse(code.contains("SelectionContainer"))
        // The field starts hidden, and offers nothing to autofill.
        assertTrue(code.contains("var shown by remember { mutableStateOf(false) }"))
        assertTrue(code.contains("textObfuscationMode = if (shown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped"))
        assertTrue(code.contains("val hint = ContentType(EncryptionRules.AUTOFILL_HINT)"))
        assertTrue(code.contains("modifier = Modifier.fillMaxWidth().then(if (stop != null) Modifier.readerStop(stop) else Modifier).semantics { contentType = hint; contentDataType = ContentDataType.None }.fieldError(error, answer = refused != null).secretText(state, hidden = !shown),"))
        // The rows: the placeholder's tap and the copy go through the rules.
        val ui = java.io.File(file.path.substringBefore("Encryption.kt"))
        val row = SourceGuard.stripComments(ui.resolve("MessageRow.kt").readText())
        assertTrue(row.contains("val unlock = onUnlock?.takeIf { EncryptionRules.placeholderUnlocks(body) }"))
        val room = SourceGuard.stripComments(ui.resolve("RoomScreen.kt").readText())
        assertTrue(room.contains("EncryptionRules.hiddenWords(encryption, snapshot?.header?.encryption?.key, explained = encryptedBody != null)"))
        assertTrue(room.contains("val onUnlock: (() -> Unit)? = if (EncryptionRules.canOpen(EncryptionOpen.UNLOCK, encryption)) {"))
        val actions = SourceGuard.stripComments(ui.resolve("MessageActions.kt").readText())
        assertTrue(actions.contains("clipboard.setClipEntry(ClipEntry(clipOf(\"message\", copied, EncryptionRules.copyExtras(open.row))))"))
    }
}
