package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.RoomKind
import java.io.File
import java.time.OffsetDateTime
import org.junit.Assert.assertEquals

/**
 * A table of `mobile/rules` (docs/mobile.md, "Rule tables"): [file] is one object with exactly
 * the members [lists], each a list of cases with a name that is unique in it.
 */
class RuleTable(file: String, vararg lists: String) {
    /** [members]: the case's, without its name. */
    class Case(val name: String, val members: JsonMembers)

    private val cases: Map<String, List<Case>>

    init {
        val dir = checkNotNull(System.getProperty("rustket.rulesDir")) {
            "rustket.rulesDir is not set (app/build.gradle.kts passes it to the test JVM)"
        }
        val text = File(dir, file).readBytes().decodeToString(throwOnInvalidSequence = true)
        val root = JsonMembers(Json.parse(text), file)
        cases = lists.associateWith { list ->
            val cases = root.list(list).mapIndexed { i, json ->
                val name = JsonMembers(json, "$list[$i]").text("name")
                Case(name, JsonMembers(Json.Object((json as Json.Object).members - "name"), "$list, \"$name\""))
            }
            val twice = cases.groupingBy { it.name }.eachCount().filterValues { it > 1 }.keys
            if (cases.isEmpty() || twice.isNotEmpty()) throw JsonException("$list: no case, or a name twice: $twice")
            cases
        }
        root.end()
    }

    fun cases(list: String): List<Case> = cases.getValue(list)

    /** Runs [check] (what the table wants to what the rule gives) over every case of [list]; names all that differ. */
    fun <T> run(list: String, check: (JsonMembers) -> Pair<T, T>) {
        val differ = cases(list).mapNotNull { case ->
            val (wanted, given) = check(case.members)
            case.members.end()
            if (wanted == given) null else "${case.name}: wanted $wanted, is $given"
        }
        assertEquals("$list:\n" + differ.joinToString("\n"), 0, differ.size)
    }

    companion object {
        private val MOMENT = Regex("""\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d""")

        /** A word the readers do not know. */
        fun unknown(what: String, word: Any?): Nothing = throw JsonException("unknown $what: $word")

        /** `REPLY_THREAD`, or `ReplyThread`, as the tables write it: `replyThread`. */
        fun word(name: String): String =
            if (name.any(Char::isLowerCase)) name.replaceFirstChar(Char::lowercase)
            else name.lowercase().replace(Regex("_(.)")) { it.groupValues[1].uppercase() }

        /** The entry of an enum that the tables write as [word]. */
        inline fun <reified E : Enum<E>> entry(word: String): E =
            enumValues<E>().firstOrNull { word(it.name) == word } ?: unknown(E::class.java.simpleName, word)

        /** The kind of a room. */
        fun roomKind(word: String): RoomKind = when (word) {
            "channel" -> RoomKind.Channel
            "private" -> RoomKind.Private
            "direct" -> RoomKind.Direct
            "groupDirect" -> RoomKind.GroupDirect
            "discussion" -> RoomKind.Discussion
            "team" -> RoomKind.Team(private = false)
            "omnichannel" -> RoomKind.Omnichannel
            else -> unknown("kind", word)
        }

        /** An object with one member: the member's name and its value. */
        fun tagged(json: Json, what: String): Pair<String, Json> =
            (json as? Json.Object)?.members?.entries?.singleOrNull()?.toPair() ?: unknown(what, json)

        /** A time as the tables write it, in milliseconds. */
        fun moment(text: String): Long {
            if (!MOMENT.matches(text)) unknown("time", text)
            return OffsetDateTime.parse(text).toInstant().toEpochMilli()
        }
    }
}
