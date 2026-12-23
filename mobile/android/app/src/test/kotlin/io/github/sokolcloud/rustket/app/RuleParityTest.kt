package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StorageFailure
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test

/**
 * The app's error sentences ([ErrorText]) and the ones the iOS app takes from Rust
 * (`crates/rustket-ffi/src/sentences.rs`) are the same table.
 */
class RuleParityTest {
    @Before
    fun needsHostLibrary() = HostLibrary.assume()

    // A real reason holds no control character (`log_safe` escapes them); on those the two
    // languages do not agree what a blank is.
    private val reasons = listOf(null, "", "   ", "\t\n", "\u00a0", "why", " why ")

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
                assertEquals("$info", ErrorText.worthTelling(info), info.worthTelling())
            }
        }
    }

    @Test
    fun aThrownErrorBecomesTheSameValue() {
        for (e in thrown) assertEquals(ErrorText.info(e), e.info())
    }
}
