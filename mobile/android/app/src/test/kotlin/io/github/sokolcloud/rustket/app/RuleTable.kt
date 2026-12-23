package io.github.sokolcloud.rustket.app

import java.io.File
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
}
