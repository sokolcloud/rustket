package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.EncryptedBody
import io.github.sokolcloud.rustket.ffi.EncryptedMark
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The facade's end-to-end encryption calls of an account (docs/mobile.md, "End-to-end encryption"); tests answer them. */
interface EncryptionCalls {
    suspend fun unlock(passphrase: String)

    suspend fun passphrase(): String

    suspend fun saved()

    suspend fun retry()

    suspend fun pending(): Boolean

    companion object {
        fun of(account: Account): EncryptionCalls = object : EncryptionCalls {
            override suspend fun unlock(passphrase: String) = account.encryptionUnlock(passphrase)

            override suspend fun passphrase(): String = account.encryptionPassphrase()

            override suspend fun saved() = account.encryptionPassphraseSaved()

            override suspend fun retry() = account.encryptionRetry()

            override suspend fun pending(): Boolean = account.encryptionPendingPassphrase()
        }
    }
}

/**
 * A passphrase, typed or generated: its [toString] never says what it is, so that a state that
 * holds one can be written out (a log line, a test's failure) without it. Compared by identity.
 */
class Secret private constructor(val value: String) {
    val isEmpty: Boolean get() = value.isEmpty()

    override fun toString(): String = if (value.isEmpty()) "Secret(empty)" else "Secret(set)"

    companion object {
        val EMPTY = Secret("")

        fun of(value: String): Secret = if (value.isEmpty()) EMPTY else Secret(value)
    }
}

/** What an action of the encryption screens opens: the passphrase sheet or the save screen. */
enum class EncryptionOpen { UNLOCK, SAVE }

/** The banner's kinds, by the account's state: their look (a warning, a note, an error). */
enum class EncryptionBannerKind { ENTER, SAVE, FAILED, READ_ONLY }

/**
 * The line above the room list: [text] (with [detail] under it), the [action]'s label and
 * whether it takes a tap ([actionEnabled]), and whether "Later" hides it ([later]).
 */
data class EncryptionBanner(
    val kind: EncryptionBannerKind,
    val text: LocalizedText,
    val detail: LocalizedText? = null,
    val action: LocalizedText? = null,
    val actionEnabled: Boolean = true,
    val later: Boolean = false,
)

/** What an encrypted room shows in place of (or above) its messages: the desktop's body. */
data class EncryptedRoomBody(val title: LocalizedText, val text: LocalizedText, val action: LocalizedText?, val opens: EncryptionOpen?)

/** The composer's line of an encrypted room: the sentence, and the action's label and what it opens. */
data class EncryptionLine(val text: LocalizedText, val action: LocalizedText?, val opens: EncryptionOpen?)

/**
 * When the line over a held field stands ([EncryptionRules.held]): once the field was held and in sight for
 * [AFTER_MS]; keys that are there sooner bring no line.
 */
class HeldLine(private val wait: suspend (Long) -> Unit = { delay(it) }) {
    private val flow = MutableStateFlow(false)
    val shown: StateFlow<Boolean> = flow.asStateFlow()

    /** Runs while the field is held and in sight; the line goes when it ends. */
    suspend fun watch() {
        try {
            wait(AFTER_MS)
            flow.value = true
            awaitCancellation()
        } finally {
            flow.value = false
        }
    }

    companion object {
        const val AFTER_MS = 1_000L
    }
}

/** The composer's mark of what happens to what is typed: [encrypted] a lock described by [text], else [text] as a line. */
data class SendingMark(val text: LocalizedText, val encrypted: Boolean)

/** The lock beside a row's time: it came encrypted and was decrypted here, or it came unencrypted into an encrypted room. */
enum class RowLock { CLOSED, OPEN }

/**
 * The question before unencrypted text goes into a room that was encrypted, as it stands in the
 * composer's place: [text], [help] (how the room's key comes, when it is the key that is missing)
 * and one button.
 */
data class EncryptionQuestion(val why: UnencryptedReason, val text: LocalizedText, val help: LocalizedText?)

/**
 * The question's button takes a tap only once it was in sight for [ARM_MS]: a tap meant for what
 * stood there before is no yes. The time starts anew after something stood over it (a sheet, a
 * dialog, another app); the keyboard is not such a thing.
 */
class QuestionArming(private val clock: () -> Long) {
    private var since: Long? = null

    /** Whether the button's window has the user ([inSight]); false until first told. */
    fun seen(inSight: Boolean) {
        since = if (inSight) since ?: clock() else null
    }

    fun takesTap(): Boolean = since?.let { clock() - it >= ARM_MS } ?: false

    companion object {
        const val ARM_MS = 800L
    }
}

/** What the sheet says after an unlock that did not end with `Ok`, and whether the field is emptied. */
data class UnlockOutcome(val said: LocalizedText, val detail: LocalizedText?, val clear: Boolean, val wrong: Boolean)

/**
 * Which sentences are true of the messages that are not shown ([EncryptionRules.hiddenWords]): that the
 * [password] opens them, that they are [waiting] for the room's key; [oneLine]: whatever is said has one line.
 */
data class HiddenWords(val password: Boolean, val waiting: Boolean, val oneLine: Boolean)

object EncryptionRules {
    /** Whether a gesture may close the passphrase sheet [s] ([SheetRules.closesByGesture]). */
    fun closesByGesture(s: UnlockState): Boolean = SheetRules.closesByGesture(s.busy, listOf(s.typed.value))

    /** The most UTF-16 code units the passphrase field takes. */
    const val MAX_PASSPHRASE = 1024

    /** How long the asks before a sign-out or a removal may take ([LeaveGuard]): longer counts as a failed ask (as true). */
    const val PENDING_ASK_MS = 5_000L

