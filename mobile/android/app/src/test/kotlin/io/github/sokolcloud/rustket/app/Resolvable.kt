package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.l10n.L10nTable
import io.github.sokolcloud.rustket.l10n.StringSource
import io.github.sokolcloud.rustket.l10n.TextResolver
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue

/**
 * Fails unless [text] names a generated key whose arguments are exactly the ones given (the
 * count of a plural group as a number), nested texts included, and the resolver reports no
 * problem with it.
 */
fun assertResolvable(text: LocalizedText) {
    val entry = L10nTable.entry(text.key)
        ?: throw AssertionError("${text.key} is not generated (mobile/locales/allowlist.txt)")
    assertEquals("arguments of ${text.key}", entry.args.toSet(), text.args.map { it.name }.toSet())
    for (arg in text.args) {
        val value = arg.value
        if (entry.plural && arg.name == TextResolver.COUNT) {
            assertTrue("${text.key}: ${arg.name} must be a count", value is TextValue.Count)
        }
        if (value is TextValue.Localized) assertResolvable(value.value)
    }
    val problems = mutableListOf<String>()
    TextResolver(FakeSource, debugLog = { problems += it }).resolve(text)
    assertTrue("${text.key}: $problems", problems.isEmpty())
}

/** Formats nothing: resource id and arguments, enough to see that the resolver got that far. */
object FakeSource : StringSource {
    override fun string(res: Int, args: Array<Any>): String = "$res${args.toList()}"

    override fun plural(res: Int, quantity: Int, args: Array<Any>): String = "$res#$quantity${args.toList()}"
}
