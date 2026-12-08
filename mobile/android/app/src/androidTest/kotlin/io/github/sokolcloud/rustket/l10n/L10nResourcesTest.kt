package io.github.sokolcloud.rustket.l10n

import android.content.Context
import android.content.res.Configuration
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TextArg
import io.github.sokolcloud.rustket.ffi.TextValue
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

/** The resolver over the real resources (aapt2's packaging, ICU's plural rules, `%d`). */
@RunWith(AndroidJUnit4::class)
class L10nResourcesTest {
    private fun resolver(tag: String): TextResolver {
        val app: Context = InstrumentationRegistry.getInstrumentation().targetContext
        val config = Configuration(app.resources.configuration)
        config.setLocale(Locale.forLanguageTag(tag))
        return textResolver(app.createConfigurationContext(config))
    }

    private fun text(name: String, value: String) = TextArg(name, TextValue.Text(value))

    private fun others(n: Long) =
        LocalizedText("typing.and_others", listOf(text("first", "alice"), TextArg("count", TextValue.Count(n))))

    private val file = LocalizedText(
        "preview.you",
        listOf(
            TextArg(
                "text",
                TextValue.Localized(
                    LocalizedText(
                        "mobile.preview.named",
                        listOf(
                            TextArg("label", TextValue.Localized(LocalizedText("preview.file", listOf()))),
                            text("name", "50% 'a' & <b>.pdf %s"),
                        ),
                    ),
                ),
            ),
        ),
    )

    @Test
    fun generatedLanguagesReadAsOnTheDesktop() {
        assertEquals("You: File: 50% 'a' & <b>.pdf %s", resolver("en").resolve(file))
        assertEquals("Вы: Файл: 50% 'a' & <b>.pdf %s", resolver("ru").resolve(file))
        val en = resolver("en")
        assertEquals("alice and 1 other", en.resolve(others(1)))
        assertEquals("alice and 21 others", en.resolve(others(21)))
        val ru = resolver("ru")
        for (n in listOf(1L, 2, 5, 21)) assertEquals("alice и ещё $n", ru.resolve(others(n)))
    }

    /** A device language that is not generated: English text with English rules and digits. */
    @Test
    fun otherLanguagesReadAsTheEnglishDefault() {
        for (tag in listOf("uk", "ja", "fr", "ar")) {
            val r = resolver(tag)
            assertEquals(tag, "alice and 1 other", r.resolve(others(1)))
            assertEquals(tag, "alice and 0 others", r.resolve(others(0)))
            assertEquals(tag, "alice and 21 others", r.resolve(others(21)))
            assertEquals(tag, "alice and 3 others", r.resolve(others(3)))
        }
    }
}