    /**
     * The passphrase field's autofill hint, over the secure field's own "password": not one of
     * Android's `AUTOFILL_HINT_*` names. The hint alone does not keep a password manager away (the
     * field is still a password input to it): the field also declares no autofill value
     * (`ContentDataType.None` in `ui/Encryption.kt`), so that no fill or save session starts for it.
     */
    const val AUTOFILL_HINT = "off"

    /** How long "I saved my password" holds the save screen (Back and "Later") while its call runs. */
    const val SAVE_HOLD_MS = 10_000L

    /** The clipboard's extra that keeps the system's preview from showing the passphrase (`ClipDescription.EXTRA_IS_SENSITIVE`). */
    const val SENSITIVE_EXTRA = InviteLinkRules.SENSITIVE_EXTRA

    /**
     * The banner for [e]: the desktop's line per state. [hidden]: "Later" was tapped while the
     * passphrase is needed. [retryInFlight]: a retry of ours has not answered (Retry is off then,
     * and while the facade retries by itself).
     */
    fun banner(e: Encryption, hidden: Boolean, retryInFlight: Boolean): EncryptionBanner? = when (e) {
        is Encryption.PassphraseNeeded -> if (hidden) {
            null
        } else {
            EncryptionBanner(
                EncryptionBannerKind.ENTER,
                text("e2e.banner_enter_password"),
                action = text("e2e.banner_enter_password_action"),
                later = true,
            )
        }
        // The passphrase exists nowhere else: never hidden.
        Encryption.PassphraseToSave -> EncryptionBanner(
            EncryptionBannerKind.SAVE,
            text("e2e.banner_save_password"),
            action = text("e2e.banner_save_password_action"),
        )
        is Encryption.Failed -> EncryptionBanner(
            EncryptionBannerKind.FAILED,
            text("e2e.banner_error"),
            detail = failureText(e.failure),
            action = text("e2e.retry"),
            actionEnabled = !retryInFlight,
        )
        Encryption.ReadOnly -> EncryptionBanner(EncryptionBannerKind.READ_ONLY, text("e2e.banner_disabled_by_admin"))
        Encryption.Off, Encryption.Loading, Encryption.Ready -> null
    }

    /** What the banner's action does in [e]; null for Retry and for no action. */
    fun opens(e: Encryption): EncryptionOpen? = when (e) {
        is Encryption.PassphraseNeeded -> EncryptionOpen.UNLOCK
        Encryption.PassphraseToSave -> EncryptionOpen.SAVE
        else -> null
    }

    /** Why the keys could not be loaded: one fixed sentence per kind (no text of the core). */
    fun failureText(f: EncryptionFailure): LocalizedText = when (f) {
        EncryptionFailure.NETWORK -> text("errors.network")
        EncryptionFailure.SERVER -> text("mobile.error.server_generic")
        EncryptionFailure.STORAGE -> text("e2e.err_secret")
        EncryptionFailure.KEYS_UNUSABLE -> text("e2e.err_crypto")
        EncryptionFailure.INTERNAL -> text("e2e.err_internal")
    }

    /** The account's state in words (the account screen's row). */
    fun stateText(e: Encryption): LocalizedText = when (e) {
        Encryption.Off -> text("e2e.account_state_off")
        Encryption.Loading -> text("e2e.account_state_loading")
        is Encryption.PassphraseNeeded -> text("e2e.account_state_locked")
        Encryption.PassphraseToSave -> text("mobile.e2e.state_to_save")
        Encryption.Ready -> text("e2e.account_state_ready")
        Encryption.ReadOnly -> text("mobile.e2e.state_read_only")
        is Encryption.Failed -> text("e2e.account_state_error")
    }

    /**
     * What may be said in place of messages that are not shown, in a room whose key is [key] (null: not
     * known), while the account's encryption is [account]. [explained]: the room's body above the rows
     * already says why (`RoomHeader.encryption.body`).
     */
    fun hiddenWords(account: Encryption, key: RoomKeyState?, explained: Boolean): HiddenWords = HiddenWords(
        password = !explained && account is Encryption.PassphraseNeeded,
        waiting = !explained && key != RoomKeyState.ESTABLISHING,
        oneLine = explained,
    )

    /**
     * The placeholder of an encrypted message that is not shown as text, by why. A locked or waiting
     * one is the short "Encrypted message" where [words] do not hold: the keys may only be loading, or
     * the room's body says it once for all rows.
     */
    fun placeholder(reason: EncryptedReason, words: HiddenWords): LocalizedText = when {
        reason == EncryptedReason.LOCKED && !words.password || reason == EncryptedReason.WAITING && !words.waiting -> text("e2e.encrypted_message")
        else -> fullPlaceholder(reason)
    }

    private fun fullPlaceholder(reason: EncryptedReason): LocalizedText = when (reason) {
        EncryptedReason.LOCKED -> text("e2e.msg_locked")
        EncryptedReason.WAITING -> text("e2e.msg_waiting")
        EncryptedReason.NO_KEY -> text("e2e.msg_no_key")
        EncryptedReason.KEY_ERROR -> text("e2e.msg_key_error")
        EncryptedReason.UNSUPPORTED -> text("e2e.msg_unsupported")
        // Nothing to decrypt: the plain "Encrypted message" (no sentence of the desktop says "too large").
        EncryptedReason.TOO_LARGE -> text("e2e.encrypted_message")
    }

    /** Whether a tap on [body] opens the passphrase sheet: a locked message while the passphrase is needed. */
    fun placeholderOpens(body: MessageBody, e: Encryption): Boolean = placeholderUnlocks(body) && canOpen(EncryptionOpen.UNLOCK, e)

    /** Whether [body] is a placeholder that the passphrase opens (a locked message): the row's half of [placeholderOpens]. */
    fun placeholderUnlocks(body: MessageBody): Boolean = body is MessageBody.Encrypted && body.reason == EncryptedReason.LOCKED

