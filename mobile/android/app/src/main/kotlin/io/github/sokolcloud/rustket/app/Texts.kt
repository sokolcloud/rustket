package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountInfo
import io.github.sokolcloud.rustket.ffi.AccountPhase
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
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextArg
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt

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

/** The sentence for each error of the facade; never quotes user input. */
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
    }

    fun of(e: FfiException): LocalizedText = of(info(e))

    fun of(info: ErrorInfo): LocalizedText {
        val reason = info.reason?.takeIf { it.isNotBlank() }
        return when (val kind = info.kind) {
            ErrorKind.InvalidUrl ->
                if (reason != null) text("add_server.invalid_url", "reason" to reason) else text("mobile.error.invalid_url")
            ErrorKind.Network -> text("errors.network")
            ErrorKind.Timeout -> text("errors.timeout")
            is ErrorKind.Certificate ->
                kind.host?.let { text("errors.certificate", "host" to it) } ?: text("mobile.error.certificate")
            ErrorKind.Tls -> if (reason != null) text("errors.tls", "reason" to reason) else text("mobile.error.tls")
            ErrorKind.NotRocketChat -> text("errors.not_rocketchat")
            is ErrorKind.ServerExists -> text("add_server.duplicate")
            is ErrorKind.RateLimited -> rateLimited(kind.retryAfterMs)
            is ErrorKind.Unauthorized -> when (kind.rejection) {
                AuthRejection.INVALID_CREDENTIALS -> text("errors.unauthorized")
                AuthRejection.LOGIN_BLOCKED -> text("errors.login_blocked")
                AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED -> text("mobile.error.two_factor_attempts")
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
            // Not reachable from these screens, or the app's own mistake: no detail to give.
            ErrorKind.Internal, ErrorKind.InvalidArgument, ErrorKind.Unsupported, ErrorKind.UnknownRoom,
            ErrorKind.EncryptionRequired, is ErrorKind.MessageTooLong,
            -> text("app.error")
        }
    }

    /**
     * [info] of a room's own action (a send, a page, "mark read"): a server error is the plain
     * sentence, since the facade's reason there is a fixed English text (an HTTP status).
     */
    fun room(info: ErrorInfo): LocalizedText =
        if (info.kind == ErrorKind.Server) text("mobile.error.server_generic") else of(info)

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
        Refusal.UNKNOWN_EMOJI -> text("mobile.refusal.unknown_emoji")
        Refusal.THREADS_OFF -> text("mobile.refusal.threads_off")
        Refusal.OTHER -> text("mobile.refusal.other")
    }

    /** A wait under two minutes in seconds, a longer one in minutes, both rounded up. */
    fun rateLimited(retryAfterMs: ULong?): LocalizedText {
        val ms = retryAfterMs?.toLong() ?: return text("errors.rate_limited")
        val seconds = ceilDiv(ms, 1000).coerceAtLeast(1)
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
     * ([inBrowser]) is the facade's poll giving up after 5 minutes: the user did not finish.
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
)

object StatusText {
    /** Why the server signed the account out, shown above the login form. */
    fun signedOut(reason: SignedOutReason?): LocalizedText? = when (reason) {
        null -> null
        SignedOutReason.SESSION_EXPIRED -> text("app.session_expired")
        SignedOutReason.FORCE_LOGOUT -> text("app.force_logout")
        SignedOutReason.REJECTED -> text("mobile.login.rejected")
    }

    /**
     * The connection as the facade reports it. [elapsedMs] is the time since the snapshot was
     * published (its `retry_in_ms` counts from then).
     */
    fun connection(phase: AccountPhase, connection: Connection, elapsedMs: Long): StatusLine = when {
        phase is AccountPhase.Suspended -> StatusLine(text("mobile.connection.suspended"))
        connection is Connection.Offline -> StatusLine(text("connection.offline"))
        connection is Connection.Connecting -> StatusLine(text("connection.connecting"))
        connection is Connection.Online -> StatusLine(text("mobile.connection.online"))
        connection is Connection.Reconnecting -> {
            val attempt = connection.attempt.toString()
            // The reason from the second attempt on, as the desktop: a one-off failure does
            // not flash an error (docs/mobile.md, "Account state").
            val line = connection.reason?.takeIf { connection.attempt >= 2u }?.let {
                text("connection.reconnecting_reason", "error" to ErrorText.of(it), "attempt" to attempt)
            } ?: text("connection.reconnecting", "attempt" to attempt)
            StatusLine(line, nextAttempt(connection.retryInMs, elapsedMs), retry = true)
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
            text("connection.sync_failed", "error" to ErrorText.of(sync.error)),
            nextAttempt(sync.retryInMs, elapsedMs),
        )
    }

    private fun nextAttempt(retryInMs: ULong?, elapsedMs: Long): LocalizedText? {
        val seconds = Countdown.secondsLeft(retryInMs ?: return null, elapsedMs)
        return if (seconds > 0) text("mobile.connection.next_attempt", "count" to seconds) else null
    }
}

object LoginText {
    /** What the two-factor prompt asks for and where the code went. */
    fun twoFactorHelp(prompt: TwoFactorPrompt): LocalizedText = when (prompt.method) {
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
     * Until when an e-mailed code is valid ([nowMs] and the expiry are wall-clock times), or
     * that it has expired; null when the prompt does not know. [formatTime] gives the local
     * time of day.
     */
    fun codeExpiry(prompt: TwoFactorPrompt, nowMs: Long, formatTime: (Long) -> String): LocalizedText? {
        if (prompt.method != TwoFactorMethod.EMAIL) return null
        val expires = prompt.expiresAtMs ?: return null
        return if (nowMs < expires) {
            text("mobile.login.tfa_expires", "time" to formatTime(expires))
        } else {
            text("mobile.login.tfa_expired")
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
    /** Whole seconds left of [retryInMs] after [elapsedMs], rounded up; 0 once it has passed. */
    fun secondsLeft(retryInMs: ULong, elapsedMs: Long): Long {
        val left = retryInMs.toLong() - elapsedMs.coerceAtLeast(0)
        return if (left <= 0) 0 else ceilDiv(left, 1000)
    }
}

private fun ceilDiv(a: Long, b: Long): Long = (a + b - 1) / b
