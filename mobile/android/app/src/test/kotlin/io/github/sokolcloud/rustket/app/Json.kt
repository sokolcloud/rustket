package io.github.sokolcloud.rustket.app

/** What a JSON text or a member of a rule table is not: the message says what and where. */
class JsonException(message: String) : Exception(message)

/**
 * A JSON value (RFC 8259), read strictly for the rule tables of `mobile/rules`: the test
 * classpath has no JSON library. Refused as well as every syntax error: a member named twice in
 * one object, a lone surrogate, anything after the value.
 */
sealed interface Json {
    data object Null : Json

    data class Bool(val value: Boolean) : Json

    /** As written: a table's reader decides which numbers it takes. */
    data class Number(val text: String) : Json

    data class Text(val value: String) : Json

    data class Array(val items: List<Json>) : Json

    data class Object(val members: Map<String, Json>) : Json

    companion object {
        fun parse(text: String): Json = JsonParser(text).document()
    }
}

private class JsonParser(private val text: String) {
    private var at = 0

    fun document(): Json {
        val value = value()
        space()
        if (at != text.length) fail("text after the value")
        return value
    }

    private fun fail(what: String): Nothing = throw JsonException("$what at character $at")

    private fun space() {
        while (at < text.length && text[at] in " \t\r\n") at++
    }

    private fun next(): Char = if (at < text.length) text[at] else fail("the text ends")

    /** Steps over [c] after white space; false when something else stands there. */
    private fun skip(c: Char): Boolean {
        space()
        if (next() != c) return false
        at++
        return true
    }

    private fun value(): Json {
        space()
        return when (next()) {
            '{' -> obj()
            '[' -> array()
            '"' -> Json.Text(string())
            't' -> word("true", Json.Bool(true))
            'f' -> word("false", Json.Bool(false))
            'n' -> word("null", Json.Null)
            else -> number()
        }
    }

    private fun word(word: String, value: Json): Json {
        if (!text.startsWith(word, at)) fail("no value")
        at += word.length
        return value
    }

    private fun number(): Json {
        val found = NUMBER.matchAt(text, at) ?: fail("no value")
        at = found.range.last + 1
        // "01" and "1.": what is left of them is no separator.
        if (at < text.length && (text[at].isLetterOrDigit() || text[at] in ".+-")) fail("no number")
        return Json.Number(found.value)
    }

    private fun array(): Json {
        at++
        val items = ArrayList<Json>()
        if (skip(']')) return Json.Array(items)
        while (true) {
            items += value()
            if (skip(']')) return Json.Array(items)
            if (!skip(',')) fail("no comma")
        }
    }

    private fun obj(): Json {
        at++
        val members = LinkedHashMap<String, Json>()
        if (skip('}')) return Json.Object(members)
        while (true) {
            space()
            if (next() != '"') fail("no member name")
            val name = string()
            if (name in members) fail("the member \"$name\" a second time")
            if (!skip(':')) fail("no colon")
            members[name] = value()
            if (skip('}')) return Json.Object(members)
            if (!skip(',')) fail("no comma")
        }
    }

    private fun string(): String {
        at++
        val out = StringBuilder()
        while (true) {
            val c = next()
            when {
                c == '"' -> break
                c < ' ' -> fail("a control character in a string")
                c == '\\' -> {
                    at++
                    out.append(escaped())
                }
                else -> out.append(c)
            }
            at++
        }
        at++
        var i = 0
        while (i < out.length) {
            val pair = i + 1 < out.length && Character.isSurrogatePair(out[i], out[i + 1])
            if (out[i].isSurrogate() && !pair) fail("a lone surrogate in the string before")
            i += if (pair) 2 else 1
        }
        return out.toString()
    }

    /** The character an escape stands for; leaves [at] on the escape's last character. */
    private fun escaped(): Char = when (next()) {
        '"' -> '"'
        '\\' -> '\\'
        '/' -> '/'
        'b' -> '\b'
        'f' -> '\u000C'
        'n' -> '\n'
        'r' -> '\r'
        't' -> '\t'
        'u' -> {
            val hex = HEX.matchAt(text, at + 1)?.value ?: fail("no four hex digits")
            at += hex.length
            hex.toInt(16).toChar()
        }
        else -> fail("an unknown escape")
    }

    private companion object {
        val NUMBER = Regex("""-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?""")
        val HEX = Regex("[0-9a-fA-F]{4}")
    }
}

/**
 * The members of the object [json], each taken once; [where] names it in an error. A missing
 * member, one of another type and, at [end], one nobody took is an error.
 */
class JsonMembers(json: Json, private val where: String) {
    private val left = ((json as? Json.Object) ?: throw JsonException("$where: no object")).members.toMutableMap()

    fun value(name: String): Json = left.remove(name) ?: throw JsonException("$where: no member \"$name\"")

    fun textOrNull(name: String): String? = when (val v = value(name)) {
        is Json.Null -> null
        is Json.Text -> v.value
        else -> wrong(name, "string")
    }

    fun text(name: String): String = textOrNull(name) ?: wrong(name, "string")

    /** The string [name], or null when the object has no such member. */
    fun textOrAbsent(name: String): String? = if (name in left) text(name) else null

    fun bool(name: String): Boolean = (value(name) as? Json.Bool ?: wrong(name, "true or false")).value

    /** A whole number, written without a fraction or an exponent. */
    fun longOrNull(name: String): Long? = when (val v = value(name)) {
        is Json.Null -> null
        is Json.Number -> v.text.toLongOrNull() ?: wrong(name, "whole number")
        else -> wrong(name, "whole number")
    }

    fun long(name: String): Long = longOrNull(name) ?: wrong(name, "whole number")

    fun list(name: String): List<Json> = (value(name) as? Json.Array ?: wrong(name, "array")).items

    fun end() {
        if (left.isNotEmpty()) throw JsonException("$where: unknown members ${left.keys}")
    }

    private fun wrong(name: String, wanted: String): Nothing = throw JsonException("$where: \"$name\" is no $wanted")
}
