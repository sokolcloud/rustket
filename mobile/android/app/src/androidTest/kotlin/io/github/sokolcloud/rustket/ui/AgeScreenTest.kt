package io.github.sokolcloud.rustket.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.LocaleList
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.age.PlayStore
import io.github.sokolcloud.rustket.app.AgeReason
import io.github.sokolcloud.rustket.app.AgeState
import io.github.sokolcloud.rustket.app.AgeTexts
import io.github.sokolcloud.rustket.ffi.legalLinks
import io.github.sokolcloud.rustket.l10n.textResolver
import java.io.File
import java.util.Locale
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Both screens of the closed app, light and dark, at a normal and a 200 % font, in English and
 * Russian: every text and button can be brought on the screen. Leaves a picture of the top
 * and of the end of each in the app's external files, `age/`.
 */
@RunWith(AndroidJUnit4::class)
class AgeScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    @Test
    fun everyButtonCanBeReached() {
        val out = File(instrumentation.targetContext.getExternalFilesDir(null), "age").apply { deleteRecursively(); mkdirs() }
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            for (language in listOf("en", "ru")) for (font in listOf(1f, 2f)) for (dark in listOf(false, true)) for (why in listOf(AgeReason.ADULTS, AgeReason.CONFIRM)) {
                val name = listOf(if (why === AgeReason.ADULTS) "adults" else "confirm", language, if (dark) "dark" else "light", (font * 100).toInt()).joinToString("-")
                lateinit var texts: List<String>
                scenario.onActivity { activity ->
                    val configuration = Configuration(activity.resources.configuration).apply {
                        setLocales(LocaleList(Locale.forLanguageTag(language)))
                        fontScale = font
                    }
                    val context = activity.createConfigurationContext(configuration)
                    texts = texts(context, why)
                    activity.setContent {
                        CompositionLocalProvider(
                            LocalContext provides context,
                            LocalConfiguration provides configuration,
                            LocalDensity provides Density(LocalDensity.current.density, font),
                        ) {
                            RustketTheme(darkTheme = dark) {
                                // Each its own: not scrolled as the one before it.
                                key(name) { ProvideTexts { AgeWindow(AgeState(why, unchanged = true), why, legalLinks(), onAgain = {}) } }
                            }
                        }
                    }
                }
                instrumentation.waitForIdleSync()
                assertTrue("$name: the title is shown", waitFor { shown(texts.first()) })
                picture(File(out, "$name-top.png"))
                for (text in texts) assertTrue("$name: $text", reach(text))
                while (scroll()) Thread.sleep(300)
                assertTrue("$name: the last button at the end", waitFor { shown(texts.last()) })
                picture(File(out, "$name-end.png"))
            }
        }
    }

    private fun texts(context: Context, why: AgeReason): List<String> {
        val resolver = textResolver(context)
        return listOf(AgeTexts.title(why)).plus(AgeTexts.body(why, PlayStore.NAME)).plus(AgeTexts.privacy(PlayStore.NAME)).map(resolver::resolve) +
            listOf(context.getString(R.string.legal_privacy), context.getString(R.string.legal_support), context.getString(R.string.mobile_age_unchanged)) +
            resolver.resolve(AgeTexts.open(PlayStore.NAME)) + context.getString(R.string.mobile_age_again)
    }

    private fun waitFor(condition: () -> Boolean): Boolean {
        val until = System.nanoTime() + 20_000_000_000
        while (System.nanoTime() < until) {
            if (condition()) return true
            Thread.sleep(100)
        }
        return false
    }

    private fun nodes(from: AccessibilityNodeInfo?): List<AccessibilityNodeInfo> =
        if (from == null) emptyList() else listOf(from) + (0 until from.childCount).flatMap { nodes(from.getChild(it)) }

    private fun find(text: String): AccessibilityNodeInfo? =
        nodes(instrumentation.uiAutomation.rootInActiveWindow).firstOrNull { it.text?.toString() == text }

    private fun shown(text: String): Boolean = find(text)?.isVisibleToUser == true

    /** Whether the column could be scrolled on, as TalkBack does it. */
    private fun scroll(): Boolean = nodes(instrumentation.uiAutomation.rootInActiveWindow)
        .firstOrNull { it.isScrollable }?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) == true

    /** Scrolls down until [text] is on the screen: what is outside it is not among the nodes. */
    private fun reach(text: String): Boolean = waitFor {
        if (shown(text)) return@waitFor true
        scroll()
        false
    }

    private fun picture(file: File) {
        // The scroll and the theme settle: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        file.outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
