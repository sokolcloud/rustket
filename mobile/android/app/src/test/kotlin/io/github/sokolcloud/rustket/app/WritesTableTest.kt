package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StorageFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Whether a write that failed may have happened all the same, against `mobile/rules/writes.json`,
 * the table it shares with the iPhone app (docs/mobile.md, "Rule tables"). Each write is asked
 * through what the app says of its failure, not through the rule behind it alone.
 */
class WritesTableTest {
    private val table by lazy { RuleTable("writes.json", "outcomes") }

    /** Every error by the word of its kind, with every value it can carry that a rule may look at. */
    private val errors: Map<String, List<FfiException>> = (
        listOf(
            FfiException.Internal("x"), FfiException.InvalidArgument("x"), FfiException.Unsupported("x"), FfiException.NotInitialized("x"),
            FfiException.InvalidUrl("x"), FfiException.Network("x"), FfiException.Timeout(), FfiException.Certificate("chat.example.com"),
            FfiException.Certificate(null), FfiException.Tls("x"), FfiException.NotRocketChat(), FfiException.RateLimited(null),
            FfiException.RateLimited(5_000u), FfiException.TwoFactorInvalid(), FfiException.Server("x"), FfiException.NoLoginInProgress(),
            FfiException.NotSignedIn(), FfiException.NotConnected(), FfiException.UnknownServer(), FfiException.UnknownRoom(),
            FfiException.ServerExists("s"), FfiException.EncryptionRequired(), FfiException.MessageTooLong(5_000u), FfiException.Cancelled(),
            FfiException.AccountStopped(), FfiException.CleartextNotAllowed("x"),
        ) + AuthRejection.entries.map { FfiException.Unauthorized(it) } +
            Refusal.entries.map { FfiException.Refused(it) } +
            StorageFailure.entries.map { FfiException.Storage(it) }
        ).groupBy { RuleTable.word(it.javaClass.simpleName) }

    private val room = OpenRoom("srv", "R")

    /** What the app says of each write that failed: whether it may have happened. */
    private val writes: Map<String, List<(Exception) -> Boolean>> = mapOf(
        "roomAction" to RoomAction.entries.map { a ->
            { e: Exception -> (DetailsRules.failure(e, a).key == "mobile.details.unknown_outcome").also { assertEquals("$a, $e", it, DetailsRules.unknownOutcome(e)) } }
        },
        "notifications" to listOf { e -> NotifyRules.failure(e).key == "mobile.room_notify.unsure" },
        "settings" to listOf(SettingsEdits(name = "x"), SettingsEdits(topic = "x")).map { edits ->
            { e: Exception -> SettingsRules.outcome(edits, e).kind == SaveOutcome.Kind.UNKNOWN }
        },
        "message" to listOf { e -> ActionText.ofWrite(e, null).key == "mobile.action.maybe_done" },
        "member" to MemberAction.entries.filter { it != MemberAction.BLOCK && it != MemberAction.UNBLOCK }.map { a ->
            { e: Exception -> MemberRules.outcome(a, "Sam", e).line.key == "mobile.member.may_have_happened" }
        },
        "block" to listOf(MemberAction.BLOCK, MemberAction.UNBLOCK).map { a ->
            { e: Exception -> MemberRules.blockOutcome(a, "Sam", null, e).line.key == "mobile.block.unknown" }
        },
        "report" to listOf(ReportTarget.Message(room, null, "m1"), ReportTarget.Author(room, null, "m1", "sam"), ReportTarget.User("u-sam", "sam")).map { about ->
            { e: Exception -> (ReportRules.end(about, e, sendable = true) as ReportEnd.Kept).said.unsure }
        },
        "status" to listOf(StatusWrite.Presence(PresenceStatus.BUSY), StatusWrite.Custom("c"), StatusWrite.Text("x"), StatusWrite.Keep).map { w ->
            { e: Exception -> StatusRules.errorText(w, e)!!.unsure }
        },
        "profile" to listOf(ProfileWrite.SAVE, ProfileWrite.AVATAR, ProfileWrite.RESET).map { w ->
            { e: Exception -> ProfileRules.errorText(w, e).unsure }
        },
    )

    private fun words(sealed: Class<*>): Set<String> =
        sealed.declaredClasses.filter { sealed.isAssignableFrom(it) }.map { RuleTable.word(it.simpleName) }.toSet()

    @Test
    fun theListHoldsEveryKindOfError() {
        assertEquals(words(ErrorKind::class.java), errors.keys)
        assertEquals(words(FfiException::class.java), errors.keys)
    }

    @Test
    fun whetherAFailedWriteMayHaveHappened() {
        val held = ArrayList<String>()
        table.run("outcomes") { case ->
            val word = case.text("write").also { held += it }
            val says = writes[word] ?: RuleTable.unknown("write", word)
            val wanted = listOf("maybe", "no").flatMap { outcome ->
                case.list(outcome).map { (it as? Json.Text ?: RuleTable.unknown(outcome, it)).value to outcome }
            }
            for ((kind, _) in wanted) if (kind !in errors) RuleTable.unknown("error", kind)
            assertEquals("$word: a kind of error twice", wanted.size, wanted.toMap().size)
            assertEquals("$word: every kind of error", errors.keys, wanted.toMap().keys)
            val given = errors.mapValues { (kind, all) ->
                val answers = all.flatMap { e -> says.map { it(e) } }.toSet()
                assertEquals("$word, $kind: the same whatever it carries", 1, answers.size)
                if (answers.single()) "maybe" else "no"
            }
            val differ = errors.keys.filter { wanted.toMap()[it] != given[it] }
            differ.associateWith { wanted.toMap()[it] } to differ.associateWith { given[it] }
        }
        assertEquals("every write once", writes.keys.sorted(), held.sorted())
    }

    /** An exception that is not the facade's (a panic in the core) tells nothing of the write. */
    @Test
    fun anExceptionOfAnotherKindSaysNothing() {
        for ((word, all) in writes) for (says in all) assertTrue(word, says(IllegalStateException("x")))
    }
}