    /** Whether the row carries the closed lock: only what the facade marked decrypted. */
    fun locked(row: MessageRow): Boolean = row.encrypted != null

    /** The row's lock ([locked]: closed; `open_lock`: open), as the facade marked it; null without one. */
    fun lock(row: MessageRow): RowLock? = when {
        locked(row) -> RowLock.CLOSED
        row.openLock -> RowLock.OPEN
        else -> null
    }

    /** The lock's description. */
    fun lockLabel(lock: RowLock): LocalizedText = when (lock) {
        RowLock.CLOSED -> text("e2e.encrypted_message")
        RowLock.OPEN -> text("e2e.msg_not_encrypted")
    }

    /** The note under a decrypted row whose server copy also carried unencrypted content. */
    fun note(row: MessageRow): LocalizedText? =
        if (row.encrypted == EncryptedMark.DECRYPTED_PLAINTEXT_EDITED) text("e2e.msg_plaintext_edit") else null

    /** The composer's sentence per block. */
    fun blockText(block: EncryptionBlock): LocalizedText = when (block) {
        EncryptionBlock.SETTINGS_UNKNOWN -> text("e2e.composer_settings_unknown")
        EncryptionBlock.ROOM_UNKNOWN -> text("e2e.composer_room_unknown")
        EncryptionBlock.LOCKED -> text("e2e.composer_locked")
        EncryptionBlock.WAITING_KEYS -> text("e2e.composer_waiting")
        EncryptionBlock.UNAVAILABLE -> text("e2e.composer_unavailable")
        EncryptionBlock.KEYS_LOADING -> text("e2e.account_state_loading")
    }

    /**
     * The room's keys are being loaded ([send]: the header's), as after each return to the app: the
     * composer's field stays with what is typed, and nothing goes out until the header says something else.
     */
    fun held(send: SendAvailability?): Boolean =
        send is SendAvailability.EncryptionRequired && send.block == EncryptionBlock.KEYS_LOADING

    /** The composer shows the closed lock: what is sent by a tap now never goes out unencrypted (`only_encrypted`). */
    fun sealed(header: RoomHeader?): Boolean =
        header != null && (header.encryption.sending == SendEncryption.ENCRYPTED || held(header.send))

    /** The question open in a room whose header says [send]; null without one. */
    fun question(send: SendAvailability): EncryptionQuestion? {
        val ask = send as? SendAvailability.AskUnencrypted ?: return null
        val key = if (ask.keyLocked) "e2e.ask_key_password" else "e2e.ask_key_member"
        return EncryptionQuestion(ask.why, questionText(ask.why), text(key).takeIf { ask.why == UnencryptedReason.NO_KEY })
    }

    fun questionText(why: UnencryptedReason): LocalizedText = when (why) {
        UnencryptedReason.ROOM_OFF -> text("e2e.ask_room_off")
        UnencryptedReason.SERVER_OFF -> text("e2e.ask_server_off")
        UnencryptedReason.NO_KEY -> text("e2e.ask_no_key")
    }

    /** The empty field's words: that it is not encrypted, where the person agreed to that in [room]. */
    fun fieldHint(sending: SendEncryption, room: String, thread: Boolean): LocalizedText = when {
        !unencrypted(sending) -> text("room_composer.placeholder")
        thread -> text("room_composer.placeholder_thread_readable")
        else -> text("room_composer.placeholder_room_readable", "room" to room)
    }

    /** What is sent goes out unencrypted by the person's yes. */
    fun unencrypted(sending: SendEncryption): Boolean = when (sending) {
        SendEncryption.AGREED, SendEncryption.NOT_ENCRYPTED -> true
        SendEncryption.ENCRYPTED, SendEncryption.OFF -> false
    }

    /**
     * The composer's line for [block], null where the field stays ([held]): LOCKED opens the sheet while the
     * account's state asks for the passphrase.
     */
    fun composer(block: EncryptionBlock, e: Encryption): EncryptionLine? {
        if (block == EncryptionBlock.KEYS_LOADING) return null
        val unlock = block == EncryptionBlock.LOCKED && e is Encryption.PassphraseNeeded
        return EncryptionLine(
            blockText(block),
            if (unlock) text("e2e.banner_enter_password_action") else null,
            if (unlock) EncryptionOpen.UNLOCK else null,
        )
    }

    /**
     * What the composer says about what is typed, from `RoomEncryption.sending` alone (the facade
     * decides it): [SendEncryption.ENCRYPTED] a quiet lock described as such, but not over an
     * edit (an edit keeps its message's own form: a plain message stays plain, as on the
     * desktop); [SendEncryption.NOT_ENCRYPTED] the desktop's hint as a visible line, also over an
     * edit and before anything is typed; [SendEncryption.OFF] nothing, nor [SendEncryption.AGREED],
     * which the empty field says ([fieldHint]). A field that is [held] keeps the closed lock.
     */
    fun sendingMark(sending: SendEncryption, editing: Boolean, held: Boolean = false): SendingMark? = when {
        held || sending == SendEncryption.ENCRYPTED ->
            if (editing) null else SendingMark(text("mobile.e2e.composer_encrypted"), encrypted = true)
        sending == SendEncryption.NOT_ENCRYPTED -> SendingMark(text("e2e.composer_unencrypted"), encrypted = false)
        else -> null
    }

