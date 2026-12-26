package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountInfo
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.SavedData
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime

/** Every error, connection, sync and login state to its sentence. */
class TextsTest {
    /** One of each kind (ErrorText.of itself is an exhaustive when). */
    private val kinds: List<ErrorKind> = listOf(
        ErrorKind.Internal, ErrorKind.InvalidArgument, ErrorKind.Unsupported, ErrorKind.NotInitialized,
        ErrorKind.InvalidUrl, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Certificate("chat.example.com"),
        ErrorKind.Certificate(null), ErrorKind.Tls, ErrorKind.NotRocketChat, ErrorKind.RateLimited(5_000u),
        ErrorKind.RateLimited(null), ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS),
        ErrorKind.Unauthorized(AuthRejection.LOGIN_BLOCKED),
        ErrorKind.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED),
        ErrorKind.Unauthorized(AuthRejection.SIGN_INS_REFUSED),
        ErrorKind.Unauthorized(AuthRejection.OTHER), ErrorKind.TwoFactorInvalid, ErrorKind.Server,
        ErrorKind.NoLoginInProgress, ErrorKind.NotSignedIn, ErrorKind.NotConnected, ErrorKind.UnknownServer,
        ErrorKind.UnknownRoom, ErrorKind.ServerExists("s1"), ErrorKind.EncryptionRequired,
        ErrorKind.MessageTooLong(5000u), ErrorKind.Cancelled, ErrorKind.AccountStopped,
        ErrorKind.CleartextNotAllowed, ErrorKind.Storage(StorageFailure.FULL), ErrorKind.Storage(StorageFailure.DENIED),
        ErrorKind.Storage(StorageFailure.OTHER),
    )

    @Test
    fun everyErrorKindHasAGeneratedSentence() {
        for (kind in kinds) {
            assertResolvable(ErrorText.of(ErrorInfo(kind, "why")))
            assertResolvable(ErrorText.of(ErrorInfo(kind, null)))
        }
    }

    @Test
    fun theErrorsOfAProbeAndALoginEachHaveTheirOwnSentence() {
        val own = listOf(
            ErrorKind.InvalidUrl, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Certificate("h"), ErrorKind.Tls,
            ErrorKind.NotRocketChat, ErrorKind.ServerExists("s"), ErrorKind.RateLimited(null),
            ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS), ErrorKind.Unauthorized(AuthRejection.LOGIN_BLOCKED),
            ErrorKind.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED), ErrorKind.Unauthorized(AuthRejection.OTHER),
            ErrorKind.TwoFactorInvalid, ErrorKind.Server, ErrorKind.NoLoginInProgress, ErrorKind.NotConnected,
            ErrorKind.NotInitialized, ErrorKind.CleartextNotAllowed,
        ).map { ErrorText.of(ErrorInfo(it, "why")).key }
        assertEquals(own.toString(), own.size, own.toSet().size)
        assertFalse("mobile.error.internal" in own)
    }

    @Test
    fun specificSentences() {
        assertEquals("errors.unauthorized", key(ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS)))
        assertEquals("errors.login_blocked", key(ErrorKind.Unauthorized(AuthRejection.LOGIN_BLOCKED)))
        assertEquals("errors.sign_ins_refused", key(ErrorKind.Unauthorized(AuthRejection.SIGN_INS_REFUSED)))
        assertEquals("mobile.error.two_factor_attempts", key(ErrorKind.Unauthorized(AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED)))
        assertEquals("errors.two_factor_invalid", key(ErrorKind.TwoFactorInvalid))
        assertEquals("errors.not_rocketchat", key(ErrorKind.NotRocketChat))
        assertEquals("mobile.add_server.https_only", key(ErrorKind.CleartextNotAllowed))
        assertEquals("add_server.duplicate", key(ErrorKind.ServerExists("x")))
        assertEquals("errors.certificate", key(ErrorKind.Certificate("chat.example.com")))
        assertEquals(arg(ErrorText.of(ErrorInfo(ErrorKind.Certificate("chat.example.com"), null)), "host"), "chat.example.com")
        assertEquals("mobile.error.certificate", key(ErrorKind.Certificate(null)))
        assertEquals("mobile.error.invalid_url_reason", ErrorText.of(ErrorInfo(ErrorKind.InvalidUrl, "empty host")).key)
        assertEquals("mobile.error.invalid_url", ErrorText.of(ErrorInfo(ErrorKind.InvalidUrl, null)).key)
        // Internal reasons are never shown.
        assertEquals(LocalizedText("mobile.error.internal", emptyList()), ErrorText.of(ErrorInfo(ErrorKind.Internal, "panic at x")))
    }

    @Test
    fun rateLimitedSaysHowLongToWait() {
        assertEquals("errors.rate_limited", ErrorText.rateLimited(null).key)
        val s = ErrorText.rateLimited(1_500u)
        assertEquals("mobile.error.rate_limited_seconds", s.key)
        assertEquals(TextValue.Count(2), s.args.single().value)
        assertEquals(TextValue.Count(1), ErrorText.rateLimited(1u).args.single().value)
        assertEquals(TextValue.Count(119), ErrorText.rateLimited(119_000u).args.single().value)
        val m = ErrorText.rateLimited(120_000u)
        assertEquals("mobile.error.rate_limited_minutes", m.key)
        assertEquals(TextValue.Count(2), m.args.single().value)
        assertEquals(TextValue.Count(3), ErrorText.rateLimited(121_000u).args.single().value)
        assertResolvable(s)
        assertResolvable(m)
    }

    @Test
    fun aVeryLongWaitIsNeverNegative() {
        fun count(t: LocalizedText) = (t.args.single().value as TextValue.Count).value
        val most = Long.MAX_VALUE / 1000 + 1
        for (ms in listOf(Long.MAX_VALUE.toULong(), Long.MAX_VALUE.toULong() + 1u, ULong.MAX_VALUE)) {
            assertEquals("$ms", (most + 59) / 60, count(ErrorText.rateLimited(ms)))
            assertEquals("$ms", most, count(ProfileRules.rateLimitText(ms)))
            assertEquals("$ms", most, count(CredentialRules.codeError(FfiException.RateLimited(ms))))
            assertEquals("$ms", most, Countdown.secondsLeft(ms, 0))
            val left = InviteRules.waitMs(ErrorInfo(ErrorKind.RateLimited(ms), null))!!
            assertEquals("$ms", Long.MAX_VALUE, left)
            assertEquals("$ms", most, count(InviteRules.waitLine(left)))
        }
        assertEquals(1L, count(InviteRules.waitLine(0)))
        assertEquals(3L, count(InviteRules.waitLine(2_001)))
        // Nor may "Try again" come at once: a wait is made into a Long only so.
        val app = listOf(java.io.File("src/main/kotlin"), java.io.File("app/src/main/kotlin")).first { it.isDirectory }
        for (f in app.walk().filter { it.extension == "kt" }) {
            assertFalse(f.name, Regex("""(\bwait|retry\w*Ms|waitRetry\(mine, it)\)?\??\.toLong\(\)""").containsMatchIn(f.readText()))
        }
    }

    @Test
    fun everyThrownErrorKeepsItsKind() {
        val thrown = listOf(
            FfiException.Internal("r"), FfiException.InvalidArgument("r"), FfiException.Unsupported("r"),
            FfiException.NotInitialized("r"), FfiException.InvalidUrl("r"), FfiException.Network("r"),
            FfiException.Timeout(), FfiException.Certificate("h"), FfiException.Tls("r"), FfiException.NotRocketChat(),
            FfiException.RateLimited(3_000u), FfiException.Unauthorized(AuthRejection.LOGIN_BLOCKED),
            FfiException.TwoFactorInvalid(), FfiException.Server("r"), FfiException.NoLoginInProgress(),
            FfiException.NotSignedIn(), FfiException.NotConnected(), FfiException.UnknownServer(),
            FfiException.UnknownRoom(), FfiException.ServerExists("s"), FfiException.EncryptionRequired(),
            FfiException.MessageTooLong(10u), FfiException.Cancelled(), FfiException.AccountStopped(),
            FfiException.Storage(StorageFailure.FULL),
        )
        val kinds = thrown.map { ErrorText.info(it).kind }
        assertEquals(thrown.size, kinds.map { it.javaClass }.toSet().size)
        assertEquals(ErrorKind.Certificate("h"), ErrorText.info(FfiException.Certificate("h")).kind)
        assertEquals(ErrorKind.RateLimited(3_000u), ErrorText.info(FfiException.RateLimited(3_000u)).kind)
        assertEquals("r", ErrorText.info(FfiException.Server("r")).reason)
        for (e in thrown) assertResolvable(ErrorText.of(e))
        assertFalse(ErrorText.worthTelling(ErrorText.info(FfiException.Cancelled())))
        assertTrue(ErrorText.worthTelling(ErrorText.info(FfiException.Network("r"))))
    }

    @Test
    fun eachStorageFailureHasItsOwnSentence() {
        val keys = StorageFailure.entries.map { key(ErrorKind.Storage(it)) }
        assertEquals(StorageFailure.entries.size, keys.toSet().size)
        assertEquals("room_timeline.dl_error_disk_full", key(ErrorKind.Storage(StorageFailure.FULL)))
        assertEquals(ErrorKind.Storage(StorageFailure.DENIED), ErrorText.info(FfiException.Storage(StorageFailure.DENIED)).kind)
    }

    @Test
    fun aThrownRejectionKeepsWhatWasRejected() {
        for (rejection in AuthRejection.entries) {
            assertEquals(ErrorKind.Unauthorized(rejection), ErrorText.info(FfiException.Unauthorized(rejection)).kind)
        }
        assertEquals("errors.login_blocked", ErrorText.of(FfiException.Unauthorized(AuthRejection.LOGIN_BLOCKED)).key)
        assertEquals("errors.unauthorized", ErrorText.of(FfiException.Unauthorized(AuthRejection.INVALID_CREDENTIALS)).key)
        assertEquals(ErrorKind.ServerExists("s"), ErrorText.info(FfiException.ServerExists("s")).kind)
        assertEquals(ErrorKind.MessageTooLong(10u), ErrorText.info(FfiException.MessageTooLong(10u)).kind)
        assertEquals(ErrorKind.Certificate(null), ErrorText.info(FfiException.Certificate(null)).kind)
        assertEquals(ErrorKind.RateLimited(null), ErrorText.info(FfiException.RateLimited(null)).kind)
    }

    @Test
    fun aLogoutErrorIsToldOnlyWhenTheSignOutHappenedHere() {
        // Refused before the local sign-out: nothing to tell (a second tap, a stopped account).
        assertNull(ErrorText.afterLogout(ErrorInfo(ErrorKind.NotSignedIn, null)))
        assertNull(ErrorText.afterLogout(ErrorInfo(ErrorKind.AccountStopped, null)))
        assertNull(ErrorText.afterLogout(ErrorInfo(ErrorKind.Cancelled, null)))
        // Signed out here; the server did not confirm the revoke.
        for (kind in listOf(ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server, ErrorKind.Tls, ErrorKind.RateLimited(null))) {
            assertEquals(kind.toString(), "app.revoke_failed", ErrorText.afterLogout(ErrorInfo(kind, null))?.key)
        }
    }

    @Test
    fun aBrowserLoginThatTimedOutWasNotFinished() {
        val timeout = ErrorInfo(ErrorKind.Timeout, null)
        val browser = ErrorText.loginFailed("Chat", timeout, inBrowser = true)!!
        assertEquals("mobile.notice.browser_login_timeout", browser.key)
        assertEquals("Chat", arg(browser, "server"))
        val other = ErrorText.loginFailed("Chat", timeout, inBrowser = false)!!
        assertEquals("mobile.notice.login_failed", other.key)
        assertEquals("mobile.notice.login_failed", ErrorText.loginFailed("Chat", ErrorInfo(ErrorKind.Network, null), true)?.key)
        assertNull(ErrorText.loginFailed("Chat", ErrorInfo(ErrorKind.Cancelled, null), true))
        assertResolvable(browser)
        assertResolvable(other)
    }

    @Test
    fun workspacesWithTheSameNameShowTheirAddress() {
        val names = listOf("Rocket.Chat", "Rocket.Chat", "Team")
        assertEquals("https://a.example.com", Labels.workspace("Rocket.Chat", "https://a.example.com", names))
        assertEquals("Team", Labels.workspace("Team", "https://t.example.com", names))
        assertEquals("https://n.example.com", Labels.workspace("", "https://n.example.com", names + ""))
        assertEquals("Rocket.Chat", Labels.workspace("Rocket.Chat", "https://a.example.com", listOf("Rocket.Chat")))
    }

    @Test
    fun homeShowsTheSavedUserUntilTheSessionKnowsIt() {
        val info = AccountInfo("s1", "https://chat.example.com", "Chat", "alice", true, null)
        assertEquals("alice", HomeText.who(null, info))
        assertNull(HomeText.who(null, info.copy(username = null)))
        val me = Me("U1", "alice2", "Alice", PresenceStatus.ONLINE, null)
        assertEquals("Alice", HomeText.who(me, info))
        assertEquals("alice2", HomeText.who(me.copy(name = " "), info))
        assertEquals("alice", HomeText.who(me.copy(name = null, username = null), info))
        assertEquals("U1", HomeText.who(me.copy(name = null, username = null), info.copy(username = null)))
    }

    @Test
    fun connectionLines() {
        val signedIn = AccountPhase.SignedIn
        assertEquals("mobile.connection.suspended", StatusText.connection(AccountPhase.Suspended, Connection.Offline, 0).text.key)
        assertEquals("connection.offline", StatusText.connection(signedIn, Connection.Offline, 0).text.key)
        assertEquals("connection.connecting", StatusText.connection(signedIn, Connection.Connecting, 0).text.key)
        assertEquals("mobile.connection.online", StatusText.connection(signedIn, Connection.Online, 0).text.key)

        val plain = StatusText.connection(signedIn, Connection.Reconnecting(2u, 10_000u, null), 2_500)
        assertEquals("connection.reconnecting", plain.text.key)
        assertEquals(TextValue.Text("2"), plain.text.args.single { it.name == "attempt" }.value)
        assertEquals("mobile.connection.next_attempt", plain.detail?.key)
        assertEquals(TextValue.Count(8), plain.detail?.args?.single()?.value)
        assertTrue(plain.retry)

        val why = ErrorInfo(ErrorKind.Server, "WebSocket handshake answered with HTTP 404")
        val reason = StatusText.connection(signedIn, Connection.Reconnecting(2u, null, why), 0)
        assertEquals("connection.reconnecting_reason", reason.text.key)
        // The first attempt's reason is not shown (the desktop's rule): a one-off failure.
        assertEquals("connection.reconnecting", StatusText.connection(signedIn, Connection.Reconnecting(1u, null, why), 0).text.key)
        // The line keeps its two parts while a try runs, and once the time of the next has come.
        assertEquals("connection.connecting", reason.detail?.key)
        assertEquals("connection.connecting", StatusText.connection(signedIn, Connection.Reconnecting(3u, 1_000u, null), 1_000).detail?.key)

        val failed = StatusText.connection(signedIn, Connection.Failed(ErrorInfo(ErrorKind.Network, null)), 0)
        assertEquals("connection.failed", failed.text.key)
        assertTrue(failed.retry)
        assertFalse(StatusText.connection(signedIn, Connection.Online, 0).retry)

        for (line in listOf(plain, reason, failed)) {
            assertResolvable(line.text)
            line.detail?.let(::assertResolvable)
        }
    }

    @Test
    fun syncLines() {
        assertNull(StatusText.sync(SyncStatus.Idle, Connection.Connecting, 0))
        assertEquals("mobile.sync.idle", StatusText.sync(SyncStatus.Idle, Connection.Online, 0)?.text?.key)
        assertEquals("app.loading_rooms", StatusText.sync(SyncStatus.Loading, Connection.Online, 0)?.text?.key)
        val retrying = StatusText.sync(SyncStatus.Retrying(2u, 4_000u, ErrorInfo(ErrorKind.Timeout, null)), Connection.Online, 0)
        assertEquals("mobile.sync.failed", retrying?.text?.key)
        assertEquals(TextValue.Count(4), retrying?.detail?.args?.single()?.value)
        retrying?.let {
            assertResolvable(it.text)
            assertResolvable(it.detail!!)
        }
    }

    @Test
    fun countdownRoundsUpAndStopsAtZero() {
        assertEquals(10, Countdown.secondsLeft(10_000u, 0))
        assertEquals(10, Countdown.secondsLeft(10_000u, 1))
        assertEquals(1, Countdown.secondsLeft(10_000u, 9_999))
        assertEquals(0, Countdown.secondsLeft(10_000u, 10_000))
        assertEquals(0, Countdown.secondsLeft(10_000u, 60_000))
        assertEquals(10, Countdown.secondsLeft(10_000u, -5))
    }

    @Test
    fun signedOutReasons() {
        assertNull(StatusText.signedOut(null))
        val keys = SignedOutReason.entries.map { StatusText.signedOut(it)!!.key }
        assertEquals(keys.size, keys.toSet().size)
        SignedOutReason.entries.forEach { assertResolvable(StatusText.signedOut(it)!!) }
    }

    private fun prompt(method: TwoFactorMethod, sent: Boolean = true, who: String? = "carol@example.com", expires: Long? = null) =
        TwoFactorPrompt(method, listOf(method), who, sent, expires)

    @Test
    fun twoFactorHelp() {
        fun help(prompt: TwoFactorPrompt) = LoginText.codeLines(prompt, spent = false, 0) { "T$it" }.help!!
        assertEquals("login.tfa_totp_help", help(prompt(TwoFactorMethod.TOTP)).key)
        assertEquals("login.tfa_password_help", help(prompt(TwoFactorMethod.PASSWORD)).key)
        val email = help(prompt(TwoFactorMethod.EMAIL))
        assertEquals("login.tfa_email_help", email.key)
        assertEquals("carol@example.com", arg(email, "who"))
        assertEquals("mobile.login.tfa_email_help_unknown", help(prompt(TwoFactorMethod.EMAIL, who = null)).key)
        assertEquals("mobile.login.tfa_email_not_sent", help(prompt(TwoFactorMethod.EMAIL, sent = false)).key)
        for (m in TwoFactorMethod.entries) assertResolvable(help(prompt(m)))
    }

    @Test
    fun codeExpiry() {
        fun expiry(prompt: TwoFactorPrompt, now: Long) = LoginText.codeLines(prompt, spent = false, now) { "T$it" }.expiry
        assertNull(expiry(prompt(TwoFactorMethod.EMAIL), 0))
        assertNull(expiry(prompt(TwoFactorMethod.TOTP, expires = 1_000), 0))
        val valid = expiry(prompt(TwoFactorMethod.EMAIL, expires = 1_000), 999)!!
        assertEquals("mobile.login.tfa_expires", valid.key)
        assertEquals("T1000", arg(valid, "time"))
        assertEquals("mobile.login.tfa_expired", expiry(prompt(TwoFactorMethod.EMAIL, expires = 1_000), 1_000)!!.key)
        assertResolvable(valid)
    }

    @Test
    fun aDeadCodeIsNotAskedFor() {
        val earlier = "mobile.login.tfa_email_not_sent"
        val mailed = "login.tfa_email_help"
        val valid = "mobile.login.tfa_expires"
        val over = "mobile.login.tfa_expired"
        // sent now, spent, the time (valid until 1,000): the two lines
        val cases = listOf(
            listOf(false, false, 0L) to (earlier to valid),
            listOf(false, false, 1_000L) to (null to over),
            listOf(false, true, 0L) to (null to null),
            listOf(false, true, 1_000L) to (null to null),
            listOf(true, false, 0L) to (mailed to valid),
            listOf(true, false, 1_000L) to (mailed to over),
            listOf(true, true, 0L) to (mailed to null),
            listOf(true, true, 1_000L) to (mailed to null),
        )
        for ((given, want) in cases) {
            val (sent, spent, now) = given
            val prompt = prompt(TwoFactorMethod.EMAIL, sent = sent as Boolean, expires = 1_000)
            val lines = LoginText.codeLines(prompt, spent as Boolean, now as Long) { "T$it" }
            assertEquals("$given", want, lines.help?.key to lines.expiry?.key)
        }
        // No code was mailed: nothing of it is dead.
        for (m in listOf(TwoFactorMethod.TOTP, TwoFactorMethod.PASSWORD)) {
            val lines = LoginText.codeLines(prompt(m, sent = false, expires = 1_000), spent = true, 2_000) { "T$it" }
            assertNotNull(lines.help)
            assertNull(lines.expiry)
        }
    }

    @Test
    fun browserPanel() {
        assertEquals("mobile.login.pending_link", LoginText.pending(BrowserCompletion.DEEP_LINK).key)
        // A poll pauses while the browser is in front: the user is asked to come back.
        assertEquals("mobile.login.pending_polling", LoginText.pending(BrowserCompletion.POLLING).key)
        // SAML on 8.9.1 finishes by its link only: no promise of a poll.
        assertEquals("mobile.login.pending_link", LoginText.pending(BrowserCompletion.DEEP_LINK_OR_POLLING).key)
        BrowserCompletion.entries.forEach { assertResolvable(LoginText.pending(it)) }
        assertTrue(LoginText.offerContinue(BrowserCompletion.DEEP_LINK_OR_POLLING, true))
        assertFalse(LoginText.offerContinue(BrowserCompletion.DEEP_LINK_OR_POLLING, false))
        assertFalse(LoginText.offerContinue(BrowserCompletion.DEEP_LINK, true))
        assertFalse(LoginText.offerContinue(null, true))
    }

    @Test
    fun textBuildsArguments() {
        val t = text("k", "a" to "x", "n" to 3, "l" to 4L, "nested" to text("m"))
        assertEquals(TextValue.Text("x"), t.args[0].value)
        assertEquals(TextValue.Count(3), t.args[1].value)
        assertEquals(TextValue.Count(4), t.args[2].value)
        assertNotEquals(TextValue.Text("m"), t.args[3].value)
    }

    private fun account(connection: Connection, saved: SavedData? = null, phase: AccountPhase = AccountPhase.SignedIn) =
        AccountSnapshot(1u, "s1", phase, connection, SyncStatus.Idle, null, null, Abilities(false, false, false, false, false), saved,
            Encryption.Off, push = PushState(PushStatus.NO_TOKEN, null))

    @Test
    fun savedDataShowsItsTimeOfDayTodayAndItsStampOnAnotherDay() {
        val zone = ZoneId.of("Asia/Bangkok")
        val today = LocalDate.of(2026, 12, 17)
        val time = { ms: Long -> "time $ms" }
        val stamp = { ms: Long -> "stamp $ms" }
        // 2026-12-17 00:10 and 2026-12-16 23:50 in Bangkok (UTC+7): both 2026-12-16 in UTC.
        val todayMs = ZonedDateTime.of(2026, 12, 17, 0, 10, 0, 0, zone).toInstant().toEpochMilli()
        val lastNightMs = ZonedDateTime.of(2026, 12, 16, 23, 50, 0, 0, zone).toInstant().toEpochMilli()
        assertEquals("time $todayMs", SavedText.label(todayMs, today, zone, time, stamp))
        assertEquals("stamp $lastNightMs", SavedText.label(lastNightMs, today, zone, time, stamp))
    }

    @Test
    fun theSavedLineComesFromTheAccountOrFromARoomsSavedRows() {
        // The account's saved data, with its time when the facade gives one.
        assertEquals(SavedLine("11:04"), SavedText.line(account(Connection.Offline, SavedData(1L)), savedRows = false, label = "11:04"))
        assertEquals(SavedLine(null), SavedText.line(account(Connection.Connecting, SavedData(null)), savedRows = false, label = null))
        assertEquals(SavedLine("11:04"), SavedText.line(account(Connection.Online, SavedData(1L)), savedRows = true, label = "11:04"))
        // A room's saved rows while the account is live but not online: no time.
        assertEquals(SavedLine(null), SavedText.line(account(Connection.Offline), savedRows = true, label = "11:04"))
        assertEquals(SavedLine(null), SavedText.line(account(Connection.Offline, phase = AccountPhase.Suspended), savedRows = true, label = null))
        // Online, the room's page on its way: nothing to say; nothing saved at all: nothing.
        assertNull(SavedText.line(account(Connection.Online), savedRows = true, label = null))
        assertNull(SavedText.line(account(Connection.Offline), savedRows = false, label = null))
    }

    private fun key(kind: ErrorKind) = ErrorText.of(ErrorInfo(kind, null)).key

    private fun arg(text: LocalizedText, name: String): String? =
        (text.args.firstOrNull { it.name == name }?.value as? TextValue.Text)?.value
}
