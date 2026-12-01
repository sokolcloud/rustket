package io.github.sokolcloud.rustket.l10n

import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TextArg
import io.github.sokolcloud.rustket.ffi.TextLabel
import io.github.sokolcloud.rustket.ffi.TextValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Locale

class TextResolverTest {
    /** Russian's CLDR integer rule, as Android's ICU applies it (absolute value). */
    private fun ruCategory(quantity: Int): String {
        val n = Math.abs(quantity.toLong())
        val (m10, m100) = n % 10 to n % 100
        return when {
            m10 == 1L && m100 != 11L -> "one"
            m10 in 2L..4L && m100 !in 12L..14L -> "few"
            else -> "many"
        }
    }

    /** Formats as `Resources` does: always through `String.format`, in the source's locale. */
    private class FakeSource(
        val strings: Map<Int, String>,
        val plurals: Map<Int, Map<String, String>>,
        val category: (Int) -> String,
        val locale: Locale,
    ) : StringSource {
        val quantities = mutableListOf<Int>()

        override fun string(res: Int, args: Array<Any>): String =
            String.format(locale, strings.getValue(res), *args)

        override fun plural(res: Int, quantity: Int, args: Array<Any>): String {
            quantities += quantity
            val items = plurals.getValue(res)
            val template = items[category(quantity)] ?: items.getValue("other")
            return String.format(locale, template, *args)
        }
    }

    private val table = mapOf(
        "preview.author" to L10nEntry(1, false, listOf("author", "text")),
        "preview.you" to L10nEntry(2, false, listOf("text")),
        "preview.file" to L10nEntry(3, false, listOf()),
        "mobile.preview.named" to L10nEntry(4, false, listOf("label", "name")),
        "typing.and_others" to L10nEntry(5, true, listOf("count", "first")),
        "typing.typing_many" to L10nEntry(6, false, listOf("names")),
        "percent" to L10nEntry(7, false, listOf()),
    )

    private val ruSource = FakeSource(
        strings = mapOf(
            // A translation that puts the arguments the other way round.
            1 to "%2\$s — пишет %1\$s",
            2 to "Вы: %1\$s",
            3 to "Файл",
            4 to "%1\$s: %2\$s",
            6 to "%1\$s печатают…",
            7 to "100%% готово",
        ),
        plurals = mapOf(
            5 to mapOf(
                "one" to "%2\$s и ещё %1\$d участник",
                "few" to "%2\$s и ещё %1\$d участника",
                "many" to "%2\$s и ещё %1\$d участников",
                "other" to "%2\$s и ещё %1\$d участника",
            ),
        ),
        category = ::ruCategory,
        locale = Locale.forLanguageTag("ru"),
    )

    private val logs = mutableListOf<String>()
    private val resolver = TextResolver(ruSource, { table[it] }, { logs += it })

    private fun text(name: String, value: String) = TextArg(name, TextValue.Text(value))
    private fun count(value: Long) = TextArg("count", TextValue.Count(value))
    private fun nested(name: String, value: LocalizedText) =
        TextArg(name, TextValue.Localized(value))

    @Test
    fun argumentsGoByNameInTheTablesOrder() {
        // The facade's order (text, author) differs from the table's and the translation's.
        val t = LocalizedText("preview.author", listOf(text("text", "привет"), text("author", "bob")))
        assertEquals("привет — пишет bob", resolver.resolve(t))
        assertTrue(logs.isEmpty())
    }

    @Test
    fun aCountSelectsTheRussianFormAndPrintsAsANumber() {
        val expected = mapOf(
            0L to "участников", 1L to "участник", 2L to "участника", 5L to "участников",
            11L to "участников", 21L to "участник", 22L to "участника", 25L to "участников",
            101L to "участник", 111L to "участников", 112L to "участников", 1004L to "участника",
        )
        for ((n, word) in expected) {
            val t = LocalizedText("typing.and_others", listOf(text("first", "alice"), count(n)))
            assertEquals("$n", "alice и ещё $n $word", resolver.resolve(t))
        }
        // Beyond Int: the number prints in full, the form follows its last digits.
        val big = LocalizedText(
            "typing.and_others",
            listOf(text("first", "a"), count(Long.MAX_VALUE)),
        )
        assertEquals("a и ещё ${Long.MAX_VALUE} участников", resolver.resolve(big)) // ...807
        val big21 = LocalizedText("typing.and_others", listOf(text("first", "a"), count(5_000_000_021)))
        assertEquals("a и ещё 5000000021 участник", resolver.resolve(big21))
        // A negative count (never sent) goes by its absolute value, as Android's rules do.
        val negative = LocalizedText("typing.and_others", listOf(text("first", "a"), count(-2)))
        assertEquals("a и ещё -2 участника", resolver.resolve(negative))
        assertTrue(logs.isEmpty())
    }