    /** The room's body for [enc] (null: the messages as usual); [room] is the room's name. */
    fun body(enc: RoomEncryption, room: String): EncryptedRoomBody? = when (enc.body) {
        null -> null
        EncryptedBody.ENTER_PASSPHRASE -> EncryptedRoomBody(
            text("e2e.body_encrypted_title", "room" to room),
            text("e2e.body_enter_password"),
            text("e2e.banner_enter_password_action"),
            EncryptionOpen.UNLOCK,
        )
        EncryptedBody.SAVE_PASSPHRASE -> EncryptedRoomBody(
            text("e2e.body_encrypted_title", "room" to room),
            text("e2e.body_save_password"),
            text("e2e.banner_save_password_action"),
            EncryptionOpen.SAVE,
        )
        EncryptedBody.WAITING_KEYS -> EncryptedRoomBody(
            text("e2e.body_waiting_title"),
            text("e2e.body_waiting", "room" to room),
            null,
            null,
        )
    }

    /** Whether [open] can open now: the sheet only while the passphrase is needed, the screen only while one waits to be saved. */
    fun canOpen(open: EncryptionOpen, e: Encryption): Boolean = when (open) {
        EncryptionOpen.UNLOCK -> e is Encryption.PassphraseNeeded
        EncryptionOpen.SAVE -> e == Encryption.PassphraseToSave
    }

    /** What the app says after a copy on Android [sdk]: from 13 on the system shows its own line. */
    fun copied(sdk: Int): LocalizedText? = ClipboardRules.confirmation(sdk, link = false)?.let { text("e2e.copied") }

    /** The clip's description extras of a copied passphrase: marked sensitive on every version. */
    fun clipExtras(): Map<String, Boolean> = mapOf(SENSITIVE_EXTRA to true)

    /** The clip's extras of a row's "Copy text": a decrypted row's text is marked sensitive as the passphrase is. */
    fun copyExtras(row: MessageRow): Map<String, Boolean> = if (locked(row)) clipExtras() else emptyMap()

    /**
     * The line under the sheet's "wrong password": the passphrase cannot be recovered, what can be
     * done. [resetOffered]: the sheet offers "Forgot your E2E password?" under it, so the line names
     * no other app; without it (the account's state does not take the reset now) the reset is done
     * in the web or desktop app.
     */
    fun lostHint(u: UnlockState, resetOffered: Boolean): LocalizedText? = when {
        !u.wrong -> null
        resetOffered -> text("mobile.e2e.lost_password_reset_hint")
        else -> text("mobile.e2e.lost_password_hint")
    }

    /** Over the generated password while the phone's secure storage cannot be used: it goes with the app. */
    fun untilClosed(secrets: SecretsBackend?): LocalizedText? =
        if (secrets == SecretsBackend.MEMORY) text("mobile.e2e.until_closed") else null

    /** The confirmation of "I saved my password": a question (the app shows the password again until then). */
    fun savedConfirmBody(): LocalizedText = text("mobile.e2e.saved_confirm_body")

    /** The show toggle's description by its state. */
    fun toggleLabel(shown: Boolean): LocalizedText = text(if (shown) "mobile.profile.hide_password" else "mobile.profile.show_password")

    /**
     * An unlock's failure: a wrong passphrase empties the field; a session that stopped under the
     * call (or was never there) keeps the value and says so; anything else is "could not be
     * unlocked" with the refusal's or error's own sentence, the value kept.
     */
    fun unlockOutcome(e: Throwable): UnlockOutcome {
        if (e is FfiException.Refused && e.refusal == Refusal.ENCRYPTION_PASSPHRASE_WRONG) {
            return UnlockOutcome(text("e2e.wrong_password"), null, clear = true, wrong = true)
        }
        return when ((e as? FfiException)?.let { ErrorText.info(it).kind }) {
            ErrorKind.NotConnected -> UnlockOutcome(text("mobile.admin.not_connected"), null, clear = false, wrong = false)
            ErrorKind.NotSignedIn -> UnlockOutcome(text("mobile.error.not_signed_in"), null, clear = false, wrong = false)
            else -> UnlockOutcome(text("e2e.unlock_failed"), detail(e), clear = false, wrong = false)
        }
    }

    /** The sentence of a failed encryption call: never a text of the core or the server. */
    fun detail(e: Throwable): LocalizedText {
        val info = (e as? FfiException)?.let { ErrorText.info(it) } ?: return text("mobile.error.internal")
        return when (val k = info.kind) {
            ErrorKind.NotConnected -> text("mobile.admin.not_connected")
            ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
            is ErrorKind.Refused -> ErrorText.refusal(k.refusal, null)
            else -> ErrorText.room(info)
        }
    }

    /**
     * The warning's body for [leave]: the desktop's while the account's own generated passphrase
     * waits ([showable]: the state is `PassphraseToSave`, so "Show password" can show it);
     * a signed-out account's removal says where the password is and how to see it ([signedOut]);
     * otherwise (a failed or slow ask, a passphrase kept for another user, an account not loaded
     * yet) a sentence that claims no more than the ask knows.
     */
    fun leaveBody(leave: Leave, showable: Boolean, signedOut: Boolean = false): LocalizedText = text(
        when {
            showable && leave == Leave.LOGOUT -> "e2e.sign_out_warning_body"
            showable -> "e2e.remove_warning_body"
            signedOut && leave == Leave.REMOVE -> "mobile.e2e.remove_signed_out_body"
            leave == Leave.LOGOUT -> "mobile.e2e.sign_out_unsure"
            else -> "mobile.e2e.remove_unsure"
        },
    )

    /** The warning's hint ("copy it … before you continue"): only where the password can be shown. */
    fun leaveHint(showable: Boolean): LocalizedText? = if (showable) text("e2e.sign_out_warning_hint") else null

    fun leaveConfirm(leave: Leave): LocalizedText =
        text(if (leave == Leave.LOGOUT) "e2e.sign_out_anyway" else "e2e.remove_anyway")
}

/**
 * The passphrase sheet: [open] and its [visit]; what was typed ([typed], only here, in memory);
 * [busy] while the unlock runs; what the last one said ([said], with [detail]); [wrong]: the last
 * answer was a wrong passphrase; [waiting]: the account's state is `Loading` (not known yet: the
 * sheet stays, its action off); [cleared]: what was typed went with a trip to the background (until
 * the next letter).
 */
