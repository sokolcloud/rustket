package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.SearchGroup
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPhase
import io.github.sokolcloud.rustket.ffi.SearchStop
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.TextValue
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The search of a room's messages, its lists and the search of every room against
 * `mobile/rules/message-search.json`, the table they share with the iPhone app (docs/mobile.md,
 * "Rule tables").
 */
class MessageSearchTableTest {
    private val table by lazy { RuleTable("message-search.json", "footer", "failure", "row", "all") }

    private fun <T> JsonMembers.objectOf(name: String, read: JsonMembers.() -> T): T =
        JsonMembers(value(name), name).run { read().also { end() } }

    private fun <T> JsonMembers.objects(name: String, read: JsonMembers.() -> T): List<T> =
        list(name).map { JsonMembers(it, name).run { read().also { end() } } }

    private fun text(what: String, json: Json): String = (json as? Json.Text ?: RuleTable.unknown(what, json)).value

    /** The sentence [key] without an argument (inside a case `text(key)` reads a member). */
    private fun plain(key: String): LocalizedText = text(key)

    private fun number(what: String, json: Json): Long =
        (json as? Json.Number)?.text?.toLongOrNull() ?: RuleTable.unknown(what, json)

    private fun JsonMembers.count(name: String): UInt =
        long(name).let { if (it in 0..UInt.MAX_VALUE.toLong()) it.toUInt() else RuleTable.unknown(name, it) }

    private fun words(sealed: Class<*>): Set<String> =
        sealed.declaredClasses.filter { sealed.isAssignableFrom(it) }.map { RuleTable.word(it.simpleName) }.toSet()

    // A paged list

    @Test
    fun whatStandsUnderTheRows() {
        val seen = HashMap<Boolean, MutableSet<SearchFooter>>()
        table.run("footer") { case ->
            val state = PagedState(
                asked = case.text("asked"),
                hits = List(case.long("rows").toInt()) { hit("m$it") },
                nextOffset = if (case.bool("more")) 25u else null,
                loaded = case.bool("loaded"),
                loading = case.bool("loading"),
                error = if (case.bool("failed")) SearchFailure(text("errors.network"), retry = true) else null,
                fixed = case.bool("fixed"),
            )
            val wanted = RuleTable.entry<SearchFooter>(case.text("shows"))
            seen.getOrPut(state.fixed) { HashSet() } += wanted
            wanted to MessageSearchRules.footer(state)
        }
        assertEquals("a search", SearchFooter.entries.toSet(), seen[false])
        assertEquals("a fixed list", SearchFooter.entries.toSet() - SearchFooter.HINT, seen[true])
    }

    /** Every error but a refusal, without further detail; a server error with a reason, which is not shown. */
    private val errors: Map<String, (ULong?) -> FfiException> = mapOf(
        "internal" to { _ -> FfiException.Internal("") },
        "invalidArgument" to { _ -> FfiException.InvalidArgument("") },
        "unsupported" to { _ -> FfiException.Unsupported("") },
        "notInitialized" to { _ -> FfiException.NotInitialized("") },
        "invalidUrl" to { _ -> FfiException.InvalidUrl("") },
        "network" to { _ -> FfiException.Network("") },
        "timeout" to { _ -> FfiException.Timeout() },
        "certificate" to { _ -> FfiException.Certificate(null) },
        "tls" to { _ -> FfiException.Tls("") },
        "notRocketChat" to { _ -> FfiException.NotRocketChat() },
        "rateLimited" to { wait -> FfiException.RateLimited(wait) },
        "unauthorized" to { _ -> FfiException.Unauthorized(AuthRejection.OTHER) },
        "twoFactorInvalid" to { _ -> FfiException.TwoFactorInvalid() },
        "server" to { _ -> FfiException.Server("HTTP 500") },
        "noLoginInProgress" to { _ -> FfiException.NoLoginInProgress() },
        "notSignedIn" to { _ -> FfiException.NotSignedIn() },
        "notConnected" to { _ -> FfiException.NotConnected() },
        "unknownServer" to { _ -> FfiException.UnknownServer() },
        "unknownRoom" to { _ -> FfiException.UnknownRoom() },
        "serverExists" to { _ -> FfiException.ServerExists("s") },
        "encryptionRequired" to { _ -> FfiException.EncryptionRequired() },
        "messageTooLong" to { _ -> FfiException.MessageTooLong(5_000u) },
        "cancelled" to { _ -> FfiException.Cancelled() },
        "accountStopped" to { _ -> FfiException.AccountStopped() },
        "cleartextNotAllowed" to { _ -> FfiException.CleartextNotAllowed("") },
        "storage" to { _ -> FfiException.Storage(StorageFailure.OTHER) },
    )

