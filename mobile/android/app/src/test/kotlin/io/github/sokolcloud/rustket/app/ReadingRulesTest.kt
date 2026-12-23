package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomReading
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The rules of reading a room against `mobile/rules/reading.json`, the table the iPhone's rules
 * are tested with too (docs/mobile.md, "Rule tables").
 */
class ReadingRulesTest {
    private val table by lazy { RuleTable("reading.json", "visible", "bar", "jump", "below", "top", "lines", "opens") }

    private fun <T> run(list: String, check: (JsonMembers) -> Pair<T, T>) = table.run(list, check)

    private val error = ErrorInfo(ErrorKind.Network, null)

    private fun texts(members: JsonMembers, name: String): List<String> =
        members.list(name).map { (it as? Json.Text ?: RuleTable.unknown("text in \"$name\"", it)).value }

    @Test
    fun whichRowsAreOnScreen() = run("visible") { case ->
        val top = case.long("top").toInt()
        val bottom = case.long("bottom").toInt()
        // Android halves whole pixels: an odd length would hold its rounding, not the rule.
        fun even(length: Int) = length.also { if (it % 2 != 0) RuleTable.unknown("odd length", it) }
        even(bottom - top)
        // A line without an id is a day, the divider or the top: the same answer for each.
        val others = listOf("top", "d:2026-12-21", "unread:a")
        val lines = case.list("lines").mapIndexed { i, json ->
            JsonMembers(json, "lines[$i]").run {
                Triple(textOrNull("id"), long("y").toInt(), even(long("height").toInt())).also { end() }
            }
        }
        val shown = texts(case, "shown")
        others.map { shown } to others.map { other ->
            val laidOut = lines.map { (id, y, height) -> LaidOut(id?.let(TimelineItem::messageKey) ?: other, y, height) }
            VisibleRows.of(laidOut, top, bottom) { false }.map { it.id }
        }
    }

    private fun kind(word: String): RoomKind = when (word) {
        "channel" -> RoomKind.Channel
        "private" -> RoomKind.Private
        "direct" -> RoomKind.Direct
        "groupDirect" -> RoomKind.GroupDirect
        "discussion" -> RoomKind.Discussion
        "team" -> RoomKind.Team(private = false)
        "omnichannel" -> RoomKind.Omnichannel
        else -> RuleTable.unknown("kind", word)
    }

    private fun reading(word: String): RoomReading = when (word) {
        "notWaiting" -> RoomReading.NOT_WAITING
        "firstUnread" -> RoomReading.FIRST_UNREAD
        "olderMessages" -> RoomReading.OLDER_MESSAGES
        "catchingUp" -> RoomReading.CATCHING_UP
        "askingServer" -> RoomReading.ASKING_SERVER
        else -> RuleTable.unknown("reading", word)
    }

    @Test
    fun whenTheUnreadBarShowsAndWhatItSays() = run("bar") { case ->
        val count = case.long("count")
        val indicator = Indicator(count.toULong(), null, dot = false, highlighted = true, marked = true)
        val row = case.textOrNull("kind")?.let { row("R", kind = kind(it), indicator = indicator) }
        if (row == null && count != 0L) RuleTable.unknown("count without a row", count)
        val snapshot = timeline(
            message("a", 1), message("b", 2),
            loading = case.bool("loadingBefore"),
            loaded = case.bool("firstPageLoaded"),
            saved = case.bool("savedRows"),
            reading = reading(case.text("reading")),
            firstUnread = if (case.bool("hasFirst")) "a" else null,
        )
        val shows = when (val json = case.value("shows")) {
            is Json.Null -> null
            else -> JsonMembers(json, "shows").run { UnreadBar(longOrNull("count"), bool("canJump")).also { end() } }
        }
        shows to UnreadBarRules.bar(
            row,
            snapshot,
            visible = case.bool("visible"),
            firstBelow = case.bool("firstBelow"),
            firstShown = case.bool("firstShown"),
            waitedLong = case.bool("waitedLong"),
        )
    }

