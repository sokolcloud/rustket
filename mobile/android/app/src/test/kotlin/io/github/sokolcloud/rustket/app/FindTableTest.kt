package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.JoinOffer
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The room list's search and the bar of a room not joined against `mobile/rules/find.json`, the
 * table they share with the iPhone app (docs/mobile.md, "Rule tables").
 */
class FindTableTest {
    private val table by lazy { RuleTable("find.json", "sections", "mark", "askable", "lines", "join", "unreadable") }

    /** The object [name] read by [read] to its end; null for `null`. */
    private fun <T> JsonMembers.objectOrNull(name: String, read: JsonMembers.() -> T): T? {
        val json = value(name)
        return if (json is Json.Null) null else JsonMembers(json, name).run { read().also { end() } }
    }

    private fun <T : Any> JsonMembers.objectOf(name: String, read: JsonMembers.() -> T): T =
        objectOrNull(name, read) ?: RuleTable.unknown(name, null)

    private fun <T> JsonMembers.objects(name: String, read: JsonMembers.() -> T): List<T> =
        list(name).map { JsonMembers(it, name).run { read().also { end() } } }

    private fun text(what: String, json: Json): String = (json as? Json.Text ?: RuleTable.unknown(what, json)).value

    private fun JsonMembers.texts(name: String): List<String> = list(name).map { text(name, it) }

    /** What `Account.find` answered; null before an answer. */
    private fun JsonMembers.answer(): FindResults? = objectOrNull("answer") {
        results(
            rooms = objects("rooms") { foundRoom(text("rid"), bool("joined"), bool("hidden"), bool("archived")) },
            people = objects("people") { foundPerson(text("username"), textOrNull("directRid")) },
        )
    }

    // The search

    @Test
    fun theSections() = table.run("sections") { case ->
        val rows = case.texts("rows")
        val wanted = case.objectOf("shows") { Triple(texts("people"), texts("mine"), texts("rooms")) }
        val given = FindRules.sections(case.answer(), case.texts("partners")::contains, rows::contains)
        wanted to Triple(given.people.map { it.username }, given.mine.map { it.rid }, given.rooms.map { it.rid })
    }

    @Test
    fun theMarkOfARoom() {
        val held = HashSet<List<Boolean>>()
        table.run("mark") { case ->
            val room = foundRoom("R", case.bool("joined"), case.bool("hidden"), case.bool("archived"))
            held += listOf(room.joined, room.hidden, room.archived)
            case.textOrNull("key") to FindRules.mark(FindRules.room(room))?.key
        }
        assertEquals("every room there can be", 8, held.size)
    }

    @Test
    fun whatIsAsked() = table.run("askable") { case ->
        val around = case.text("around")
        val typed = around + case.text("text").repeat(case.long("times").toInt()) + around
        val wanted = case.bool("asks")
        // The page trims the field's text itself: what it says of one that was not asked yet.
        val lines = SearchLines.of(ListContent.NothingFound, FindState.NONE, typed) { false }
        List(3) { wanted } to listOf(FindRules.askable(typed.trim()), SearchItem.Asking in lines, lines.any { it is SearchItem.Messages })
    }

    /** The list's state by [word]; its lines are those of a section with [rows]. */
    private fun content(word: String, rows: List<String>): ListContent = when (word) {
        "searching" -> ListContent.Searching
        "loading" -> ListContent.Loading
        "rooms" -> {
            if (rows.isEmpty()) RuleTable.unknown("list without rows", word)
            ListContent.Rooms(RoomListView.of(snapshot(1u, "", section("channels", *rows.map { row(it) }.toTypedArray())), emptySet()))
        }
        "nothingFound" -> ListContent.NothingFound
        "noRooms" -> ListContent.NoRooms
        else -> RuleTable.unknown("list", word)
    }

    /** A line as the table writes it: its word, and what belongs to it. */
    private fun line(json: Json): Pair<String, Any?> {
        if (json is Json.Text) {
            return if (json.value in WORDS) json.value to null else RuleTable.unknown("line", json.value)
        }
        val (word, of) = RuleTable.tagged(json, "line")
        return when (word) {
            "mine", "person", "room" -> word to text(word, of)
            "partial" -> word to (of as? Json.Bool ?: RuleTable.unknown(word, of)).value
            else -> RuleTable.unknown("line", word)
        }
    }