    private fun JsonMembers.failure(name: String): SearchFailure = objectOf(name) {
        val count = longOrNull("count")
        val key = text("key")
        SearchFailure(if (count == null) plain(key) else text(key, "count" to count), bool("retry"))
    }

    @Test
    fun whyAPageFailed() {
        val kinds = HashSet<String>()
        val refusals = HashSet<Refusal>()
        table.run("failure") { case ->
            val kind = case.text("kind").also { kinds += it }
            val refusal = case.textOrNull("refusal")?.let { RuleTable.entry<Refusal>(it) }
            val wait = case.longOrNull("waitMs")
            if ((kind == "refused") != (refusal != null)) RuleTable.unknown("refusal of \"$kind\"", refusal)
            if (wait != null && (kind != "rateLimited" || wait < 0)) RuleTable.unknown("wait of \"$kind\"", wait)
            val error = if (refusal != null) {
                refusals += refusal
                FfiException.Refused(refusal)
            } else {
                (errors[kind] ?: RuleTable.unknown("kind", kind))(wait?.toULong())
            }
            (case.failure("search") to case.failure("list")) to (MessageSearchRules.failure(error) to MessageListRules.failure(error))
        }
        assertEquals("every kind of error", words(ErrorKind::class.java), kinds)
        val own = setOf(Refusal.ENCRYPTED, Refusal.MAYBE_ENCRYPTED, Refusal.ENCRYPTION_UNKNOWN, Refusal.NOT_ALLOWED)
        assertEquals("the refusals", own + Refusal.OTHER, refusals)
        // `other` stands for all the rest: the usual sentence, with Retry.
        for (refusal in Refusal.entries - own) {
            val usual = SearchFailure(ErrorText.refusal(refusal, null), retry = true)
            assertEquals(refusal.name, usual, MessageSearchRules.failure(FfiException.Refused(refusal)))
            assertEquals(refusal.name, usual, MessageListRules.failure(FfiException.Refused(refusal)))
        }
    }

    private data class RowSays(val author: String, val body: String?, val files: LocalizedText?, val edited: LocalizedText?, val inThread: LocalizedText?)

    @Test
    fun whatTheRowOfAHitSays() = table.run("row") { case ->
        val hit = hit(
            "m",
            text = case.text("text"),
            threadId = case.textOrNull("thread"),
            files = case.count("files"),
            edited = case.bool("edited"),
            name = case.text("author"),
            username = case.textOrNull("username"),
        )
        val wanted = case.objectOf("shows") {
            RowSays(
                text("author"),
                textOrNull("body"),
                longOrNull("files")?.let { text("mobile.search.files", "count" to it) },
                if (bool("edited")) plain("room_render.edited") else null,
                if (bool("inThread")) plain("room_timeline.in_thread") else null,
            )
        }
        wanted to MessageSearchRules.run { RowSays(author(hit.author), body(hit), files(hit), edited(hit), inThread(hit)) }
    }

    // The search of every room

    private fun phase(json: Json): SearchPhase {
        if (json is Json.Text) {
            return when (json.value) {
                "idle" -> SearchPhase.Idle
                "searching" -> SearchPhase.Searching
                "waiting" -> SearchPhase.Waiting
                "done" -> SearchPhase.Done
                else -> RuleTable.unknown("phase", json.value)
            }
        }
        val (word, why) = RuleTable.tagged(json, "phase")
        return if (word == "stopped") SearchPhase.Stopped(RuleTable.entry<SearchStop>(text(word, why))) else RuleTable.unknown("phase", word)
    }

    /** A sentence by its key and the numbers in it, in no order. */
    private fun sentence(text: LocalizedText): Pair<String, Map<String, Long>> =
        text.key to text.args.associate { it.name to (it.value as TextValue.Count).value }

