package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ArchiveAction
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * A room's page against `mobile/rules/room-page.json`, the table it shares with the iPhone app
 * (docs/mobile.md, "Rule tables"). Android has every entry and every action of the table.
 */
class RoomPageTableTest {
    private val table by lazy { RuleTable("room-page.json", "entries", "actions", "action", "marks", "kind", "links") }

    private val kinds = setOf("channel", "private", "direct", "groupDirect", "discussion", "team", "omnichannel")

    /** The object [name] read by [read] to its end; null for `null`. */
    private fun <T> JsonMembers.objectOrNull(name: String, read: JsonMembers.() -> T): T? {
        val json = value(name)
        return if (json is Json.Null) null else JsonMembers(json, name).run { read().also { end() } }
    }

    private fun JsonMembers.texts(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }

    @Test
    fun theEntries() {
        val held = HashSet<String>()
        val offers = HashSet<VideoCallOffer?>()
        val seen = HashSet<DetailsEntry>()
        table.run("entries") { case ->
            val details = roomDetails(
                kind = RuleTable.roomKind(case.text("kind").also { held += it }),
                dmUsername = case.textOrNull("partner"),
                discussions = case.bool("discussions"),
                teamChannels = case.bool("teamChannels"),
                notifications = if (case.bool("notifications")) roomNotifications() else null,
            )
            val call = case.textOrNull("call")?.let { RuleTable.entry<VideoCallOffer>(it) }.also { offers += it }
            val wanted = case.texts("shows").map { RuleTable.entry<DetailsEntry>(it) }.also { seen += it }
            wanted to DetailsRules.entries(details, case.bool("threads"), case.bool("search"), call)
        }
        assertEquals("every kind of room", kinds, held)
        assertEquals("every offer of a call, and none", VideoCallOffer.entries.toSet() + null, offers)
        assertEquals("every entry", DetailsEntry.entries.toSet(), seen)
    }

    @Test
    fun theActions() {
        val seen = HashSet<RoomAction>()
        table.run("actions") { case ->
            val offers = case.objectOrNull("offers") {
                roomActions(
                    favorite = bool("favorite"), hide = bool("hide"), leave = bool("leave"),
                    archive = RuleTable.entry<ArchiveAction>(text("archive")), delete = bool("delete"),
                )
            } ?: RuleTable.unknown("offers", null)
            val encryption = case.objectOrNull("encryption") {
                val encrypted = bool("encrypted")
                RoomEncryption(
                    encrypted, if (encrypted) RoomKeyState.READY else RoomKeyState.OFF, null, SendEncryption.OFF,
                    canToggle = bool("canToggle"), canResetKey = bool("canResetKey"),
                )
            }
            val details = roomDetails(favorite = case.bool("favorite"), actions = offers)
            fun words(name: String) = case.texts(name).map { RuleTable.entry<RoomAction>(it) }.also { seen += it }
            (words("sheet") to words("page")) to
                (DetailsRules.actions(details) to DetailsRules.actions(details, admin = true) + DetailsRules.encryptionActions(encryption))
        }
        assertEquals("every action", RoomAction.entries.toSet(), seen)
    }

    @Test
    fun whatAnActionIs() {
        val held = ArrayList<RoomAction>()
        table.run("action") { case ->
            val a = RuleTable.entry<RoomAction>(case.text("action")).also { held += it }
            assertEquals("$a has a question", DetailsRules.confirms(a), DetailsRules.question(a, "room") != null)
            Triple(case.bool("asks"), case.bool("destructive"), RuleTable.entry<RoomAction>(case.text("row"))) to
                Triple(DetailsRules.confirms(a), DetailsRules.destructive(a), DetailsRules.rowKey(a))
        }
        assertEquals("every action once", RoomAction.entries.toList(), held.sorted())
    }

    @Test
    fun theMarks() = table.run("marks") { case ->
        val details = roomDetails(
            readOnly = case.bool("readOnly"), archived = case.bool("archived"), encrypted = case.bool("encrypted"), broadcast = case.bool("broadcast"),
        )
        case.texts("keys") to DetailsRules.marks(details).map { it.key }
    }

    @Test
    fun theKind() {
        val held = HashSet<String>()
        table.run("kind") { case ->
            case.text("key") to DetailsRules.kind(RuleTable.roomKind(case.text("kind").also { held += it })).key
        }
        assertEquals("every kind of room", kinds, held)
    }

    private data class Link(val start: Int, val end: Int, val url: String, val host: String?)

    @Test
    fun theAddressesOfAText() = table.run("links") { case ->
        val text = case.text("text")
        val wanted = case.list("links").map { json ->
            JsonMembers(json, "link").run { Link(long("start").toInt(), long("end").toInt(), text("url"), textOrNull("host")).also { end() } }
        }
        wanted.forEach { assertEquals("the range of the table", it.url, text.substring(it.start, it.end)) }
        wanted to DetailsRules.links(text).map { (range, url) -> Link(range.first, range.last + 1, url, DetailsRules.hostBehindUser(url)) }
    }
}
