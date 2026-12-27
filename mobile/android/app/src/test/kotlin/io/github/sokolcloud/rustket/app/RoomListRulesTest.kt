package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.UnsentMark
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The rules of the room list against `mobile/rules/room-list.json`, the table the iPhone's
 * rules are tested with too (docs/mobile.md, "Rule tables").
 */
class RoomListRulesTest {
    private val table by lazy { RuleTable("room-list.json", "content", "strip", "time", "link", "typed") }

    private fun <T> run(list: String, check: (JsonMembers) -> Pair<T, T>) = table.run(list, check)

    @Test
    fun whatTheListAreaShows() {
        val words = setOf("searching", "loading", "rooms", "nothingFound", "noRooms")
        run("content") { case ->
            val rooms = Array(case.long("rooms").toInt()) { row("R$it") }
            val sections = if (rooms.isEmpty()) emptyArray() else arrayOf(section("channels", *rooms))
            val list = snapshot(case.long("revision").toULong(), case.text("filter"), *sections, loaded = case.bool("loaded"))
            val shows = case.text("shows").also { if (it !in words) RuleTable.unknown("content", it) }
            shows to when (ListRules.content(RoomListView.of(list, emptySet()), case.text("wanted"))) {
                is ListContent.Searching -> "searching"
                is ListContent.Loading -> "loading"
                is ListContent.Rooms -> "rooms"
                is ListContent.NothingFound -> "nothingFound"
                is ListContent.NoRooms -> "noRooms"
            }
        }
    }

    @Test
    fun whichMarkOfWhatWasTypedShows() = run("typed") { case ->
        val unsent = when (val word = case.textOrNull("unsent")) {
            null -> null
            "waiting" -> UnsentMark.WAITING
            "failed" -> UnsentMark.FAILED
            else -> RuleTable.unknown("unsent", word)
        }
        val shows = when (val word = case.textOrNull("shows")) {
            null -> null
            "notSent" -> RowMark.NOT_SENT
            "waiting" -> RowMark.WAITING
            "draft" -> RowMark.DRAFT
            else -> RuleTable.unknown("mark", word)
        }
        listOfNotNull(shows) to RowRules.look(row("r", draft = case.bool("draft")).copy(unsent = unsent)).marks
    }

    private fun reason(word: String): ErrorInfo = ErrorInfo(
        when (word) {
            "network" -> ErrorKind.Network
            "timeout" -> ErrorKind.Timeout
            "tls" -> ErrorKind.Tls
            else -> RuleTable.unknown("reason", word)
        },
        null,
    )

    private fun connection(json: Json): Connection {
        if (json is Json.Text) {
            return when (json.value) {
                "offline" -> Connection.Offline
                "connecting" -> Connection.Connecting
                "online" -> Connection.Online
                else -> RuleTable.unknown("connection", json.value)
            }
        }
        val (word, value) = RuleTable.tagged(json, "connection")
        return when (word) {
            "failed" -> Connection.Failed(reason((value as? Json.Text ?: RuleTable.unknown("reason", value)).value))
            "reconnecting" -> JsonMembers(value, word).run {
                Connection.Reconnecting(long("attempt").toUInt(), longOrNull("retryInMs")?.toULong(), textOrNull("reason")?.let(::reason))
                    .also { end() }
            }
            else -> RuleTable.unknown("connection", word)
        }
    }

    private fun sync(json: Json): SyncStatus {
        if (json is Json.Text) {
            return when (json.value) {
                "idle" -> SyncStatus.Idle
                "loading" -> SyncStatus.Loading
                else -> RuleTable.unknown("sync", json.value)
            }
        }
        val (word, value) = RuleTable.tagged(json, "sync")
        if (word != "retrying") RuleTable.unknown("sync", word)
        return JsonMembers(value, word).run {
            SyncStatus.Retrying(long("attempt").toUInt(), long("retryInMs").toULong(), reason(text("reason"))).also { end() }
        }
    }

    private fun phase(word: String): AccountPhase = when (word) {
        "signedIn" -> AccountPhase.SignedIn
        "suspended" -> AccountPhase.Suspended
        else -> RuleTable.unknown("phase", word)
    }

    private fun saved(json: Json): SavedLine? =
        if (json is Json.Null) null else JsonMembers(json, "saved").run { SavedLine(textOrNull("time")).also { end() } }

    private data class Line(val key: String, val detail: String?, val retry: Boolean)

