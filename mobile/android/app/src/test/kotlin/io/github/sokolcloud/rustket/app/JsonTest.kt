package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

/** The strict JSON reader of the rule tables. */
class JsonTest {
    private fun text(json: String) = (Json.parse(json) as Json.Text).value

    private fun refused(json: String) {
        assertThrows("taken: $json", JsonException::class.java) { Json.parse(json) }
    }

    private fun members(json: String) = JsonMembers(Json.parse(json), "case")

    private fun refusedMember(json: String, take: (JsonMembers) -> Unit) {
        assertThrows("taken: $json", JsonException::class.java) { take(members(json)) }
    }

    @Test
    fun wordsAndWhiteSpace() {
        assertEquals(Json.Null, Json.parse(" \t\r\nnull\n"))
        assertEquals(Json.Bool(true), Json.parse("true"))
        assertEquals(Json.Bool(false), Json.parse("false"))
        listOf("", "  ", "nul", "True", "NaN", "undefined", "'a'", "\u00A0null", "\uFEFFnull", "// a\nnull").forEach(::refused)
    }

    @Test
    fun everyEscapeAndNoOther() {
        assertEquals("\"\\/\b\u000C\n\r\t", text(""""\"\\\/\b\f\n\r\t""""))
        assertEquals("A\u00E9\u0000", text(""""\u0041\u00e9\u0000""""))
        assertEquals("\uD83D\uDE00!", text(""""\uD83D\uDE00!""""))
        assertEquals("\u0414\u0438 \uD83D\uDE00", text("\"\u0414\u0438 \uD83D\uDE00\""))
        assertEquals("", text("\"\""))
        listOf(
            """"\x"""", """"\u12"""", """"\u12G4"""", """"\U0041"""", """"\""", """"a""",
            """"\uD83D"""", """"\uDE00\uD83D"""", """"\uD83Da"""", "\"a\nb\"", "\"\u0001\"",
        ).forEach(::refused)
    }

    @Test
    fun numbersStayAsWritten() {
        for (n in listOf("0", "-0", "7", "-12", "1.50", "2e3", "2E-3", "0.1e+1", "18446744073709551616")) {
            assertEquals(Json.Number(n), Json.parse(n))
        }
        listOf("01", "-", "+1", ".5", "1.", "1e", "1e+", "0x1", "1 2", "--1", "1.2.3", "1a", "Infinity").forEach(::refused)
    }

    @Test
    fun arraysAndObjectsNest() {
        assertEquals(Json.Array(emptyList()), Json.parse("[ ]"))
        assertEquals(Json.Object(emptyMap()), Json.parse("{ }"))
        val inner = Json.Object(mapOf("b" to Json.Array(listOf(Json.Null, Json.Array(emptyList())))))
        assertEquals(
            Json.Object(mapOf("a" to Json.Array(listOf(Json.Number("1"), inner)), "" to Json.Text("]"))),
            Json.parse("""{ "a" : [ 1 , {"b":[null,[]]} ] , "" : "]" }"""),
        )
        listOf(
            "[", "[1", "[1,", "[1,]", "[,1]", "[1 2]", "[1}", "{", "{\"a\"", "{\"a\":", "{\"a\":1", "{\"a\":1,}",
            "{\"a\" 1}", "{a:1}", "{1:1}", "{\"a\":1 \"b\":2}", "{\"a\":1]", "]",
        ).forEach(::refused)
    }

    @Test
    fun aMemberNamedTwiceIsRefused() {
        refused("""{"a":1,"a":1}""")
        refused("""{"a":1,"\u0061":2}""")
        // In two objects it is two members.
        Json.parse("""[{"a":1},{"a":{"a":2}}]""")
    }

    @Test
    fun trailingTextIsRefused() {
        listOf("null null", "{} x", "[],", "{}{}", "\"a\"\"b\"", "1]", "truefalse", "null\u0000").forEach(::refused)
    }

    @Test
    fun membersAreTakenOnceByTheirType() {
        val m = members("""{"t":"x","b":true,"n":-5,"l":[1],"no":null,"v":{}}""")
        assertEquals("x", m.text("t"))
        assertEquals(true, m.bool("b"))
        assertEquals(-5L, m.long("n"))
        assertEquals(listOf(Json.Number("1")), m.list("l"))
        assertNull(m.textOrNull("no"))
        assertEquals(Json.Object(emptyMap()), m.value("v"))
        m.end()
        assertNull(members("""{"n":null}""").longOrNull("n"))
    }

    @Test
    fun aMissingWrongOrUnknownMemberIsRefused() {
        refusedMember("[]") { }
        refusedMember("{}") { it.value("a") }
        // Missing is not null.
        refusedMember("{}") { it.textOrNull("a") }
        refusedMember("{}") { it.longOrNull("a") }
        refusedMember("""{"a":null}""") { it.text("a") }
        refusedMember("""{"a":null}""") { it.long("a") }
        refusedMember("""{"a":null}""") { it.bool("a") }
        refusedMember("""{"a":1}""") { it.text("a") }
        refusedMember("""{"a":"1"}""") { it.long("a") }
        refusedMember("""{"a":1.0}""") { it.long("a") }
        refusedMember("""{"a":1e3}""") { it.long("a") }
        refusedMember("""{"a":9223372036854775808}""") { it.long("a") }
        refusedMember("""{"a":"true"}""") { it.bool("a") }
        refusedMember("""{"a":{}}""") { it.list("a") }
        refusedMember("""{"a":1,"b":2}""") {
            it.long("a")
            it.end()
        }
    }
}