    private fun line(json: Json): Pair<String, Any?> {
        if (json is Json.Text) {
            return if (json.value == "showLess" || json.value == "moreInRoom") json.value to null else RuleTable.unknown("line", json.value)
        }
        val (word, of) = RuleTable.tagged(json, "line")
        return when (word) {
            "group", "hit" -> word to text(word, of)
            "showAll", "moreRooms" -> word to number(word, of)
            else -> RuleTable.unknown("line", word)
        }
    }

    /** [items] in the table's words; each line belongs to the group above it. */
    private fun words(items: List<AllItem>): List<Pair<String, Any?>> {
        var room = ""
        fun inRoom(rid: String) = assertEquals("the room of a line", room, rid)
        return items.map { item ->
            when (item) {
                is AllItem.Group -> ("group" to item.group.rid).also { room = item.group.rid }
                is AllItem.Hit -> ("hit" to item.hit.messageId).also { inRoom(item.rid) }
                is AllItem.Toggle -> (if (item.expanded) "showLess" to null else "showAll" to item.count.toLong()).also { inRoom(item.rid) }
                is AllItem.More -> ("moreInRoom" to null).also { inRoom(item.rid) }
                is AllItem.MoreRooms -> "moreRooms" to item.count.toLong()
            }
        }
    }

    private data class AllSays(
        val searching: Boolean,
        val over: List<Pair<String, Map<String, Long>>>,
        val action: StatusAction,
        val body: SearchAllBody,
        val lines: List<Pair<String, Any?>>,
    )

    @Test
    fun theLinesOfTheSearchOfEveryRoom() {
        val phases = HashSet<SearchPhase>()
        val lines = HashSet<String>()
        table.run("all") { case ->
            val full = HashMap<String, List<SearchHit>>()
            val groups = case.objects("groups") {
                val rid = text("rid")
                fun hits(name: String) = list(name).map { hit(text(name, it)) }
                val group = SearchGroup(rid, "Room $rid", RoomKind.Channel, "", hits("hits"), count("count"), bool("cut"))
                when (val all = value("all")) {
                    is Json.Null -> Unit
                    is Json.Array -> full[rid] = all.items.map { hit(text("all", it)) }
                    else -> RuleTable.unknown("all", all)
                }
                group
            }
            val snapshot = allSnap(
                1u,
                phase(case.value("phase")).also { phases += it },
                done = case.count("done"),
                total = case.count("total"),
                failed = case.count("failed"),
                encrypted = case.count("encrypted"),
                skipped = case.count("skipped"),
                hits = case.count("hits"),
                groups = groups,
                more = case.count("groupsMore"),
            )
            val items = SearchAllRules.items(snapshot, full.keys, full)
            val state = SearchAllState(
                text = "maple",
                shown = snapshot,
                lines = SearchAllLines(items, "maple", snapshot.serial, stale = false),
                expanded = full.keys,
                connection = case.textOrNull("connection")?.let { text(it) },
                ended = case.bool("replaced"),
            )
            val wanted = case.objectOf("shows") {
                AllSays(
                    bool("searching"),
                    objects("over") {
                        val args = value("args") as? Json.Object ?: RuleTable.unknown("args", null)
                        text("key") to args.members.mapValues { (name, n) -> number(name, n) }
                    },
                    if (bool("again")) StatusAction.SEARCH_AGAIN else StatusAction.NONE,
                    RuleTable.entry(text("body")),
                    list("lines").map(::line),
                )
            }
            wanted.lines.mapTo(lines) { it.first }
            val status = SearchAllRules.status(state)
            wanted to AllSays(status.searching, status.lines.map(::sentence), status.action, SearchAllRules.body(state), words(items))
        }
        val every = setOf(SearchPhase.Idle, SearchPhase.Searching, SearchPhase.Waiting, SearchPhase.Done) + SearchStop.entries.map { SearchPhase.Stopped(it) }
        assertEquals("every phase", words(SearchPhase::class.java), every.map { RuleTable.word(it.javaClass.simpleName) }.toSet())
        assertEquals("every phase and stop", every, phases)
        assertEquals("every line", setOf("group", "hit", "showAll", "showLess", "moreInRoom", "moreRooms"), lines)
    }
}
