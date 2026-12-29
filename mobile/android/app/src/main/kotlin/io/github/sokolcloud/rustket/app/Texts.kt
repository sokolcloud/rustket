package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountInfo
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextArg
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt
import java.time.LocalDate
import java.time.ZoneId

/** A key of the generated strings with its arguments: text, a count or a nested text. */
fun text(key: String, vararg args: Pair<String, Any>): LocalizedText = LocalizedText(
    key,
    args.map { (name, value) ->
        TextArg(
            name,
            when (value) {
                is LocalizedText -> TextValue.Localized(value)
                is Long -> TextValue.Count(value)
                is Int -> TextValue.Count(value.toLong())
                else -> TextValue.Text(value.toString())
            },
        )
    },
)

/** What a failed write leaves behind: on a message (react, edit, delete, pin, star, follow, mark unread), on a member, a block, a report. */
object WriteRules {
    /**
     * Whether the write may have been carried out all the same (the facade's
     * `FfiError.may_have_happened`); an exception that is not the facade's says nothing about it.
     */
    fun mayHaveHappened(e: Throwable): Boolean = e !is FfiException || mayHaveHappened(ErrorText.info(e))

    /** The same of an error in a record (`BlockOutcome.failed`: `ErrorInfo.may_have_happened`). */
    fun mayHaveHappened(info: ErrorInfo): Boolean = when (info.kind) {
        ErrorKind.Internal, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Tls, ErrorKind.Server, ErrorKind.Cancelled,
        ErrorKind.AccountStopped,
        -> true
        ErrorKind.InvalidArgument, ErrorKind.Unsupported, ErrorKind.NotInitialized, ErrorKind.InvalidUrl,
        is ErrorKind.Certificate, ErrorKind.NotRocketChat, is ErrorKind.RateLimited, is ErrorKind.Unauthorized,
        ErrorKind.TwoFactorInvalid, ErrorKind.NoLoginInProgress, ErrorKind.NotSignedIn, ErrorKind.NotConnected,
        ErrorKind.UnknownServer, ErrorKind.UnknownRoom, is ErrorKind.ServerExists, ErrorKind.EncryptionRequired,
        is ErrorKind.MessageTooLong, ErrorKind.CleartextNotAllowed, is ErrorKind.Refused, is ErrorKind.Storage,
        -> false
    }

    /** [maybe], that the server did not confirm the write [e] ended, or [failed] when it was refused or never left. */
    fun said(e: Throwable, failed: LocalizedText, maybe: LocalizedText = text("mobile.action.maybe_done")): LocalizedText =
        if (mayHaveHappened(e)) maybe else failed
}

