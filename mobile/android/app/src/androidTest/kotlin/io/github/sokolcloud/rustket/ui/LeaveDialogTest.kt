package io.github.sokolcloud.rustket.ui

import android.content.res.Configuration
import android.content.res.Resources
import android.graphics.Bitmap
import android.os.LocaleList
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.runtime.key
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.Leave
import io.github.sokolcloud.rustket.app.LeaveAsk
import io.github.sokolcloud.rustket.app.LeaveStep
import io.github.sokolcloud.rustket.app.UnsentKinds
import io.github.sokolcloud.rustket.l10n.textResolver
import java.io.File
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * What is said before what was typed goes: the sign-out's question, the password's warning with that
 * sentence, and the removal's confirmation, at a normal and a 200 % font, in English and Russian: the
 * sentence and both buttons can be brought on the screen. Leaves pictures in the app's external
 * files, `leave/`.
 */
@RunWith(AndroidJUnit4::class)
class LeaveDialogTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    @Test
    fun theSentenceAndTheButtonsCanBeReached() {
        val out = File(instrumentation.targetContext.getExternalFilesDir(null), "leave").apply { deleteRecursively(); mkdirs() }
        val unsent = UnsentKinds.UNKNOWN
        val asks = listOf(
            "sign-out" to LeaveAsk("s1", Leave.LOGOUT, LeaveStep.UNSENT, 1, unsent = unsent),
            "password" to LeaveAsk("s1", Leave.LOGOUT, LeaveStep.WARNING, 1, unsent = unsent),
            "removal" to LeaveAsk("s1", Leave.REMOVE, LeaveStep.CONFIRM, 1, unsent = unsent),
        )
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            // The resources can outlive this activity in the process: the next class gets them as they were.
            lateinit var first: Configuration
            scenario.onActivity { first = Configuration(it.resources.configuration) }
            try {
                for (language in listOf("en", "ru")) for (font in listOf(1f, 2f)) for ((what, ask) in asks) {
                    val name = "$what-$language-${(font * 100).toInt()}"
                    lateinit var texts: Resources
                    lateinit var sentence: String
                    scenario.onActivity { activity ->
                        // A dialog is a window of its own: it takes the language and the font from the activity.
                        val configuration = Configuration(activity.resources.configuration).apply {
                            setLocales(LocaleList(Locale.forLanguageTag(language)))
                            fontScale = font
                        }
                        @Suppress("DEPRECATION")
                        activity.resources.updateConfiguration(configuration, activity.resources.displayMetrics)
                        val configured = activity.createConfigurationContext(configuration)
                        texts = configured.resources
                        sentence = textResolver(configured).resolve(unsent.sentence())
                        activity.setContent {
                            key(name) {
                                RustketTheme(darkTheme = false) {
                                    ProvideTexts {
                                        LeaveDialog(ask, "Mountain Rescue", toSave = true, signedOut = false, onCancel = {}, onSave = {}, onAnyway = {}, onRemove = {})
                                    }
                                }
                            }
                        }
                    }
                    instrumentation.waitForIdleSync()
                    val removal = ask.leave == Leave.REMOVE
                    val buttons = listOf(if (removal) R.string.app_remove_confirm else R.string.e2e_sign_out_anyway, if (removal) R.string.app_cancel else R.string.e2e_cancel)
                    for (button in buttons) assertTrue("$name: a button", waitFor { shown(texts.getString(button)) })
                    picture(File(out, "$name-top.png"))
                    assertTrue("$name: the sentence", reach(sentence))
                    while (scroll()) Thread.sleep(300)
                    picture(File(out, "$name-end.png"))
                }
            } finally {
                scenario.onActivity {
                    @Suppress("DEPRECATION")
                    it.resources.updateConfiguration(first, it.resources.displayMetrics)
                }
            }
            scenario.onActivity {
                val now = it.resources.configuration
                assertEquals("left behind", first.locales to first.fontScale, now.locales to now.fontScale)
            }
        }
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

    private fun shown(text: String): Boolean =
        nodes(instrumentation.uiAutomation.rootInActiveWindow).any { it.text?.toString() == text && it.isVisibleToUser }

    private fun scroll(): Boolean = nodes(instrumentation.uiAutomation.rootInActiveWindow)
        .firstOrNull { it.isScrollable }?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) == true

    private fun reach(text: String): Boolean = waitFor {
        if (shown(text)) return@waitFor true
        scroll()
        false
    }

    private fun picture(file: File) {
        // The scroll settles: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        file.outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