    @Test
    fun whenTheStripShowsAndWhatItSays() = run("strip") { case ->
        val state = AccountSnapshot(
            1u, "s1", phase(case.text("phase")), connection(case.value("connection")), sync(case.value("sync")), null, null,
            Abilities(false, false, false, false, false), null, Encryption.Off,
            push = PushState(PushStatus.NO_TOKEN, null),
        )
        val saved = saved(case.value("saved"))
        val lines = ListRules.strip(state, case.long("elapsedMs"), saved)
        // The saved time stands in the line that has a place for it.
        lines.flatMap { it.text.args }.filter { it.name == "time" }.forEach { assertEquals(TextValue.Text(saved!!.time!!), it.value) }
        val wanted = case.list("lines").mapIndexed { i, json ->
            JsonMembers(json, "lines[$i]").run { Line(text("key"), textOrNull("detail"), bool("retry")).also { end() } }
        }
        (case.long("delayMs") to wanted) to
            (ListRules.stripDelayMs(state, saved) to lines.map { Line(it.text.key, it.detail?.key, it.retry) })
    }

    /** Every phase with every connection, kind of saved data, and a sync that is idle or waits. */
    @Test
    fun theStripsCasesHoldEveryCombination() {
        val wanted = listOf("signedIn", "suspended").flatMap { phase ->
            listOf("offline", "connecting", "online", "reconnecting 1", "reconnecting 2", "trying 1", "trying 2", "failed").flatMap { connection ->
                listOf("nothing saved", "saved", "saved with a time").flatMap { saved ->
                    listOf("idle", "retrying").map { sync -> listOf(phase, connection, saved, sync) }
                }
            }
        }
        val held = table.cases("strip").map { case ->
            val connection = when (val c = connection(case.members.value("connection"))) {
                is Connection.Offline -> "offline"
                is Connection.Connecting -> "connecting"
                is Connection.Online -> "online"
                is Connection.Reconnecting -> "${if (c.retryInMs == null) "trying" else "reconnecting"} ${c.attempt}"
                is Connection.Failed -> "failed"
            }
            val saved = saved(case.members.value("saved"))
            listOf(
                case.members.text("phase"),
                connection,
                if (saved == null) "nothing saved" else if (saved.time == null) "saved" else "saved with a time",
                when (sync(case.members.value("sync"))) {
                    is SyncStatus.Idle -> "idle"
                    is SyncStatus.Loading -> "loading"
                    is SyncStatus.Retrying -> "retrying"
                },
            )
        }
        assertEquals(emptyList<List<String>>(), wanted - held.toSet())
    }

    @Test
    fun howARoomsTimeIsShown() {
        val words = setOf("time", "yesterday", "dayMonth", "full") + (0..6).map { "weekday_$it" }
        run("time") { case ->
            val at = RuleTable.moment(case.text("at"))
            val now = RuleTable.moment(case.text("now"))
            val zone = ZoneId.of(case.text("zone"))
            val shows = case.text("shows").also { if (it !in words) RuleTable.unknown("form of a time", it) }
            // The phone's hour setting chooses between the two patterns of a time of day only.
            val given = listOf(true, false).map { is24Hour ->
                val time = RoomTime(zone, is24Hour) { skeleton ->
                    { ms ->
                        assertEquals("the time given to the formatter", at, ms)
                        when (skeleton) {
                            "Hm" -> if (is24Hour) "time" else skeleton
                            "hm" -> if (is24Hour) skeleton else "time"
                            "MMMd" -> "dayMonth"
                            "yMMMd" -> "full"
                            else -> skeleton
                        }
                    }
                }
                word(time.format(at, now))
            }
            listOf(shows, shows) to given
        }
    }

    private fun kind(word: String): RoomKind = when (word) {
        "channel" -> RoomKind.Channel
        "private" -> RoomKind.Private
        "direct" -> RoomKind.Direct
        "groupDirect" -> RoomKind.GroupDirect
        "discussion" -> RoomKind.Discussion
        "team" -> RoomKind.Team(false)
        "omnichannel" -> RoomKind.Omnichannel
        else -> RuleTable.unknown("kind", word)
    }

    private fun word(shown: LocalizedText): String =
        if (shown.key == "mobile.text") (shown.args.single().value as TextValue.Text).value else shown.key.removePrefix("app.")

    @Test
    fun whatALinkToARoomDoes() = run("link") { case ->
        val rows = case.list("rows").mapIndexed { i, json ->
            JsonMembers(json, "rows[$i]").run { row(text("rid"), name = text("name"), roomName = text("roomName"), kind = kind(text("kind"))).also { end() } }
        }
        val request = RoomRequest("s1", case.textOrNull("rid"), case.textOrNull("path"))
        val list = snapshot(1u, case.text("filter"), section("channels", *rows.toTypedArray()), loaded = case.bool("loaded"))
        val then = when (val json = case.value("then")) {
            Json.Text("wait") -> RoomRequestDecision.Wait
            Json.Text("notFound") -> RoomRequestDecision.NotFound
            else -> {
                val (word, rid) = RuleTable.tagged(json, "decision")
                if (word != "open") RuleTable.unknown("decision", word)
                RoomRequestDecision.Open((rid as? Json.Text ?: RuleTable.unknown("room", rid)).value)
            }
        }
        then to RoomRequestRules.decide(request, RoomListView.of(list, emptySet()), case.bool("signedIn"))
    }
}