    /** [lines] in the table's words; the list's own, all of [own] in their order, are one. */
    private fun words(lines: List<SearchItem>, own: List<RoomItem>, text: String): List<Pair<String, Any?>> {
        val from = lines.indexOfFirst { it is SearchItem.Own }
        if (from >= 0) assertEquals("the list's lines", own, lines.drop(from).take(own.size).map { (it as? SearchItem.Own)?.item })
        return lines.filterIndexed { i, _ -> from < 0 || i <= from || i >= from + own.size }.map { line ->
            when (line) {
                is SearchItem.Own -> "own" to null
                SearchItem.Waiting -> "waiting" to null
                is SearchItem.Messages -> ("messages" to null).also { assertEquals("the text searched for", text, line.text) }
                is SearchItem.Title -> when (line.text.key) {
                    "room_composer.ac.people" -> "people" to null
                    "mobile.find.other_rooms" -> "rooms" to null
                    else -> RuleTable.unknown("title", line.text.key)
                }
                is SearchItem.Found -> when (val found = line.line) {
                    is FoundLine.Person -> "person" to found.username
                    is FoundLine.Room -> (if (found.joined && !found.hidden && !found.archived) "mine" else "room") to found.rid
                }
                SearchItem.Asking -> "asking" to null
                is SearchItem.Partial -> "partial" to line.canRetry
                SearchItem.Nothing -> "nothing" to null
                is SearchItem.Missing -> RuleTable.unknown("line", line.key)
            }
        }
    }

    @Test
    fun theLinesOfThePage() {
        val lists = HashSet<String>()
        val seen = HashSet<String>()
        table.run("lines") { case ->
            val rows = case.texts("rows")
            val content = content(case.text("list").also { lists += it }, rows)
            val find = case.objectOf("find") {
                val partial = bool("partial")
                FindState(text("text"), answer()?.copy(complete = !partial), bool("asking"), partial, bool("canRetry"))
            }
            val filter = case.text("filter")
            val wanted = case.list("shows").map(::line)
            wanted.mapTo(seen) { it.first }
            val lines = SearchLines.of(content, find, filter, case.texts("partners")::contains, rows::contains)
            wanted to words(lines, (content as? ListContent.Rooms)?.view?.items.orEmpty(), filter.trim())
        }
        assertEquals("every state of the list", 5, lists.size)
        assertEquals("every line", WORDS + setOf("mine", "person", "room", "partial"), seen)
    }

    // A room not joined

    private fun send(json: Json): SendAvailability? = when (json) {
        is Json.Null -> null
        is Json.Text -> when (json.value) {
            "allowed" -> SendAvailability.Allowed
            "notJoined" -> SendAvailability.NotJoined
            "archived" -> SendAvailability.Archived
            "muted" -> SendAvailability.Muted
            "readOnly" -> SendAvailability.ReadOnly
            "youBlocked" -> SendAvailability.YouBlocked
            "blockedByPartner" -> SendAvailability.BlockedByPartner
            else -> RuleTable.unknown("send", json.value)
        }
        else -> {
            val (word, why) = RuleTable.tagged(json, "send")
            when (word) {
                "encryptionRequired" -> SendAvailability.EncryptionRequired(RuleTable.entry<EncryptionBlock>(text(word, why)))
                "askUnencrypted" -> SendAvailability.AskUnencrypted(RuleTable.entry<UnencryptedReason>(text(word, why)), keyLocked = false)
                else -> RuleTable.unknown("send", word)
            }
        }
    }

    private fun JsonMembers.offer(): JoinOffer? = objectOrNull("offer") { JoinOffer(bool("codeRequired")) }

    @Test
    fun theBarOfARoomNotJoined() {
        val sends = HashSet<Class<*>?>()
        table.run("join") { case ->
            val send = send(case.value("send"))
            sends += send?.javaClass
            val offer = case.offer()
            val bar = JoinRules.bar(send?.let { header(send = it, join = offer) }, case.bool("busy"), case.textOrNull("error")?.let { text(it) })
            val code = case.text("code")
            val wanted = case.objectOrNull("shows") { listOf(bool("offer"), bool("codeRequired"), bool("busy"), textOrNull("error")) }
            (wanted to case.bool("takesTap")) to
                (bar?.run { listOf(this.offer, codeRequired, busy, error?.key) } to (bar != null && JoinRules.canJoin(bar, code)))
        }
        assertEquals("every state of the composer, and no header", allSendAvailability.map { it.javaClass }.toSet() + null, sends)
    }

    @Test
    fun whatStandsInPlaceOfTheMessages() {
        val keys = HashSet<String?>()
        table.run("unreadable") { case ->
            val send = send(case.value("send"))
            val offer = case.offer()
            val error = if (case.bool("failed")) ErrorInfo(ErrorKind.Network, null) else null
            val page = timeline(loading = case.bool("loadingBefore"), loaded = case.bool("firstPageLoaded"), error = error)
            val snapshot = send?.let { page.copy(header = header(send = it, join = offer)) }
            case.textOrNull("key").also { keys += it } to JoinRules.unreadable(snapshot)?.key
        }
        assertTrue("both sentences, and none", keys.size == 3)
    }

    private companion object {
        /** The lines that are a word alone. */
        val WORDS = setOf("own", "waiting", "messages", "people", "rooms", "asking", "nothing")
    }
}
