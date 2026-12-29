package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The rules of writing a message against `mobile/rules/composer.json`, the table the iPhone's
 * rules are tested with too (docs/mobile.md, "Rule tables").
 */
class ComposerRulesTest {
    private val table by lazy { RuleTable("composer.json", "back", "excerpt", "quotes", "older", "failure") }

    private fun <T> run(list: String, check: (JsonMembers) -> Pair<T, T>) = table.run(list, check)

    private val reason = text("app.error")

    private fun ids(members: JsonMembers, name: String): List<String> =
        members.list(name).map { (it as? Json.Text ?: RuleTable.unknown("id in \"$name\"", it)).value }

    /** A composer whose send of [text] is under way. */
    private fun sending(text: String, quotes: List<String> = emptyList()) = Composer().apply {
        quote(quotes)
        type(text)
        if (begin(SendAvailability.Allowed) == null) RuleTable.unknown("text to send", text)
    }

    private fun Composer.quote(ids: List<String>) =
        ids.forEach { assertTrue("a place for the quote $it", addQuote(QuoteDraft(it, "bob", "text"))) }

    @Test
    fun whatStandsInTheFieldAfterARefusal() = run("back") { case ->
        val composer = sending(case.text("taken"))
        composer.type(case.text("typed"))
        composer.refused(reason)
        case.text("text") to composer.state.value.text
    }

    @Test
    fun howMuchOfAMessageAQuoteShows() = run("excerpt") { case ->
        val line = case.text("line")
        if (line.any { it.isISOControl() && it != '\t' }) RuleTable.unknown("control character in the line", line)
        val row = message("m", 1, body = rich(block(BlockKind.Paragraph, 0, span(line))))
        case.text("shown") to ReplyRules.draft(row, MessageModels.of(row, null)).excerpt
    }

    @Test
    fun whatIsQuotedAfterARefusal() = run("quotes") { case ->
        val composer = sending("text", ids(case, "sent"))
        composer.quote(ids(case, "since"))
        composer.refused(reason)
        ids(case, "quotes") to composer.state.value.quotes.map { it.id }
    }

    @Test
    fun whetherAQuoteNeedsOlderPages() = run("older") { case ->
        val quotedIds = ids(case, "ids")
        val at = case.list("at").map {
            if (it is Json.Null) null else (it as? Json.Number)?.text?.toLongOrNull() ?: RuleTable.unknown("time in \"at\"", it)
        }
        if (at.size != quotedIds.size) RuleTable.unknown("number of times", at.size)
        val quoted = quotedIds.zip(at) { id, ts -> QuoteDraft(id, "bob", "text", ts) }
        // The rows' own times say nothing: they are far below every time of the table.
        val rows = ids(case, "rows").mapIndexed { i, id -> message(id, i.toLong()) }
        val snapshot = timeline(
            *rows.toTypedArray(),
            more = case.bool("hasMoreBefore"),
            error = ErrorInfo(ErrorKind.Network, null).takeIf { case.bool("failed") },
            from = case.longOrNull("loadedFrom"),
        )
        val wanted = case.bool("needsOlder") to case.bool("notLoaded")
        wanted to (QuoteRules.needsOlder(snapshot, quoted) to QuoteRules.notLoaded(snapshot, quoted))
    }

    /** Every error a row or a call can carry, by the table's words, without further detail. */
    private val kinds: Map<String, ErrorKind> = mapOf(
        "internal" to ErrorKind.Internal,
        "invalidArgument" to ErrorKind.InvalidArgument,
        "unsupported" to ErrorKind.Unsupported,
        "notInitialized" to ErrorKind.NotInitialized,
        "invalidUrl" to ErrorKind.InvalidUrl,
        "network" to ErrorKind.Network,
        "timeout" to ErrorKind.Timeout,
        "certificate" to ErrorKind.Certificate(null),
        "tls" to ErrorKind.Tls,
        "notRocketChat" to ErrorKind.NotRocketChat,
        "rateLimited" to ErrorKind.RateLimited(null),
        "unauthorized" to ErrorKind.Unauthorized(AuthRejection.OTHER),
        "twoFactorInvalid" to ErrorKind.TwoFactorInvalid,
        "server" to ErrorKind.Server,
        "noLoginInProgress" to ErrorKind.NoLoginInProgress,
        "unknownServer" to ErrorKind.UnknownServer,
        "serverExists" to ErrorKind.ServerExists("S"),
        "encryptionRequired" to ErrorKind.EncryptionRequired,
        "messageTooLong" to ErrorKind.MessageTooLong(5000u),
        "cancelled" to ErrorKind.Cancelled,
        "accountStopped" to ErrorKind.AccountStopped,
        "cleartextNotAllowed" to ErrorKind.CleartextNotAllowed,
        "storage" to ErrorKind.Storage(StorageFailure.OTHER),
    )