/** The sentence for each error of the facade ([of]; in a signed-in workspace [room]); never quotes user input. */
object ErrorText {
    /** The kind and reason of a thrown [FfiException], as `ErrorInfo` carries them in records. */
    fun info(e: FfiException): ErrorInfo = when (e) {
        is FfiException.Internal -> ErrorInfo(ErrorKind.Internal, e.reason)
        is FfiException.InvalidArgument -> ErrorInfo(ErrorKind.InvalidArgument, e.reason)
        is FfiException.Unsupported -> ErrorInfo(ErrorKind.Unsupported, e.reason)
        is FfiException.NotInitialized -> ErrorInfo(ErrorKind.NotInitialized, e.reason)
        is FfiException.InvalidUrl -> ErrorInfo(ErrorKind.InvalidUrl, e.reason)
        is FfiException.Network -> ErrorInfo(ErrorKind.Network, e.reason)
        is FfiException.Timeout -> ErrorInfo(ErrorKind.Timeout, null)
        is FfiException.Certificate -> ErrorInfo(ErrorKind.Certificate(e.host), null)
        is FfiException.Tls -> ErrorInfo(ErrorKind.Tls, e.reason)
        is FfiException.NotRocketChat -> ErrorInfo(ErrorKind.NotRocketChat, null)
        is FfiException.RateLimited -> ErrorInfo(ErrorKind.RateLimited(e.retryAfterMs), null)
        is FfiException.Unauthorized -> ErrorInfo(ErrorKind.Unauthorized(e.rejection), null)
        is FfiException.TwoFactorInvalid -> ErrorInfo(ErrorKind.TwoFactorInvalid, null)
        is FfiException.Server -> ErrorInfo(ErrorKind.Server, e.reason)
        is FfiException.NoLoginInProgress -> ErrorInfo(ErrorKind.NoLoginInProgress, null)
        is FfiException.NotSignedIn -> ErrorInfo(ErrorKind.NotSignedIn, null)
        is FfiException.NotConnected -> ErrorInfo(ErrorKind.NotConnected, null)
        is FfiException.UnknownServer -> ErrorInfo(ErrorKind.UnknownServer, null)
        is FfiException.UnknownRoom -> ErrorInfo(ErrorKind.UnknownRoom, null)
        is FfiException.ServerExists -> ErrorInfo(ErrorKind.ServerExists(e.serverId), null)
        is FfiException.EncryptionRequired -> ErrorInfo(ErrorKind.EncryptionRequired, null)
        is FfiException.MessageTooLong -> ErrorInfo(ErrorKind.MessageTooLong(e.max), null)
        is FfiException.Cancelled -> ErrorInfo(ErrorKind.Cancelled, null)
        is FfiException.AccountStopped -> ErrorInfo(ErrorKind.AccountStopped, null)
        is FfiException.CleartextNotAllowed -> ErrorInfo(ErrorKind.CleartextNotAllowed, e.reason)
        is FfiException.Refused -> ErrorInfo(ErrorKind.Refused(e.refusal), null)
        is FfiException.Storage -> ErrorInfo(ErrorKind.Storage(e.failure), null)
    }

    fun of(e: FfiException): LocalizedText = of(info(e))

    fun of(info: ErrorInfo): LocalizedText {
        val reason = info.reason?.takeIf { it.isNotBlank() }
        return when (val kind = info.kind) {
            ErrorKind.InvalidUrl ->
                if (reason != null) text("mobile.error.invalid_url_reason", "reason" to reason) else text("mobile.error.invalid_url")
            ErrorKind.Network -> text("errors.network")
            ErrorKind.Timeout -> text("errors.timeout")
            is ErrorKind.Certificate ->
                kind.host?.let { text("errors.certificate", "host" to it) } ?: text("mobile.error.certificate")
            ErrorKind.Tls -> if (reason != null) text("mobile.error.tls_reason", "reason" to reason) else text("mobile.error.tls")
            ErrorKind.NotRocketChat -> text("errors.not_rocketchat")
            is ErrorKind.ServerExists -> text("add_server.duplicate")
            is ErrorKind.RateLimited -> rateLimited(kind.retryAfterMs)
            is ErrorKind.Unauthorized -> when (kind.rejection) {
                AuthRejection.INVALID_CREDENTIALS -> text("errors.unauthorized")
                AuthRejection.LOGIN_BLOCKED -> text("errors.login_blocked")
                AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED -> text("mobile.error.two_factor_attempts")
                AuthRejection.SIGN_INS_REFUSED -> text("errors.sign_ins_refused")
                AuthRejection.OTHER -> text("mobile.error.unauthorized_other")
            }
            ErrorKind.TwoFactorInvalid -> text("errors.two_factor_invalid")
            ErrorKind.Server ->
                if (reason != null) text("mobile.error.server", "reason" to reason) else text("mobile.error.server_generic")
            ErrorKind.NoLoginInProgress -> text("mobile.error.no_login")
            ErrorKind.NotConnected -> text("mobile.error.not_connected")
            ErrorKind.NotInitialized -> text("mobile.error.not_initialized")
            ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
            ErrorKind.UnknownServer -> text("mobile.error.unknown_server")
            ErrorKind.AccountStopped -> text("mobile.error.account_stopped")
            ErrorKind.Cancelled -> text("mobile.error.cancelled")
            ErrorKind.CleartextNotAllowed -> text("mobile.add_server.https_only")
            is ErrorKind.Refused -> refusal(kind.refusal, null)
            is ErrorKind.Storage -> storage(kind.failure)
            // Not reachable from these screens, or the app's own mistake: no detail to give.
            ErrorKind.Internal, ErrorKind.InvalidArgument, ErrorKind.Unsupported, ErrorKind.UnknownRoom,
            ErrorKind.EncryptionRequired, is ErrorKind.MessageTooLong,
            -> text("mobile.error.internal")
        }
    }