    /** Every reading with every place of the first unread row and length of the wait, in a loaded room on screen. */
    @Test
    fun theBarsCasesHoldEveryCombination() {
        val both = listOf(false, true)
        val wanted = listOf("channel", "direct").flatMap { kind ->
            RoomReading.entries.flatMap { reading ->
                both.flatMap { below -> both.flatMap { shown -> both.map { long -> listOf(kind, reading, below, shown, long) } } }
            }
        }
        val held = table.cases("bar").mapNotNull { case ->
            case.members.run {
                val plain = bool("visible") && !bool("loadingBefore") && bool("firstPageLoaded") && !bool("savedRows")
                listOf(textOrNull("kind"), reading(text("reading")), bool("firstBelow"), bool("firstShown"), bool("waitedLong"))
                    .takeIf { plain }
            }
        }
        assertEquals(emptyList<List<Any?>>(), wanted - held.toSet())
    }

    @Test
    fun whereTheJumpToTheFirstUnreadGoes() = run("jump") { case ->
        val rows = texts(case, "rows").mapIndexed { i, id -> message(id, i.toLong()) }
        val snapshot = timeline(
            *rows.toTypedArray(),
            more = case.bool("hasMoreBefore"),
            reading = reading(case.text("reading")),
            firstUnread = case.textOrNull("first"),
        )
        val then = when (val json = case.value("then")) {
            Json.Text("loadOlder") -> JumpStep.LoadOlder
            Json.Text("oldest") -> JumpStep.Oldest
            else -> {
                val (word, id) = RuleTable.tagged(json, "step")
                if (word != "scrollTo") RuleTable.unknown("step", word)
                JumpStep.ScrollTo((id as? Json.Text ?: RuleTable.unknown("row", id)).value)
            }
        }
        then to JumpRules.next(snapshot)
    }

    private fun delivery(word: String): Delivery = when (word) {
        "sent" -> Delivery.Sent
        "sending" -> Delivery.Sending
        "failed" -> Delivery.Failed(error)
        else -> RuleTable.unknown("delivery", word)
    }

    @Test
    fun whatTheButtonToTheNewestCounts() = run("below") { case ->
        val utc = ZoneId.of("UTC")
        val rows = case.list("rows").mapIndexed { i, json ->
            JsonMembers(json, "rows[$i]").run {
                message(text("id"), i.toLong(), me = bool("mine"), delivery = delivery(text("delivery"))).also { end() }
            }
        }
        val counter = BelowCounter()
        case.textOrNull("seen")?.let { counter.atBottom(TimelineView.of(timeline(message(it, 0)), utc)) }
        case.long("count") to counter.below(TimelineView.of(timeline(*rows.toTypedArray()), utc)).toLong()
    }

    @Test
    fun whatStandsAboveTheOldestMessage() {
        val words = setOf("loading", "failed", "more", "start")
        run("top") { case ->
            val snapshot = timeline(
                loading = case.bool("loadingBefore"),
                error = error.takeIf { case.bool("failed") },
                more = case.bool("hasMoreBefore"),
            )
            val shows = case.text("shows").also { if (it !in words) RuleTable.unknown("top", it) }
            shows to when (TimelineView.top(snapshot)) {
                is TopState.Loading -> "loading"
                is TopState.Failed -> "failed"
                is TopState.More -> "more"
                is TopState.Start -> "start"
            }
        }
    }

    @Test
    fun whichLinesTheListHas() = run("lines") { case ->
        val rows = case.list("rows").mapIndexed { i, json ->
            JsonMembers(json, "rows[$i]").run { message(text("id"), RuleTable.moment(text("at"))).also { end() } }
        }
        val snapshot = timeline(*rows.toTypedArray(), divider = case.textOrNull("divider"))
        // Android's list is newest first.
        texts(case, "lines") to TimelineView.of(snapshot, ZoneId.of(case.text("zone"))).items.map { it.key }.reversed()
    }

    @Test
    fun whichAddressesOpen() = run("opens") { case ->
        case.bool("opens") to LinkRules.opens(case.textOrNull("url"))
    }
}