data class UnlockState(
    val open: Boolean = false,
    val visit: Long = 0,
    val typed: Secret = Secret.EMPTY,
    val busy: Boolean = false,
    val said: LocalizedText? = null,
    val detail: LocalizedText? = null,
    val wrong: Boolean = false,
    val waiting: Boolean = false,
    val cleared: Boolean = false,
) {
    // Never the typed value.
    override fun toString(): String =
        "UnlockState(open=$open, visit=$visit, typed=$typed, busy=$busy, said=${said?.key}, detail=${detail?.key}, wrong=$wrong, waiting=$waiting, cleared=$cleared)"
}

/**
 * The save screen: [open] and its [visit]; the generated [passphrase] while it is shown (only
 * here, in memory; null while it is read, after a failed read and in the background); [loading]
 * the read and its [readFailure] (with [readDetail]); [confirming] the "I saved it" question;
 * [saving] the call, [holding] while it still holds the screen ([EncryptionRules.SAVE_HOLD_MS]);
 * what a failed save said ([said], with [detail]); [waiting]: the account's state is `Loading`
 * (not known yet: the screen stays, a progress in place of the passphrase).
 */
data class SaveState(
    val open: Boolean = false,
    val visit: Long = 0,
    val passphrase: Secret? = null,
    val loading: Boolean = false,
    val readFailure: LocalizedText? = null,
    val readDetail: LocalizedText? = null,
    val confirming: Boolean = false,
    val saving: Boolean = false,
    val holding: Boolean = false,
    val said: LocalizedText? = null,
    val detail: LocalizedText? = null,
    val waiting: Boolean = false,
) {
    // Never the passphrase.
    override fun toString(): String =
        "SaveState(open=$open, visit=$visit, passphrase=$passphrase, loading=$loading, readFailure=${readFailure?.key}, " +
            "readDetail=${readDetail?.key}, confirming=$confirming, saving=$saving, holding=$holding, said=${said?.key}, " +
            "detail=${detail?.key}, waiting=$waiting)"
}

/**
 * An account's end-to-end encryption screens (docs/mobile.md, "End-to-end encryption"), all
 * following the facade's state ([stateChanged]), never ahead of it. `Loading` (the keys not
 * known yet: a suspension, a session's restart) is no change of state: the banner's "Later" (a
 * flag in memory until the process ends or the state settles on anything but `PassphraseNeeded`)
 * holds through it, and an open sheet or save screen stays (its action off; the save screen's
 * passphrase dropped, the sheet's typed value dropped when the app goes to the background and
 * kept through a `Loading` in front) and closes by itself only when the state settles elsewhere. Retry: one at a time; the passphrase sheet (`encryption_unlock`, one call per tap, the value only here); the
 * save screen (`encryption_passphrase` asked when it opens and when the app comes back to the
 * front, `encryption_passphrase_saved` after the confirmation). Writes run on [actionScope] (the
 * app's): closing a screen does not stop them, their answer then says nothing. Reads run on
 * [scope] and are cancelled when their screen closes.
 *
 * A typed or generated passphrase lives only in [unlock] and [save], in memory: never saved,
 * logged or written out; dropped when its screen closes, when the state leaves the one it belongs
 * to and when the app goes to the background (the typed value is emptied, the generated one
 * dropped and asked again once the app is in front and the state is `PassphraseToSave` again). A
 * rotation keeps them (the model outlives the activity).
 */