    /**
     * [info] as why a message or a file was not sent (the facade's `ErrorInfo.unsent_text`): its row
     * stays when the server is back, so what passes is said of then; every other error as [of].
     */
    fun unsent(info: ErrorInfo): LocalizedText = passed(info) ?: of(info)

    /** The sentence of a failure that passes, as it was; null for any other. */
    fun passed(info: ErrorInfo): LocalizedText? = when (info.kind) {
        ErrorKind.Network -> text("errors.send_network")
        is ErrorKind.RateLimited -> text("errors.send_rate_limited")
        // The status in the facade's own fixed text.
        ErrorKind.Server -> info.reason?.let(UNAVAILABLE::find)?.let { text("errors.send_unavailable", "status" to it.groupValues[1]) }
        else -> null
    }

    private val UNAVAILABLE = Regex("""\(HTTP (5[0-9]{2})\)\z""")

    /**
     * [info] of an action in a signed-in workspace (a send, a page, "mark read"): a server error is
     * the plain sentence, since the facade's reason there is a fixed English text (an HTTP status);
     * `NotConnected` is about the connection, where [of] has the sign-in's sentence.
     */
    fun room(info: ErrorInfo): LocalizedText = when (info.kind) {
        ErrorKind.Server -> text("mobile.error.server_generic")
        ErrorKind.NotConnected -> text("mobile.invite.not_connected")
        else -> of(info)
    }

    fun room(e: FfiException): LocalizedText = room(info(e))