    @Test
    fun quantityKeepsTheCategoryOfLargeCounts() {
        assertEquals(5, TextResolver.quantity(5))
        assertEquals(-3, TextResolver.quantity(-3))
        assertEquals(Int.MAX_VALUE, TextResolver.quantity(Int.MAX_VALUE.toLong()))
        for (n in listOf(Long.MAX_VALUE, Long.MIN_VALUE, 3_000_000_001, 3_000_000_011, 4_000_000_000)) {
            val q = TextResolver.quantity(n)
            assertTrue("$n", q >= 1_000_000)
            assertEquals("$n", Math.abs(n % 100), (q % 100).toLong())
            // Whole millions stay whole millions (Spanish `many`), and nothing becomes 1.
            assertEquals("$n", n % 1_000_000 == 0L, q % 1_000_000 == 0)
        }
    }

    @Test
    fun nestedTextIsResolvedFirst() {
        val named = LocalizedText(
            "mobile.preview.named",
            listOf(nested("label", LocalizedText("preview.file", listOf())), text("name", "plan.pdf")),
        )
        val t = LocalizedText("preview.you", listOf(nested("text", named)))
        assertEquals("Вы: Файл: plan.pdf", resolver.resolve(t))
        assertEquals("Вы: Файл: plan.pdf", resolver.resolve(TextLabel.Localized(t)))
    }

    @Test
    fun verbatimLabelsAndInsertedTextComeOutLiterally() {
        val tricky = "100% %s %1\$s %d %n %% {x} \\ ' \" <b>"
        assertEquals(tricky, resolver.resolve(TextLabel.Verbatim(tricky)))
        val t = LocalizedText("preview.author", listOf(text("author", tricky), text("text", tricky)))
        assertEquals("$tricky — пишет $tricky", resolver.resolve(t))
        // A text without arguments is formatted too: `%%` is one `%`.
        assertEquals("100% готово", resolver.resolve(LocalizedText("percent", listOf())))
    }

    @Test
    fun anUnknownKeyIsShownAsItselfAndLoggedOnce() {
        val t = LocalizedText("sidebar.no_such_key", listOf(text("text", "secret 4711")))
        assertEquals("sidebar.no_such_key", resolver.resolve(t))
        assertEquals("sidebar.no_such_key", resolver.resolve(t))
        assertEquals(listOf("l10n: unknown key sidebar.no_such_key"), logs)
        // Nested: the outer text still resolves.
        val outer = LocalizedText("preview.you", listOf(nested("text", t)))
        assertEquals("Вы: sidebar.no_such_key", resolver.resolve(outer))
        assertEquals(1, logs.size)
    }

    @Test
    fun missingAndExtraArguments() {
        // A missing argument is empty (a missing count is 0), reported once without values.
        val t = LocalizedText("preview.author", listOf(text("text", "secret 4711"), text("extra", "x")))
        assertEquals("secret 4711 — пишет ", resolver.resolve(t))
        assertEquals("secret 4711 — пишет ", resolver.resolve(t))
        assertEquals(listOf("l10n: preview.author lacks the argument author"), logs)
        val noCount = LocalizedText("typing.and_others", listOf(text("first", "a")))
        assertEquals("a и ещё 0 участников", resolver.resolve(noCount))
        // A count given as text: the key, never a crash.
        val wrong = LocalizedText("typing.and_others", listOf(text("first", "a"), text("count", "3")))
        assertEquals("typing.and_others", resolver.resolve(wrong))
        // A count where text is expected prints as a number.
        val asText = LocalizedText("typing.typing_many", listOf(TextArg("names", TextValue.Count(3))))
        assertEquals("3 печатают…", resolver.resolve(asText))
        assertTrue(logs.none { it.contains("4711") })
    }

    @Test
    fun aDuplicateArgumentNameTakesTheFirst() {
        val t = LocalizedText("preview.you", listOf(text("text", "first"), text("text", "second")))
        assertEquals("Вы: first", resolver.resolve(t))
    }

    @Test
    fun aTranslationThatDoesNotFormatShowsTheKey() {
        // A template whose arguments do not match its table entry (a generator bug).
        val broken = object : StringSource {
            override fun string(res: Int, args: Array<Any>): String =
                String.format(Locale.ROOT, "%1\$d and %3\$s", *args)

            override fun plural(res: Int, quantity: Int, args: Array<Any>): String =
                String.format(Locale.ROOT, "%1\$d and %3\$s", *args)
        }
        val r = TextResolver(broken, { table[it] }, { logs += it })
        val t = LocalizedText("preview.you", listOf(text("text", "secret 4711")))
        assertEquals("preview.you", r.resolve(t))
        assertEquals("preview.you", r.resolve(t))
        val p = LocalizedText("typing.and_others", listOf(text("first", "secret 4711"), count(2)))
        assertEquals("typing.and_others", r.resolve(p))
        assertEquals(2, logs.size)
        assertTrue(logs.toString(), logs.none { it.contains("4711") })
    }

    @Test
    fun aSelfNestingTextEnds() {
        var t = LocalizedText("preview.file", listOf())
        repeat(20) { t = LocalizedText("preview.you", listOf(nested("text", t))) }
        val shown = resolver.resolve(t)
        assertTrue(shown, shown.endsWith("preview.you"))
    }
}
