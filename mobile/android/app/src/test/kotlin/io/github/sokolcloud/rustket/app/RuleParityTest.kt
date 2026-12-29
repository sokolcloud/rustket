package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.ffi.StatusLine as RustLine
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.linkRoom
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * The app's error sentences ([ErrorText]) and its lines about the connection ([StatusText]) say
 * what the ones say that the iOS app takes from Rust (`crates/rustket-ffi/src/sentences.rs`);
 * [RoomRequestRules] reads a link's path as the facade's `link_room` does.
 */
class RuleParityTest {
    @Before
    fun needsHostLibrary() = HostLibrary.assume()

    // A real reason holds no control character (`log_safe` escapes them); on those the two
    // languages do not agree what a blank is.
    private val reasons = listOf(
        null, "", "   ", "\t\n", "\u00a0", "why", " why ", "the server failed (HTTP 500)", "the server failed (HTTP 503)",
        "(HTTP 404)", "(HTTP 50)", "(HTTP 5x3)", "(HTTP 503) ", "(HTTP 503)\n", "HTTP 503)",
    )

    private val waits: List<ULong?> = listOf(
        null, 0u, 1u, 999u, 1_000u, 1_001u, 119_000u, 119_001u, 120_000u, 120_001u, 86_400_000u,
        Long.MAX_VALUE.toULong(), Long.MAX_VALUE.toULong() + 1u, ULong.MAX_VALUE,
    )

    private val kinds: List<ErrorKind> = listOf(
        ErrorKind.Internal, ErrorKind.InvalidArgument, ErrorKind.Unsupported, ErrorKind.NotInitialized,
        ErrorKind.InvalidUrl, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Certificate("chat.example.com"),
        ErrorKind.Certificate(""), ErrorKind.Certificate(null), ErrorKind.Tls, ErrorKind.NotRocketChat,
        ErrorKind.TwoFactorInvalid, ErrorKind.Server, ErrorKind.NoLoginInProgress, ErrorKind.NotSignedIn,
        ErrorKind.NotConnected, ErrorKind.UnknownServer, ErrorKind.UnknownRoom, ErrorKind.ServerExists("s1"),
        ErrorKind.EncryptionRequired, ErrorKind.MessageTooLong(5000u), ErrorKind.Cancelled, ErrorKind.AccountStopped,
        ErrorKind.CleartextNotAllowed,
    ) + waits.map { ErrorKind.RateLimited(it) } +
        AuthRejection.entries.map { ErrorKind.Unauthorized(it) } +
        Refusal.entries.map { ErrorKind.Refused(it) } +
        StorageFailure.entries.map { ErrorKind.Storage(it) }

    private val thrown: List<FfiException> = listOf(
        FfiException.Internal("r"), FfiException.InvalidArgument("r"), FfiException.Unsupported("r"),
        FfiException.NotInitialized("r"), FfiException.InvalidUrl("r"), FfiException.Network("r"),
        FfiException.Timeout(), FfiException.Certificate("h"), FfiException.Certificate(null), FfiException.Tls("r"),
        FfiException.NotRocketChat(), FfiException.TwoFactorInvalid(), FfiException.Server("r"), FfiException.Server(""),
        FfiException.NoLoginInProgress(), FfiException.NotSignedIn(), FfiException.NotConnected(),
        FfiException.UnknownServer(), FfiException.UnknownRoom(), FfiException.ServerExists("s"),
        FfiException.EncryptionRequired(), FfiException.MessageTooLong(10u), FfiException.Cancelled(),
        FfiException.AccountStopped(), FfiException.CleartextNotAllowed("r"),
    ) + waits.map { FfiException.RateLimited(it) } +
        AuthRejection.entries.map { FfiException.Unauthorized(it) } +
        Refusal.entries.map { FfiException.Refused(it) } +
        StorageFailure.entries.map { FfiException.Storage(it) }

    /** The names of the cases of a sealed class of the bindings. */
    private fun cases(sealed: Class<*>): Set<String> =
        sealed.declaredClasses.filter { sealed.isAssignableFrom(it) }.map { it.simpleName }.toSet()