    /**
     * The sentence of a refusal: the facade passes no text of the server (it may repeat what the
     * user typed), each kind has its own. [send]: the open room's header, whose reason a
     * `RoomNotWritable` refusal gives when it has one.
     */
    fun refusal(refusal: Refusal, send: SendAvailability?): LocalizedText = when (refusal) {
        Refusal.NOT_ALLOWED -> text("admin.not_allowed")
        Refusal.MESSAGE_LOCKED -> text("mobile.refusal.message_locked")
        Refusal.ROOM_NOT_WRITABLE -> send?.let(SendText::blocked) ?: text("mobile.refusal.room_not_writable")
        Refusal.COMMAND_NOT_SENT -> text("mobile.refusal.command_not_sent")
        Refusal.MESSAGE_GONE -> text("mobile.refusal.message_gone")
        Refusal.NOT_SENT -> text("mobile.refusal.not_sent")
        Refusal.ENCRYPTED -> text("mobile.refusal.encrypted")
        Refusal.MAYBE_ENCRYPTED -> text("e2e.search_asks")
        Refusal.ENCRYPTION_UNKNOWN -> text("e2e.search_unknown")
        Refusal.UNKNOWN_EMOJI -> text("mobile.refusal.unknown_emoji")
        Refusal.THREADS_OFF -> text("mobile.refusal.threads_off")
        Refusal.FILE_TOO_LARGE -> text("mobile.refusal.file_too_large")
        Refusal.UPLOADS_OFF -> text("room_composer.upload.disabled")
        Refusal.FILE_EMPTY -> text("room_composer.upload.empty")
        Refusal.FILE_TYPE_NOT_ALLOWED -> text("mobile.refusal.file_type_not_allowed")
        Refusal.TOO_MANY_UPLOADS -> text("mobile.refusal.too_many_uploads")
        Refusal.NAME_TAKEN -> text("create_room.err_name_taken")
        Refusal.NAME_INVALID -> text("create_room.err_name_invalid")
        Refusal.WRONG_JOIN_CODE -> text("mobile.refusal.wrong_join_code")
        Refusal.UNKNOWN_USER -> text("mobile.refusal.unknown_user")
        Refusal.LAST_OWNER -> text("mobile.refusal.last_owner")
        Refusal.NOT_IN_ROOM -> text("mobile.refusal.not_in_room")
        Refusal.NO_CHANGE -> text("mobile.refusal.no_change")
        Refusal.UNKNOWN_COMMAND -> text("mobile.refusal.unknown_command")
        Refusal.APP_COMMAND -> text("mobile.refusal.app_command")
        Refusal.PASSWORD_REJECTED -> text("mobile.refusal.password_rejected")
        Refusal.SECOND_FACTOR_REQUIRED -> text("mobile.refusal.second_factor_required")
        Refusal.ENCRYPTION_NOT_WAITING -> text("e2e.err_not_ready")
        Refusal.ENCRYPTION_PASSPHRASE_WRONG -> text("e2e.wrong_password")
        Refusal.ENCRYPTED_TOO_LARGE -> text("room_composer.cannot_send_too_long")
        Refusal.EDIT_UNREADABLE -> text("e2e.edit_unreadable")
        Refusal.EDIT_UNAVAILABLE -> text("e2e.edit_unavailable")
        Refusal.EDIT_START_UNKNOWN -> text("mobile.refusal.edit_start_unknown")
        Refusal.CHANGED_MEANWHILE -> text("mobile.composer.edit_changed")
        Refusal.CATCHING_UP -> text("mobile.composer.edit_catching_up")
        Refusal.EDIT_PLAINTEXT_REFUSED -> text("e2e.edit_plaintext_refused")
        Refusal.ENCRYPTION_CHANGED -> text("mobile.refusal.encryption_changed")
        Refusal.ENCRYPTION_PASSPHRASE_WEAK -> text("mobile.refusal.encryption_passphrase_weak")
        Refusal.ENCRYPTION_ROOM_NO_KEY -> text("e2e.reset_no_key")
        Refusal.FILE_HASH_MISMATCH -> text("e2e.file_hash_mismatch")
        Refusal.FILE_KEY_MISSING -> text("e2e.file_key_missing")
        Refusal.IMAGE_TOO_LARGE -> text("e2e.image_too_large")
        Refusal.FILES_MUST_BE_ENCRYPTED -> text("e2e.files_unencrypted_refused")
        Refusal.CALLS_NO_PROVIDER -> text("videoconf.no_provider_body")
        Refusal.CALLS_NOT_ENABLED -> text("videoconf.not_configured_body")
        Refusal.CALL_OVER -> text("mobile.refusal.call_over")
        Refusal.CALL_LINK_REFUSED -> text("videoconf.bad_url")
        Refusal.FORWARD_REFUSED -> text("quick_switcher.forward_refused")
        Refusal.MESSAGE_ID_REFUSED -> text("mobile.refusal.message_id_refused")
        Refusal.OTHER -> text("mobile.refusal.other")
    }

    /** The device's storage failed (a download into the cache); never the path or the system's text. */
    fun storage(failure: StorageFailure): LocalizedText = when (failure) {
        StorageFailure.FULL -> text("room_timeline.dl_error_disk_full")
        StorageFailure.DENIED -> text("room_timeline.dl_error_permission")
        StorageFailure.OTHER -> text("room_timeline.dl_error_disk")
    }

    /** A wait under two minutes in seconds, a longer one in minutes, both rounded up. */
    fun rateLimited(retryAfterMs: ULong?): LocalizedText {
        val seconds = Countdown.seconds(retryAfterMs?.toSafeLong() ?: return text("errors.rate_limited")).coerceAtLeast(1)
        return if (seconds < 120) {
            text("mobile.error.rate_limited_seconds", "count" to seconds)
        } else {
            text("mobile.error.rate_limited_minutes", "count" to ceilDiv(seconds, 60))
        }
    }

    /** Whether the user needs to hear about this error at all (a cancel is their own doing). */
    fun worthTelling(info: ErrorInfo): Boolean = info.kind != ErrorKind.Cancelled

