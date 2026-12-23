package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The rules of push notifications against `mobile/rules/push.json`, the table the iPhone's rules
 * are tested with too (docs/mobile.md, "Rule tables").
 */
class PushRuleTableTest {
    private val table by lazy { RuleTable("push.json", "wanted", "show", "target", "ask", "section") }

    private fun <T> run(list: String, check: (JsonMembers) -> Pair<T, T>) = table.run(list, check)

    private fun JsonMembers.boolOrNull(name: String): Boolean? = when (val v = value(name)) {
        is Json.Null -> null
        is Json.Bool -> v.value
        else -> RuleTable.unknown("\"$name\"", v)
    }

    private fun JsonMembers.texts(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown("text in \"$name\"", it)).value }

    private val phases = mapOf(
        "restoring" to AccountPhase.Restoring,
        "waitingForSecrets" to AccountPhase.WaitingForSecrets,
        "signedOut" to AccountPhase.SignedOut(null),
        "signedIn" to AccountPhase.SignedIn,
        "suspended" to AccountPhase.Suspended,
        "failed" to AccountPhase.Failed(ErrorInfo(ErrorKind.Internal, "x")),
    )

    @Test
    fun whetherATokenIsWanted() {
        val seen = mutableSetOf<String>()
        run("wanted") { case ->
            val of = case.texts("phases").also { seen += it }
                .map { phases[it] ?: RuleTable.unknown("phase", it) }
            val (on, allowed) = case.bool("switch") to case.bool("allowed")
            case.boolOrNull("wanted") to PushAccounts.wanted(on, { allowed }, { PushAccounts.signedIn(of) })
        }
        assertEquals("every phase has a case", phases.keys, seen)
    }

    private val kinds = mapOf(
        "message" to PushNoteKind.MESSAGE,
        "idOnly" to PushNoteKind.ID_ONLY,
        "plain" to PushNoteKind.PLAIN,
    )

    @Test
    fun whatIsShown() {
        val seen = mutableSetOf<Pair<String, Boolean>>()
        run("show") { case ->
            val kind = case.text("kind")
            val foreground = case.bool("foreground")
            seen += kind to foreground
            // In the background iOS itself shows what comes: its rule has no say there.
            assertEquals("\"ios\" of $kind", foreground, case.bool("ios"))
            val note = note(kinds[kind] ?: RuleTable.unknown("kind", kind))
            val shown = PushRules.decide(note, foreground, case.bool("switch"), several = false, at = 1, now = 1)
            case.bool("shows") to (shown != null)
        }
        assertEquals("every kind, in the foreground and not", kinds.keys.flatMap { listOf(it to true, it to false) }.toSet(), seen)
    }

    @Test
    fun whatATapOpens() = run("target") { case ->
        val given = PushTap.target(
            PushTap.ACTION,
            case.textOrNull("account"),
            case.textOrNull("room"),
            case.textOrNull("thread"),
            case.texts("accounts"),
        )
        val opens = when (val v = case.value("opens")) {
            is Json.Null -> null
            else -> JsonMembers(v, "\"opens\"").run {
                Triple(text("account"), textOrNull("room"), textOrNull("thread")).also { end() }
            }
        }
        opens to given?.let { Triple(it.accountId, it.roomId, it.threadId) }
    }

    @Test
    fun whenThePermissionIsAskedFor() = run("ask") { case ->
        // Android knows only "given" and "not given"; whether it asked is the app's own note.
        val mayAsk = when (val system = case.text("system")) {
            "never", "denied" -> true
            "granted" -> false
            else -> RuleTable.unknown("system", system)
        }
        case.bool("asks") to PermissionRules.askAfterSignIn(
            case.bool("switch"),
            mayAsk,
            case.bool("asked"),
            termsPending = !case.bool("terms"),
        )
    }

    private val statuses = mapOf(
        "noToken" to PushStatus.NO_TOKEN,
        "serverOff" to PushStatus.SERVER_OFF,
        "officialGateway" to PushStatus.OFFICIAL_GATEWAY,
        "waiting" to PushStatus.WAITING,
        "registered" to PushStatus.REGISTERED,
        "failed" to PushStatus.FAILED,
    )

    @Test
    fun whatTheSettingsSay() {
        val seen = mutableSetOf<String>()
        run("section") { case ->
            val status = case.text("status").also { seen += it }
            val push = PushState(statuses[status] ?: RuleTable.unknown("status", status), case.boolOrNull("officialGateway"))
            val section = PushSettingsRules.section(
                configured = true,
                on = case.bool("switch"),
                allowed = case.bool("allowed"),
                accounts = listOf(PushAccount("a1", "Work", push)),
            )
            val account = section.accounts.single()
            case.texts("lines") to listOfNotNull(section.blocked, account.state, account.gatewayNote).map { it.key }
        }
        assertEquals("every status has a case", statuses.keys, seen)
        assertEquals("as many as the facade has", PushStatus.entries.toSet(), statuses.values.toSet())
    }
}