    @Test
    fun theListsHoldEveryCase() {
        assertEquals(cases(ErrorKind::class.java), kinds.map { it.javaClass.simpleName }.toSet())
        assertEquals(cases(FfiException::class.java), thrown.map { it.javaClass.simpleName }.toSet())
    }

    @Test
    fun bothTablesSayTheSame() {
        for (kind in kinds) {
            for (reason in reasons) {
                val info = ErrorInfo(kind, reason)
                assertEquals("$info", ErrorText.of(info), info.text())
                assertEquals("$info", ErrorText.unsent(info), info.unsentText())
                assertEquals("$info", ErrorText.worthTelling(info), info.worthTelling())
                assertEquals("$info", ErrorText.transient(info), info.transient())
            }
        }
    }

    @Test
    fun aThrownErrorBecomesTheSameValue() {
        for (e in thrown) assertEquals(ErrorText.info(e), e.info())
    }

    @Test
    fun bothSayWhetherAWriteMayHaveHappened() {
        for (kind in kinds) {
            for (reason in reasons) {
                val info = ErrorInfo(kind, reason)
                assertEquals("$info", info.mayHaveHappened(), WriteRules.mayHaveHappened(info))
            }
        }
        for (e in thrown) assertEquals("$e", e.mayHaveHappened(), WriteRules.mayHaveHappened(e))
        assertTrue("not the facade's: not known", WriteRules.mayHaveHappened(IllegalStateException("x")))
    }

    /** A text with its arguments by name, nested ones too: the app passes them in an order of its own. */
    private data class Said(val key: String, val args: Map<String, Any>)

    private fun said(text: LocalizedText): Said = Said(
        text.key,
        text.args.associate { arg ->
            arg.name to when (val v = arg.value) {
                is TextValue.Text -> v.value
                is TextValue.Count -> v.value
                is TextValue.Localized -> said(v.value)
            }
        }.also { assertEquals("${text.key}: a name twice", text.args.size, it.size) },
    )

    private fun line(l: StatusLine?) = l?.let { listOf(said(it.text), it.textRoom?.let(::said), it.detail?.let(::said), it.retry) }

    private fun line(l: RustLine?) = l?.let { listOf(said(it.text), it.textRoom?.let(::said), it.detail?.let(::said), it.retry) }

    private val retries: List<ULong> =
        listOf(0u, 1u, 999u, 1_000u, 1_001u, Long.MAX_VALUE.toULong(), Long.MAX_VALUE.toULong() + 1u, ULong.MAX_VALUE)

    /** Before, at, inside and past the end of [retry]. */
    private fun elapsed(retry: ULong?): List<Long> {
        val end = (retry ?: 0u).coerceAtMost(Long.MAX_VALUE.toULong()).toLong()
        val around = listOf(end / 2, end - 1, end).filter { it >= 0 } + listOfNotNull((end + 1).takeIf { end < Long.MAX_VALUE })
        return (listOf(Long.MIN_VALUE, -1L, 0L, 1L, Long.MAX_VALUE) + around).distinct()
    }

    private val errors: List<ErrorInfo> = kinds.map { ErrorInfo(it, null) } + ErrorInfo(ErrorKind.Server, "why")

    @Test
    fun bothSayTheSameOfTheConnection() {
        val lost = (0u..3u).flatMap { attempt ->
            (listOf(null) + errors).flatMap { why -> (listOf(null) + retries).map { Connection.Reconnecting(attempt, it, why) } }
        }
        val connections = listOf(Connection.Offline, Connection.Connecting, Connection.Online) + lost + errors.map { Connection.Failed(it) }
        assertEquals(cases(Connection::class.java), connections.map { it.javaClass.simpleName }.toSet())
        for (connection in connections) {
            for (ms in elapsed((connection as? Connection.Reconnecting)?.retryInMs)) {
                for ((phase, suspended) in listOf(AccountPhase.SignedIn to false, AccountPhase.Suspended to true)) {
                    assertEquals(
                        "$connection, $phase, $ms",
                        line(StatusText.connection(phase, connection, ms)),
                        line(connection.line(suspended, ms)),
                    )
                }
            }
        }
    }