    /**
     * A failure that may pass: the facade releases an account link that failed so (the binding's
     * `handle_url`: `Network`, a timeout, a server error, `RateLimited`).
     */
    fun transient(info: ErrorInfo): Boolean = when (info.kind) {
        ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server, is ErrorKind.RateLimited -> true
        else -> false
    }

    /**
     * What to tell after `logout` threw: nothing when it was refused before the local sign-out
     * (`NotSignedIn`, `AccountStopped`) or cancelled; otherwise the account is signed out here
     * and only the server did not confirm the revoke (docs/mobile.md, "Signing out").
     */
    fun afterLogout(info: ErrorInfo): LocalizedText? = when (info.kind) {
        ErrorKind.NotSignedIn, ErrorKind.AccountStopped, ErrorKind.Cancelled -> null
        else -> text("app.revoke_failed")
    }

    /**
     * The `LoginFailed` notice of the workspace [server]. A `Timeout` after a browser login
     * ([inBrowser]) is the facade's: its poll gave up after 5 minutes, or the sign-in expired
     * (15 minutes, the app in the background): the user did not finish.
     */
    fun loginFailed(server: String, info: ErrorInfo, inBrowser: Boolean): LocalizedText? = when {
        !worthTelling(info) -> null
        inBrowser && info.kind == ErrorKind.Timeout -> text("mobile.notice.browser_login_timeout", "server" to server)
        else -> text("mobile.notice.login_failed", "server" to server, "error" to of(info))
    }
}

/** Names that tell the workspaces apart. */
object Labels {
    /**
     * The workspace's name, or its address when it has none or another workspace has the same
     * name ([allNames]: the names of every workspace, this one included).
     */
    fun workspace(name: String, url: String, allNames: List<String>): String =
        if (name.isBlank() || allNames.count { it == name } > 1) url else name
}

object HomeText {
    /**
     * Who is signed in: the session's user once it is known, before that the user saved with
     * the server (a cold start without a session); null when neither knows.
     */
    fun who(me: Me?, info: AccountInfo): String? =
        me?.name?.takeIf { it.isNotBlank() } ?: me?.username ?: info.username ?: me?.userId
}

/** One line of the home screen's status, with an optional second line and a retry action. */
data class StatusLine(
    val text: LocalizedText,
    val detail: LocalizedText? = null,
    val retry: Boolean = false,
    /**
     * At a lost connection's first attempt, whose reason [text] leaves out: the sentence with the
     * reason, as it stands from the second attempt on. The strip keeps the room for it. Null:
     * [text] takes its own.
     */
    val textRoom: LocalizedText? = null,
) {
    /**
     * Of a lost connection: the longest text its detail can be. The strip keeps the room for it,
     * whether the countdown or "Connecting…" stands there. Null: the detail takes its own.
     */
    val detailRoom: LocalizedText?
        get() = if (retry && detail != null) text("mobile.connection.next_attempt", "count" to Countdown.WIDEST) else null
}

object StatusText {
    /** Why the server signed the account out, shown above the login form. */
    fun signedOut(reason: SignedOutReason?): LocalizedText? = when (reason) {
        null -> null
        SignedOutReason.SESSION_EXPIRED -> text("app.session_expired")
        SignedOutReason.FORCE_LOGOUT -> text("app.force_logout")
        SignedOutReason.REJECTED -> text("mobile.login.rejected")
    }

    /**
     * Whether the account is connected for a write: signed in and online. Otherwise the account
     * screen's strip says why ("Connection lost. Reconnecting…", suspended, offline), and the
     * screens send no write.
     */
    fun online(snapshot: AccountSnapshot): Boolean = snapshot.phase == AccountPhase.SignedIn && snapshot.connection is Connection.Online