class EncryptionModel(
    private val calls: EncryptionCalls,
    private val scope: CoroutineScope,
    private val actionScope: CoroutineScope,
    private val log: (String) -> Unit,
    private val holdMs: Long = EncryptionRules.SAVE_HOLD_MS,
    private val post: (LocalizedText) -> Unit = {},
) {
    private val lock = Any()
    private var visits = 0L
    private var holdJob: Job? = null
    private var state: Encryption = Encryption.Off

    // The last state other than `Loading`.
    private var settled: Encryption = Encryption.Off
    private var front = true
    private var readJob: Job? = null
    private val hiddenFlow = MutableStateFlow(false)
    private val retryFlow = MutableStateFlow(false)
    private val unlockFlow = MutableStateFlow(UnlockState())
    private val saveFlow = MutableStateFlow(SaveState())

    /** "Later" was tapped on the banner (or the sheet) while the passphrase is needed. */
    val bannerHidden: StateFlow<Boolean> = hiddenFlow.asStateFlow()

    /** A retry of ours is running. */
    val retrying: StateFlow<Boolean> = retryFlow.asStateFlow()
    val unlock: StateFlow<UnlockState> = unlockFlow.asStateFlow()
    val save: StateFlow<SaveState> = saveFlow.asStateFlow()

    /** How many states [stateChanged] took (a test's seam). */
    @Volatile internal var statesSeen = 0
        private set

    /** How many facade answers (unlock, read, save) were handled, dropped ones included (a test's seam): under the lock, so each to its end. */
    internal val answersSeen: Int get() = synchronized(lock) { seen }
    private var seen = 0

    /** A test's seam: runs first in [closeScreensUnless], before the lock (a test stalls the navigation's collector there). */
    @Volatile internal var deciding: (() -> Unit)? = null

    /** The account's state as the facade published it: screens that no longer belong to it close. */
    fun stateChanged(e: Encryption): Unit = synchronized(lock) {
        statesSeen++
        state = e
        val loading = e == Encryption.Loading
        val before = settled
        if (!loading) settled = e
        if (!loading && e !is Encryption.PassphraseNeeded) hiddenFlow.value = false
        val u = unlockFlow.value
        if (u.open) {
            when {
                loading -> if (!u.waiting) unlockFlow.value = u.copy(waiting = true)
                e !is Encryption.PassphraseNeeded -> unlockFlow.value = UnlockState(visit = u.visit)
                e.lastWrong && !(before is Encryption.PassphraseNeeded && before.lastWrong) && !u.busy && !u.wrong ->
                    // The state says the last passphrase was wrong (and the sheet has not said so yet).
                    unlockFlow.value = u.copy(typed = Secret.EMPTY, said = text("e2e.wrong_password"), detail = null, wrong = true, waiting = false)
                u.waiting -> unlockFlow.value = u.copy(waiting = false)
            }
        }
        val s = saveFlow.value
        if (s.open) {
            when {
                loading -> {
                    // Not known yet: the passphrase goes (it is asked again once the state says it waits).
                    readJob?.cancel()
                    saveFlow.value = s.copy(waiting = true, passphrase = null, loading = false, confirming = false, readFailure = null, readDetail = null)
                }
                e != Encryption.PassphraseToSave -> closeSaveLocked()
                s.waiting -> {
                    saveFlow.value = s.copy(waiting = false)
                    if (front) readLocked(s.visit)
                }
            }
        }
    }

    /** The banner's (or the sheet's) "Later": hidden until the state settles on anything but `PassphraseNeeded`, or the process ends. */
    fun later(): Unit = synchronized(lock) {
        if (state is Encryption.PassphraseNeeded || (state == Encryption.Loading && settled is Encryption.PassphraseNeeded)) hiddenFlow.value = true
        val u = unlockFlow.value
        if (u.open && !u.busy) unlockFlow.value = UnlockState(visit = u.visit)
    }

    /** The banner's Retry: one `encryption_retry` at a time, only in `Failed`; it goes before the facade's own next attempt. */
    fun retry() {
        synchronized(lock) {
            if (state !is Encryption.Failed || retryFlow.value) return
            retryFlow.value = true
        }
        actionScope.launch {
            try {
                calls.retry()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The banner shows how it ended (the state); only the class here.
                log("encryption retry failed: ${e.javaClass.simpleName}")
            } finally {
                retryFlow.value = false
            }
        }
    }

    /** Opens what [open] names, when the state has it; false otherwise. */
    fun open(open: EncryptionOpen): Boolean = when (open) {
        EncryptionOpen.UNLOCK -> openUnlock()
        EncryptionOpen.SAVE -> openSave()
    }

    // The passphrase sheet.

    fun openUnlock(): Boolean = synchronized(lock) {
        val s = state as? Encryption.PassphraseNeeded ?: return false
        if (unlockFlow.value.open) return true
        val wrong = s.lastWrong
        unlockFlow.value = UnlockState(
            open = true,
            visit = ++visits,
            said = if (wrong) text("e2e.wrong_password") else null,
            wrong = wrong,
        )
        true
    }

    /** Closes the sheet: what was typed goes; an unlock under way goes on and its answer says nothing. */
    fun closeUnlock(): Unit = synchronized(lock) {
        val u = unlockFlow.value
        if (u.open) unlockFlow.value = UnlockState(visit = u.visit)
    }

    /** The person typed [value]; false when the sheet does not take it now (closed, or the unlock runs). */
    fun type(value: String): Boolean = synchronized(lock) {
        val u = unlockFlow.value
        if (!u.open || u.busy) return false
        val fitted = ProfileRules.fit(u.typed.value, value, MAX)
        unlockFlow.value = u.copy(typed = Secret.of(fitted), cleared = false)
        true
    }

    /**
     * "Enable encryption" (or the keyboard's Done): one `encryption_unlock` per tap, never with an
     * empty field. Success is said in a notice, also when the sheet closed before the answer (the
     * state comes first, or the person left it).
     */
    fun submit() {
        val value: String
        val visit: Long
        synchronized(lock) {
            val u = unlockFlow.value
            if (!u.open || u.busy || u.typed.isEmpty || state !is Encryption.PassphraseNeeded) return
            value = u.typed.value
            visit = u.visit
            unlockFlow.value = u.copy(busy = true, said = null, detail = null, wrong = false)
        }
        actionScope.launch {
            val error = try {
                calls.unlock(value)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            if (error != null) log("encryption unlock failed: ${error.javaClass.simpleName}")
            synchronized(lock) {
                seen++
                val u = unlockFlow.value
                val here = u.open && u.visit == visit
                if (error == null) {
                    if (here) unlockFlow.value = UnlockState(visit = u.visit)
                } else if (here) {
                    val o = EncryptionRules.unlockOutcome(error)
                    unlockFlow.value = u.copy(
                        busy = false,
                        typed = if (o.clear) Secret.EMPTY else u.typed,
                        said = o.said,
                        detail = o.detail,
                        wrong = o.wrong,
                        // The answer emptied it anyway.
                        cleared = u.cleared && !o.clear,
                    )
                }
            }
            if (error == null) post(text("e2e.enabled_toast"))
        }
    }

    // The save screen.

    fun openSave(): Boolean = synchronized(lock) {
        if (state != Encryption.PassphraseToSave) return false
        if (saveFlow.value.open) return true
        val visit = ++visits
        saveFlow.value = SaveState(open = true, visit = visit)
        if (front) readLocked(visit)
        true
    }

    /**
     * "Later", Back: the screen closes and the passphrase goes; a save under way goes on (its
     * answer then says nothing: the state shows how it ended). Refused while a save still holds
     * the screen ([SaveState.holding]).
     */
    fun closeSave(): Unit = synchronized(lock) {
        if (saveFlow.value.holding) return
        closeSaveLocked()
    }

    /** "Retry" after the passphrase could not be read. */
    fun retryRead(): Unit = synchronized(lock) {
        val s = saveFlow.value
        if (!s.open || s.loading || s.passphrase != null || !front || state != Encryption.PassphraseToSave) return
        readLocked(s.visit)
    }

    /** The passphrase to copy, at the person's tap on "Copy": only while it is shown. */
    fun copyText(): String? = saveFlow.value.takeIf { it.open }?.passphrase?.value

    /** "I saved my password": asks first (the desktop's once-only warning). */
    fun askSaved(): Unit = synchronized(lock) {
        val s = saveFlow.value
        if (!s.open || s.passphrase == null || s.saving) return
        saveFlow.value = s.copy(confirming = true)
    }

    fun dismissSaved(): Unit = synchronized(lock) {
        val s = saveFlow.value
        if (s.confirming) saveFlow.value = s.copy(confirming = false)
    }

    /** The confirmation's yes (and "Retry" after a failed save): one `encryption_passphrase_saved` at a time. */
    fun confirmSaved() {
        val visit: Long
        synchronized(lock) {
            val s = saveFlow.value
            if (!s.open || s.saving || !(s.confirming || s.said != null)) return
            visit = s.visit
            saveFlow.value = s.copy(confirming = false, saving = true, holding = true, said = null, detail = null)
            holdJob?.cancel()
            holdJob = scope.launch {
                delay(holdMs)
                synchronized(lock) {
                    val now = saveFlow.value
                    if (now.open && now.visit == visit && now.holding) saveFlow.value = now.copy(holding = false)
                }
            }
        }
        actionScope.launch {
            val error = try {
                calls.saved()
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            if (error != null) log("encryption passphrase saved failed: ${error.javaClass.simpleName}")
            synchronized(lock) {
                seen++
                val s = saveFlow.value
                if (!s.open || s.visit != visit) return@launch
                holdJob?.cancel()
                saveFlow.value = if (error == null) {
                    readJob?.cancel()
                    SaveState(visit = s.visit)
                } else {
                    s.copy(saving = false, holding = false, said = text("e2e.save_failed"), detail = EncryptionRules.detail(error))
                }
            }
        }
    }

    // The app's moves.

    /** The app went to the background: the typed value is emptied, the generated passphrase dropped. */
    fun background(): Unit = synchronized(lock) {
        front = false
        val u = unlockFlow.value
        if (u.open && !u.typed.isEmpty) unlockFlow.value = u.copy(typed = Secret.EMPTY, cleared = true)
        val s = saveFlow.value
        if (s.open) {
            readJob?.cancel()
            saveFlow.value = s.copy(passphrase = null, loading = false, confirming = false)
        }
    }

    /** The app is in front again: an open save screen asks for the passphrase again, once the state says it waits. */
    fun foreground(): Unit = synchronized(lock) {
        front = true
        val s = saveFlow.value
        if (s.open && s.passphrase == null && !s.loading && state == Encryption.PassphraseToSave) readLocked(s.visit)
    }

    /** Closes the sheet and the screen (the account goes). */
    fun closeScreens(): Unit = synchronized(lock) { closeScreensLocked() }

    /**
     * Closes the sheet and the screen unless [shown] (the account is the one on screen), decided
     * under the model's lock against the navigation as it is then: a late pass of the navigation's
     * collector cannot close what was opened since.
     */
    fun closeScreensUnless(shown: () -> Boolean) {
        deciding?.invoke()
        synchronized(lock) {
            if (!shown()) closeScreensLocked()
            decided++
        }
    }

    /** How many decisions [closeScreensUnless] took (a test's seam). */
    @Volatile internal var decided = 0
        private set

    private fun closeScreensLocked() {
        val u = unlockFlow.value
        if (u.open) unlockFlow.value = UnlockState(visit = u.visit)
        closeSaveLocked()
    }

    private fun closeSaveLocked() {
        val s = saveFlow.value
        if (!s.open) return
        readJob?.cancel()
        holdJob?.cancel()
        saveFlow.value = SaveState(visit = s.visit)
    }

    /** Under [lock]: asks the facade for the passphrase of the screen's [visit]. */
    private fun readLocked(visit: Long) {
        readJob?.cancel()
        saveFlow.value = saveFlow.value.copy(loading = true, readFailure = null, readDetail = null)
        readJob = scope.launch {
            val answer = try {
                Result.success(calls.passphrase())
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            answer.exceptionOrNull()?.let { log("encryption passphrase read failed: ${it.javaClass.simpleName}") }
            synchronized(lock) {
                seen++
                val s = saveFlow.value
                // Closed, opened anew, in the background or no longer waiting since: the answer is dropped.
                if (!s.open || s.visit != visit || !front || s.waiting) return@launch
                saveFlow.value = answer.fold(
                    onSuccess = { s.copy(passphrase = Secret.of(it), loading = false) },
                    onFailure = { s.copy(loading = false, readFailure = text("mobile.e2e.show_failed"), readDetail = EncryptionRules.detail(it)) },
                )
            }
        }
    }

    override fun toString(): String = "EncryptionModel(${unlockFlow.value}, ${saveFlow.value})"

    private companion object {
        const val MAX = EncryptionRules.MAX_PASSPHRASE
    }
}

/** What the person leaves: sign out, or remove the server. */
enum class Leave { LOGOUT, REMOVE }

/**
 * The ask's steps: the facade is asked, the password's warning shows, the question about what was
 * typed shows (a sign-out without that warning), the removal's own confirmation shows.
 */
enum class LeaveStep { ASKING, WARNING, UNSENT, CONFIRM }

/** What goes with an account that is left: drafts, messages and files that did not go out. */
data class UnsentKinds(val drafts: Boolean, val messages: Boolean, val files: Boolean) {
    val any: Boolean get() = drafts || messages || files

    /** "drafts and unsent files": the kinds there are. */
    private fun what(): LocalizedText {
        val kinds = listOfNotNull(
            text("mobile.leave.drafts").takeIf { drafts },
            text("mobile.leave.messages").takeIf { messages },
            text("mobile.leave.files").takeIf { files },
        )
        return when (kinds.size) {
            3 -> text("mobile.leave.three", "first" to kinds[0], "second" to kinds[1], "third" to kinds[2])
            2 -> text("mobile.leave.two", "first" to kinds[0], "second" to kinds[1])
            else -> kinds.single()
        }
    }

    /** The question's title, and the sentence that they go; only while there are [any]. */
    fun title(): LocalizedText = text("mobile.leave.unsent_title", "what" to what())

    fun sentence(): LocalizedText = text("mobile.leave.unsent", "what" to what())

    companion object {
        val NONE = UnsentKinds(drafts = false, messages = false, files = false)

        /** Not known: each may be there. */
        val UNKNOWN = UnsentKinds(drafts = true, messages = true, files = true)
    }
}

/** [unsent]: what may go with it. */
data class LeaveAsk(val serverId: String, val leave: Leave, val step: LeaveStep, val id: Long, val unsent: UnsentKinds = UnsentKinds.NONE) {
    /** Whether the dialog of this step says that they go: one dialog of a removal, its confirmation. */
    val saysUnsent: Boolean
        get() = unsent.any && (step == LeaveStep.UNSENT || step == LeaveStep.CONFIRM || step == LeaveStep.WARNING && leave == Leave.LOGOUT)
}

/**
 * Before a sign-out or a server's removal: asks at once whether a generated passphrase still waits
 * to be saved ([pending], `encryption_pending_passphrase`) and whether anything typed or picked
 * would go ([unsent]); a failed or slow ask counts as a yes. The passphrase has its warning, which
 * says the other too before a sign-out; without it a sign-out asks about what was typed, or goes on
 * at once when there is nothing. The removal's own confirmation follows in any case and says it
 * there. One ask at a time; an answer for an ask that was cancelled or replaced is dropped, and so
 * is one for an account that is no longer the one on screen ([shown]).
 */
class LeaveGuard(
    private val scope: CoroutineScope,
    private val pending: suspend (String) -> Boolean,
    private val unsent: suspend (String) -> UnsentKinds,
    private val logout: (String) -> Unit,
    private val log: (String) -> Unit,
    private val askMs: Long = EncryptionRules.PENDING_ASK_MS,
    private val shown: (String) -> Boolean = { true },
) {
    private val lock = Any()
    private var ids = 0L
    private val flow = MutableStateFlow<LeaveAsk?>(null)

    val state: StateFlow<LeaveAsk?> = flow.asStateFlow()

    /** How many answers of the facade were handled, dropped ones included (a test's seam): under the lock, so each to its end. */
    internal val answersSeen: Int get() = synchronized(lock) { seen }
    private var seen = 0

    fun ask(serverId: String, leave: Leave) {
        val id: Long
        synchronized(lock) {
            if (flow.value != null) return
            id = ++ids
            flow.value = LeaveAsk(serverId, leave, LeaveStep.ASKING, id)
        }
        scope.launch {
            val (waits, typed) = coroutineScope {
                val waits = async { answer("encryption pending", true) { pending(serverId) } }
                val typed = async { answer("unsent", UnsentKinds.UNKNOWN) { unsent(serverId) } }
                waits.await() to typed.await()
            }
            val signOut = synchronized(lock) {
                seen++
                val s = flow.value
                if (s == null || s.id != id) return@launch
                if (!shown(serverId)) {
                    // Another account is on screen now: its warning would name the wrong one.
                    flow.value = null
                    return@launch
                }
                when {
                    waits -> {
                        flow.value = s.copy(step = LeaveStep.WARNING, unsent = typed)
                        false
                    }
                    leave == Leave.REMOVE -> {
                        flow.value = s.copy(step = LeaveStep.CONFIRM, unsent = typed)
                        false
                    }
                    typed.any -> {
                        flow.value = s.copy(step = LeaveStep.UNSENT, unsent = typed)
                        false
                    }
                    else -> {
                        flow.value = null
                        true
                    }
                }
            }
            if (signOut) logout(serverId)
        }
    }

    /** What [ask] answers within [askMs]; [unknown] after a failed or slow one. */
    private suspend fun <T : Any> answer(what: String, unknown: T, ask: suspend () -> T): T = try {
        withTimeoutOrNull(askMs) { ask() } ?: unknown.also { log("$what ask timed out") }
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        log("$what ask failed: ${e.javaClass.simpleName}")
        unknown
    }

    /** "Sign out anyway" / "Remove anyway" of either question: the sign-out goes on, the removal shows its confirmation. */
    fun goOn() {
        val s = synchronized(lock) {
            val s = flow.value ?: return
            if (s.step != LeaveStep.WARNING && s.step != LeaveStep.UNSENT) return
            flow.value = if (s.leave == Leave.LOGOUT) null else s.copy(step = LeaveStep.CONFIRM)
            s
        }
        if (s.leave == Leave.LOGOUT) logout(s.serverId)
    }

    /** The removal's confirmation answered yes: the server to remove, null when nothing waited for it. */
    fun confirmed(): String? = synchronized(lock) {
        val s = flow.value ?: return null
        if (s.step != LeaveStep.CONFIRM) return null
        flow.value = null
        s.serverId
    }

    /** Cancel (or the warning's "Show password"): nothing happens; an answer still coming is dropped. */
    fun cancel(): Unit = synchronized(lock) { flow.value = null }

    /** Cancels the ask, warning or confirmation unless its account is still [shown] (the navigation changed). */
    fun cancelUnless(shown: (String) -> Boolean): Unit = synchronized(lock) {
        val s = flow.value ?: return
        if (!shown(s.serverId)) flow.value = null
    }
}