    @Test
    fun bothSayTheSameOfTheSync() {
        val syncs = listOf(SyncStatus.Idle, SyncStatus.Loading) +
            (0u..3u).flatMap { attempt -> errors.flatMap { why -> retries.map { SyncStatus.Retrying(attempt, it, why) } } }
        assertEquals(cases(SyncStatus::class.java), syncs.map { it.javaClass.simpleName }.toSet())
        val connections = listOf(
            Connection.Offline, Connection.Connecting, Connection.Online,
            Connection.Reconnecting(2u, 1u, null), Connection.Failed(errors.first()),
        )
        assertEquals(cases(Connection::class.java), connections.map { it.javaClass.simpleName }.toSet())
        for (sync in syncs) {
            for (ms in elapsed((sync as? SyncStatus.Retrying)?.retryInMs)) {
                for (connection in connections) {
                    assertEquals(
                        "$sync, $connection, $ms",
                        line(StatusText.sync(sync, connection, ms)),
                        line(sync.line(connection is Connection.Online, ms)),
                    )
                }
            }
        }
    }

    @Test
    fun bothSayTheSameOfASignOut() {
        for (reason in SignedOutReason.entries) assertEquals("$reason", said(StatusText.signedOut(reason)!!), said(reason.text()))
    }

    /**
     * Not compared: an emoji beside an escape, which [percentDecode] takes apart and the facade
     * keeps, and an encoded half of a surrogate pair (one replacement character here, three there).
     * The facade's limits, which the app does not have, are in [onlyTheFacadeLimitsAPath].
     */
    @Test
    fun bothReadTheRoomOfAPathAlike() {
        val paths = listOf(
            "", "/", "?", "channel", "channel/", "channel//x", "//channel/x", "/group/a%20b/", "group/x?msg=abc", "group/x/?msg=abc",
            "group/news/some/more", "channel/%D1%82%D0%B5%D1%81%D1%82", "channel/тест", "channel/т%20т", "direct/bob", "direct/",
            "livechat/x", "Channel/x", "/x", "channel/%zz", "channel/%-1x", "channel/%+f", "channel/%", "channel/%4", "channel/%%41",
            "channel/100%", "channel/a+b", "channel/a&b=c", "channel/a%2Fb", "channel/%2F", "channel/%3Fx", "channel/#", "channel/#x",
            "channel/%23x", "channel/%FF", "channel/a%FFb", "channel/%D1", "channel/%E2%82x", "channel/%F0%9F%98%80", "channel/%20",
            "channel/ ", "group/\u202Ex", "channel?x/y", "channel/x?a?b",
        )
        for (path in paths) {
            val room = linkRoom(path)
            assertEquals(path, RoomRequestRules.nameOf(path), room?.name)
            val target = room?.target?.let { (it as RoomTarget.Name).name }
            assertEquals(path, RoomRequestRules.target(RoomRequest("s1", null, path))?.let { (it as AppTarget.Name).name }, target)
        }
    }

    /** `docs/mobile.md`, The room list, names these differences. */
    @Test
    fun onlyTheFacadeLimitsAPath() {
        fun target(path: String) = RoomRequestRules.target(RoomRequest("s1", null, path))
        val longest = "a".repeat(255)
        assertEquals(RoomTarget.Name(longest), linkRoom("group/$longest")?.target)
        val name = "${longest}a"
        assertEquals(name, linkRoom("group/$name")?.name)
        assertNull(linkRoom("group/$name")?.target)
        assertNotNull(target("group/$name"))
        val path = "group/x?" + "a".repeat(8 * 1024)
        assertNull(linkRoom(path))
        assertEquals("x", RoomRequestRules.nameOf(path))
        assertNotNull(target(path))
    }
}