    /**
     * The connection as the facade reports it. [elapsedMs] is the time since the snapshot was
     * published (its `retry_in_ms` counts from then). A lost connection always has a detail, the
     * countdown or that a try runs, so that its line keeps its height from try to try.
     */
    fun connection(phase: AccountPhase, connection: Connection, elapsedMs: Long): StatusLine = when {
        phase is AccountPhase.Suspended -> StatusLine(text("mobile.connection.suspended"))
        connection is Connection.Offline -> StatusLine(text("connection.offline"))
        connection is Connection.Connecting -> StatusLine(text("connection.connecting"))
        connection is Connection.Online -> StatusLine(text("mobile.connection.online"))
        connection is Connection.Reconnecting -> {
            val reason = connection.reason
            fun because(why: ErrorInfo, attempt: UInt) =
                text("connection.reconnecting_reason", "error" to ErrorText.of(why), "attempt" to attempt.toString())
            // The reason from the second attempt on, as the desktop: a one-off failure does
            // not flash an error (docs/mobile.md, "Account state"). One that does not pass by
            // itself at once.
            val said = reason?.takeIf { connection.attempt >= 2u || standing(it) }?.let { because(it, connection.attempt) }
            StatusLine(
                said ?: text("connection.reconnecting", "attempt" to connection.attempt.toString()),
                nextAttempt(connection.retryInMs, elapsedMs) ?: text("connection.connecting"),
                retry = true,
                textRoom = if (said == null) reason?.let { because(it, 2u) } else null,
            )
        }
        connection is Connection.Failed ->
            StatusLine(text("connection.failed", "error" to ErrorText.of(connection.error)), retry = true)
        else -> StatusLine(text("connection.offline"))
    }

    /** The sync state; nothing to say while idle without a live session. */
    fun sync(sync: SyncStatus, connection: Connection, elapsedMs: Long): StatusLine? = when (sync) {
        is SyncStatus.Idle -> if (connection is Connection.Online) StatusLine(text("mobile.sync.idle")) else null
        is SyncStatus.Loading -> StatusLine(text("app.loading_rooms"))
        is SyncStatus.Retrying -> StatusLine(
            text("mobile.sync.failed", "error" to ErrorText.of(sync.error)),
            nextAttempt(sync.retryInMs, elapsedMs),
        )
    }

    private fun standing(reason: ErrorInfo): Boolean = reason.kind == ErrorKind.Unauthorized(AuthRejection.SIGN_INS_REFUSED)

    private fun nextAttempt(retryInMs: ULong?, elapsedMs: Long): LocalizedText? {
        val seconds = Countdown.secondsLeft(retryInMs ?: return null, elapsedMs)
        return if (seconds > 0) text("mobile.connection.next_attempt", "count" to seconds) else null
    }
}

/**
 * The strip's saved line: data saved on this device is on screen (docs/mobile.md, "Offline
 * cache"). [time] is when it was saved, as shown; null when the facade does not say.
 */
data class SavedLine(val time: String?)

object SavedText {
    /**
     * The saved line of an account shown as [snapshot], on a screen whose timeline shows saved
     * rows ([savedRows]; false where there is none): the account's saved data, with [label] (its
     * time, as shown), or a room's saved rows while the account is not online, without a time
     * (the account is live: the room's rows are not the account's saved data). Null otherwise.
     */
    fun line(snapshot: AccountSnapshot, savedRows: Boolean, label: String?): SavedLine? = when {
        snapshot.savedData != null -> SavedLine(label)
        savedRows && (snapshot.phase is AccountPhase.Suspended || snapshot.connection !is Connection.Online) -> SavedLine(null)
        else -> null
    }

    /** When saved data was written ([atMs]): the time alone today in [zone], with its date on another day. */
    fun label(atMs: Long, today: LocalDate, zone: ZoneId, time: (Long) -> String, stamp: (Long) -> String): String =
        if (DayRules.today(atMs, zone) == today) time(atMs) else stamp(atMs)

    /** Saved data shown while the account connects (or makes its first load): replaces the connection's line. */
    fun updating(line: SavedLine): StatusLine = StatusLine(
        line.time?.let { text("cache.updating_from", "time" to it) } ?: text("cache.updating"),
    )

