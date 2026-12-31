package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.ThreadListSnapshot
import io.github.sokolcloud.rustket.ffi.WaitReason
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/**
 * Threads and their list against `mobile/rules/threads.json`, the table they share with the
 * iPhone app (docs/mobile.md, "Rule tables").
 */
class ThreadsTableTest {
    private val table by lazy { RuleTable("threads.json", "opening", "follow", "bell", "alsoSend", "alsoSendTo", "button", "filters", "list", "closed") }

    /** The object [name] read by [read] to its end; null for `null`. */
    private fun <T> JsonMembers.objectOrNull(name: String, read: JsonMembers.() -> T): T? {
        val json = value(name)
        return if (json is Json.Null) null else JsonMembers(json, name).run { read().also { end() } }
    }

    private fun JsonMembers.texts(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }

    @Test
    fun whatATapOpens() = table.run("opening") { case ->
        val delivery = when (val word = case.text("delivery")) {
            "sent" -> Delivery.Sent
            "sending" -> Delivery.Sending
            "failed" -> Delivery.Failed(ErrorInfo(ErrorKind.Network, null))
            "waiting" -> Delivery.Waiting(WaitReason.entries.first())
            else -> RuleTable.unknown("delivery", word)
        }
        val row = message(case.text("id"), 1_000, tmid = case.textOrNull("tmid"), delivery = delivery)
        case.objectOrNull("opens") { ThreadOpen(text("id"), text("thread")) } to ThreadRules.opening(row)
    }

    private fun follow(word: String): Boolean = when (word) {
        "follow" -> true
        "unfollow" -> false
        else -> RuleTable.unknown("follow", word)
    }

    @Test
    fun theWordsOfFollowing() {
        val wanted = table.cases("follow").associate { case ->
            follow(case.name) to case.members.text("key").also { case.members.end() }
        }
        assertEquals(wanted, listOf(true, false).associateWith { ThreadRules.followAction(it).key })
    }

    @Test
    fun theBell() = table.run("bell") { case ->
        val state = case.textOrNull("following")?.let { RuleTable.entry<FollowState>(it) }
        val info = ThreadInfo("p1", null, null, text("mobile.text", "text" to "t"), 1u, state, null)
        val wanted = case.objectOrNull("shows") { Triple(textOrNull("label"), bool("busy"), texts("offers").map(::follow)) }
        wanted to ThreadRules.bell(info, case.texts("busy").toSet())?.let { Triple(it.label?.key, it.busy, it.choices) }
    }

    @Test
    fun alsoSendToTheRoom() = table.run("alsoSend") { case ->
        val box = AlsoSendBox()
        val given = case.list("steps").map { step ->
            val (what, json) = RuleTable.tagged(step, "step")
            val value = when (json) {
                is Json.Null -> null
                is Json.Bool -> json.value
                else -> RuleTable.unknown(what, json)
            }
            when (what) {
                "says" -> box.observe(value)
                "set" -> box.set(value ?: RuleTable.unknown(what, json))
                "tap" -> assertEquals("what goes with the message", value ?: RuleTable.unknown(what, json), box.tap())
                "sent" -> box.sent(value)
                else -> RuleTable.unknown("step", what)
            }
            box.checked.value
        }
        case.list("checked").map { (it as? Json.Bool ?: RuleTable.unknown("checked", it)).value } to given
    }

    @Test
    fun theWordsOfAlsoSend() {
        val named = HashSet<RoomKind?>()
        table.run("alsoSendTo") { case ->
            val kind = case.textOrNull("kind")?.let(RuleTable::roomKind)
            named += kind
            case.text("key") to ThreadRules.alsoSend(kind).key
        }
        assertEquals("every kind, and none", 8, named.size)
    }

    @Test
    fun theRoomsButton() = table.run("button") { case ->
        val indicator = case.objectOrNull("indicator") {
            Indicator(long("count").toULong(), textOrNull("variant")?.let { RuleTable.entry<BadgeVariant>(it) }, bool("dot"), false, false)
        }
        val unread = List(case.long("unread").toInt()) { "t$it" }
        val wanted = case.objectOrNull("shows") {
            val badge = objectOrNull("badge") { Badge(long("count").toULong(), RuleTable.entry(text("tone"))) }
            Triple(badge, textOrNull("dot")?.let { RuleTable.entry<BadgeTone>(it) }, RuleTable.entry<ThreadFilter>(text("opens")))
        }
        val button = ThreadListRules.button(header(threads = case.bool("threads"), unreadThreads = unread, threadsUnread = indicator))
        wanted to button?.let { Triple(it.badge, it.dot, ThreadListRules.startQuery(it).filter) }
    }

    @Test
    fun theFiltersInTheirOrder() {
        val wanted = table.cases("filters").map { case ->
            RuleTable.entry<ThreadFilter>(case.name) to case.members.text("key").also { case.members.end() }
        }
        assertEquals(wanted, ThreadFilter.entries.map { it to ThreadListRules.filterLabel(it).key })
    }

    /** What the list of one state shows, asks and says. */
    private data class Shown(val rows: Boolean, val footer: ListFooter, val asksMore: Boolean, val spoken: Pair<String, Long?>?)

    private fun count(text: LocalizedText): Long? = (text.args.firstOrNull { it.name == "count" }?.value as? TextValue.Count)?.value

    @Test
    fun theListsEnd() = table.run("list") { case ->
        val snapshot = case.objectOrNull("list") {
            ThreadListSnapshot(
                "R", ThreadFilter.ALL, 1u, List(long("rows").toInt()) { listRow("t$it") }, long("total").toULong(), bool("hasMore"), bool("loading"),
                if (bool("error")) ErrorInfo(ErrorKind.Network, null) else null,
            )
        }
        val state = ThreadListState(
            ThreadQuery(), ThreadQuery(), snapshot,
            failed = if (case.bool("failed")) text("errors.network") else null,
            paging = case.bool("paging"),
        )
        assertFalse("the end is not in view", ThreadListRules.wantsMore(state, atEnd = false))
        val wanted = Shown(
            case.bool("rows"), RuleTable.entry(case.text("footer")), case.bool("asksMore"),
            case.objectOrNull("spoken") { text("key") to longOrNull("count") },
        )
        wanted to Shown(
            ThreadListRules.showsRows(state), ThreadListRules.footer(state), ThreadListRules.wantsMore(state, atEnd = true),
            ThreadListRules.outcome(state)?.let { it.key to count(it) },
        )
    }

    @Test
    fun whatAClosedPageSays() {
        val wanted = table.cases("closed").associate { case ->
            RuleTable.entry<RoomClosedReason>(case.name) to case.members.run { (text("key") to bool("room")).also { end() } }
        }
        val given = RoomClosedReason.entries.associateWith { ThreadListRules.closedText(it) }.mapValues { (_, t) -> t.key to ThreadRules.roomEnds(t) }
        assertEquals(wanted, given)
    }
}
