package io.github.sokolcloud.rustket.l10n

import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TextLabel
import io.github.sokolcloud.rustket.ffi.TextValue
import java.util.IllegalFormatException
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.abs

/**
 * An exported key in the generated [L10nTable]: its string or plurals resource, and the names of
 * its arguments in format order (`%1$s` is `args[0]`). In a plural group the argument `count`
 * selects the form and prints as a number (`%N$d`).
 */
class L10nEntry(val res: Int, val plural: Boolean, val args: List<String>)

/**
 * Where the resolver takes the formatted strings from: [ResourcesStringSource] in the app, a fake
 * in JVM tests. Both always format, also without arguments (`%%` is a literal `%`).
 */
interface StringSource {
    /** The string resource [res] formatted with [args] (`Resources.getString(res, *args)`). */
    fun string(res: Int, args: Array<Any>): String

    /** The plurals resource [res] for [quantity], formatted with [args]. */
    fun plural(res: Int, quantity: Int, args: Array<Any>): String
}

/**
 * Turns the facade's [LocalizedText] and [TextLabel] into the text a user sees. Arguments are
 * matched by name; a nested [LocalizedText] is resolved first; inserted text is never parsed as a
 * format. An unknown key comes out as the key itself (a key missing from
 * `mobile/locales/allowlist.txt` shows on screen instead of crashing); a missing argument as
 * empty text (`0` for a count). Each such problem is reported once per resolver to [debugLog], by
 * key and argument name only, never with argument values: a screen keeps its resolver (one per
 * configuration) instead of making one per use.
 */
class TextResolver(
    private val source: StringSource,
    private val lookup: (String) -> L10nEntry? = L10nTable::entry,
    private val debugLog: (String) -> Unit = {},
) {
    private val reported: MutableSet<String> = ConcurrentHashMap.newKeySet()

    fun resolve(label: TextLabel): String = when (label) {
        is TextLabel.Localized -> resolve(label.text)
        is TextLabel.Verbatim -> label.text
    }

    fun resolve(text: LocalizedText): String = resolve(text, 0)

    private fun resolve(text: LocalizedText, depth: Int): String {
        val entry = lookup(text.key)
        if (entry == null) {
            report(text.key, "l10n: unknown key ${text.key}")
            return text.key
        }
        if (depth >= MAX_DEPTH) {
            report(text.key, "l10n: ${text.key} nested deeper than $MAX_DEPTH")
            return text.key
        }
        val args = arrayOfNulls<Any>(entry.args.size)
        for ((i, name) in entry.args.withIndex()) {
            val numeric = entry.plural && name == COUNT
            val value = text.args.firstOrNull { it.name == name }?.value
            args[i] = when {
                value == null -> {
                    report("${text.key}#$name", "l10n: ${text.key} lacks the argument $name")
                    if (numeric) 0L else ""
                }
                value is TextValue.Count -> if (numeric) value.value else value.value.toString()
                numeric -> {
                    report("${text.key}#$name", "l10n: ${text.key}: $name is not a count")
                    return text.key
                }
                value is TextValue.Text -> value.value
                value is TextValue.Localized -> resolve(value.value, depth + 1)
                else -> ""
            }
        }
        val formatArgs = args.requireNoNulls()
        return try {
            if (entry.plural) {
                val count = text.args.firstOrNull { it.name == COUNT }?.value
                val n = (count as? TextValue.Count)?.value ?: 0L
                source.plural(entry.res, quantity(n), formatArgs)
            } else {
                source.string(entry.res, formatArgs)
            }
        } catch (e: IllegalFormatException) {
            // A translation that does not match its table entry: a generator bug.
            report(text.key, "l10n: ${text.key} does not format: ${e.javaClass.simpleName}")
            text.key
        }
    }

    private fun report(id: String, message: String) {
        if (reported.add(id)) debugLog(message)
    }

    companion object {
        /** The argument that selects a plural form. */
        const val COUNT = "count"

        /** Deeper nesting than the facade ever builds ends the resolution. */
        const val MAX_DEPTH = 8

        /**
         * The quantity Android selects a plural form by. A count outside `Int` keeps its last six
         * digits above a million, which keeps its category in every language exported (they
         * depend on `n == 1`, `n % 10`, `n % 100` and whole millions); the text still prints the
         * full number. Negative counts (the facade sends none) go by their absolute value, as
         * Android's rules do.
         */
        fun quantity(n: Long): Int = if (n in Int.MIN_VALUE..Int.MAX_VALUE) {
            n.toInt()
        } else {
            (1_000_000L + abs(n % 1_000_000L)).toInt()
        }
    }
}