    /** Saved data shown while the account cannot connect: under the connection's line. */
    fun saved(line: SavedLine): StatusLine = StatusLine(
        line.time?.let { text("mobile.cache.saved_from", "time" to it) } ?: text("mobile.cache.saved"),
    )
}

/** What the two-factor prompt says above the code's field: what to enter ([help]) and until when an e-mailed code is valid ([expiry]). */
data class CodeLines(val help: LocalizedText?, val expiry: LocalizedText?)

object LoginText {
    /**
     * The lines of [prompt] at [nowMs]. A code that is dead is not asked for: [spent] by too many
     * wrong tries ([LoginRules.codeSpent]), or an earlier mail's that has expired. [formatTime]
     * gives the local time of day.
     */
    fun codeLines(prompt: TwoFactorPrompt, spent: Boolean, nowMs: Long, formatTime: (Long) -> String): CodeLines {
        val emailed = prompt.method == TwoFactorMethod.EMAIL
        val expires = prompt.expiresAtMs?.takeIf { emailed }
        val expired = expires != null && nowMs >= expires
        val dead = emailed && !prompt.codeSent && (spent || expired)
        val expiry = when {
            emailed && spent || expires == null -> null
            expired -> text("mobile.login.tfa_expired")
            else -> text("mobile.login.tfa_expires", "time" to formatTime(expires))
        }
        return CodeLines(if (dead) null else help(prompt), expiry)
    }

    /** What the prompt asks for and where the code went. */
    private fun help(prompt: TwoFactorPrompt): LocalizedText = when (prompt.method) {
        TwoFactorMethod.TOTP -> text("login.tfa_totp_help")
        TwoFactorMethod.PASSWORD -> text("login.tfa_password_help")
        TwoFactorMethod.EMAIL -> when {
            // The server still holds the code of an earlier mail and sent none now.
            !prompt.codeSent -> text("mobile.login.tfa_email_not_sent")
            else -> prompt.emailOrUsername?.let { text("login.tfa_email_help", "who" to it) }
                ?: text("mobile.login.tfa_email_help_unknown")
        }
    }

    /**
     * The line under the pending title. A link brings the app back by itself; a poll (CAS)
     * pauses while the app is in the background, which a browser in front means, so the user
     * returns by themselves. SAML (`DeepLinkOrPolling`) finishes by its link on 8.9.1.
     */
    fun pending(completion: BrowserCompletion): LocalizedText = when (completion) {
        BrowserCompletion.DEEP_LINK, BrowserCompletion.DEEP_LINK_OR_POLLING -> text("mobile.login.pending_link")
        BrowserCompletion.POLLING -> text("mobile.login.pending_polling")
    }

    /** "Continue from browser" shows while the flagged SAML login is pending (docs/mobile.md). */
    fun offerContinue(completion: BrowserCompletion?, offerFlag: Boolean): Boolean =
        offerFlag && completion == BrowserCompletion.DEEP_LINK_OR_POLLING
}

object Countdown {
    /**
     * The seconds whose wording is the longest of a countdown, in every language: the pauses are
     * at most 60 s, and Russian's word after 52 is longer than the one after 60.
     */
    const val WIDEST = 52L

    /** Whole seconds left of [retryInMs] after [elapsedMs], rounded up; 0 once it has passed. */
    fun secondsLeft(retryInMs: ULong, elapsedMs: Long): Long {
        val left = retryInMs.toSafeLong() - elapsedMs.coerceAtLeast(0)
        return if (left <= 0) 0 else seconds(left)
    }

    /** [ms] (not negative) in whole seconds, rounded up; whatever number a server sends. */
    fun seconds(ms: Long): Long = ceilDiv(ms, 1000)
}

// Never `a + b - 1`: the sum of a very large number is negative.
private fun ceilDiv(a: Long, b: Long): Long = a / b + if (a % b > 0) 1 else 0

/** A number of the facade's as a `Long`; one past its end is the largest, never negative. */
internal fun ULong.toSafeLong(): Long = if (this > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else toLong()