    /** `ROOM_NOT_WRITABLE` as the table writes it: `roomNotWritable`. */
    private fun word(name: String): String =
        name.split('_').joinToString("") { it.lowercase().replaceFirstChar(Char::uppercase) }.replaceFirstChar(Char::lowercase)

    private val refusals = Refusal.entries.associateBy { word(it.name) }

    private val sends: Map<String, SendAvailability> = mapOf(
        "allowed" to SendAvailability.Allowed,
        "notJoined" to SendAvailability.NotJoined,
        "archived" to SendAvailability.Archived,
        "muted" to SendAvailability.Muted,
        "readOnly" to SendAvailability.ReadOnly,
        "youBlocked" to SendAvailability.YouBlocked,
        "blockedByPartner" to SendAvailability.BlockedByPartner,
    )

    private val blocks = EncryptionBlock.entries.associateBy { word(it.name) }

    private val reasons = UnencryptedReason.entries.associateBy { word(it.name) }

    private fun send(json: Json): SendAvailability? = when (json) {
        is Json.Null -> null
        is Json.Text -> sends[json.value] ?: RuleTable.unknown("send", json.value)
        else -> {
            val (word, block) = RuleTable.tagged(json, "send")
            val value = (block as? Json.Text)?.value
            when (word) {
                "encryptionRequired" -> SendAvailability.EncryptionRequired(blocks[value] ?: RuleTable.unknown("block", block))
                "askUnencrypted" -> SendAvailability.AskUnencrypted(reasons[value] ?: RuleTable.unknown("reason", block), keyLocked = false)
                else -> RuleTable.unknown("send", word)
            }
        }
    }

    private data class Failure(val kind: ErrorKind, val send: SendAvailability?, val quoting: Boolean, val notLoaded: Boolean)

    private fun failure(case: JsonMembers): Failure {
        val word = case.text("kind")
        val refusal = case.textOrNull("refusal")
        if ((word == "refused") != (refusal != null)) RuleTable.unknown("refusal of \"$word\"", refusal)
        val kind = if (refusal != null) {
            ErrorKind.Refused(refusals[refusal] ?: RuleTable.unknown("refusal", refusal))
        } else {
            kinds[word] ?: RuleTable.unknown("kind", word)
        }
        val quoting = case.bool("quoting")
        // The iPhone has no commands yet.
        if (refusal == "commandNotSent" && quoting) RuleTable.unknown("command with quotes", word)
        return Failure(kind, send(case.value("send")), quoting, case.bool("notLoaded"))
    }

    @Test
    fun whyAMessageWasNotSent() = run("failure") { case ->
        val f = failure(case)
        // A server error's reason, a fixed English text of the facade, is not shown in a room.
        val info = ErrorInfo(f.kind, "HTTP 500".takeIf { f.kind == ErrorKind.Server })
        case.text("key") to SendText.failure(info, f.send, f.quoting, f.notLoaded).key
    }

    /** Every kind, refusal and answer of the header, and every way a quote can be told of. */
    @Test
    fun theFailuresHoldEveryWord() {
        val held = table.cases("failure").map { failure(it.members) }
        // The names of the cases of a sealed class of the bindings.
        fun names(sealed: Class<*>) =
            sealed.declaredClasses.filter { sealed.isAssignableFrom(it) }.map { it.simpleName }.toSet()
        // The two apps' sentences differ for these.
        val apart = setOf("NotConnected", "NotSignedIn", "UnknownRoom")
        assertEquals(names(ErrorKind::class.java) - apart, held.map { it.kind.javaClass.simpleName }.toSet())
        // Only an edit is refused so, never a send; the iPhone's words of the table do not have it.
        assertEquals(refusals.values.toSet() - Refusal.CATCHING_UP, held.mapNotNull { (it.kind as? ErrorKind.Refused)?.refusal }.toSet())
        assertEquals(
            names(SendAvailability::class.java),
            (sends.values + SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED) + SendAvailability.AskUnencrypted(UnencryptedReason.ROOM_OFF, false)).map { it.javaClass.simpleName }.toSet(),
        )
        val everySend = sends.values + blocks.values.map { SendAvailability.EncryptionRequired(it) } +
            reasons.values.map { SendAvailability.AskUnencrypted(it, keyLocked = false) } + null
        for (kind in listOf(ErrorKind.EncryptionRequired, ErrorKind.Refused(Refusal.ROOM_NOT_WRITABLE))) {
            assertEquals("$kind", everySend.toSet(), held.filter { it.kind == kind }.map { it.send }.toSet())
        }
        val both = listOf(false, true)
        assertEquals(
            both.flatMap { quoting -> both.map { quoting to it } }.toSet(),
            held.filter { it.kind == ErrorKind.InvalidArgument }.map { it.quoting to it.notLoaded }.toSet(),
        )
    }
}
