package io.github.sokolcloud.rustket.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.LocaleList
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.acceptTermsForTest
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.UnreadBar
import io.github.sokolcloud.rustket.l10n.TextResolver
import io.github.sokolcloud.rustket.l10n.textResolver
import java.io.File
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The unread bar 360 dp wide in the five languages, light and dark: one line of 48 dp up to a 130 % font, two stops
 * that say and do what they should. Leaves its pictures in the app's external files, `unread-bar/`.
 */
@RunWith(AndroidJUnit4::class)
class UnreadBarScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val bars = listOf(UnreadBar(null, canJump = true), UnreadBar(128, canJump = true), UnreadBar(null, canJump = false), UnreadBar(128, canJump = false))

    @Test
    fun oneLineOfTwoStops() {
        (instrumentation.targetContext.applicationContext as RustketApp).acceptTermsForTest()
        val out = File(instrumentation.targetContext.getExternalFilesDir(null), "unread-bar").apply { deleteRecursively(); mkdirs() }
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            for (language in listOf("en", "ru", "es", "th", "zh")) for (font in listOf(1f, 1.3f, 2f)) for (dark in listOf(false, true)) {
                val name = listOf(language, if (dark) "dark" else "light", (font * 100).toInt()).joinToString("-")
                val heights = ConcurrentHashMap<Int, Int>()
                val jumps = AtomicInteger()
                val reads = AtomicInteger()
                lateinit var texts: TextResolver
                lateinit var read: String
                var row = 0
                scenario.onActivity { activity ->
                    val configuration = Configuration(activity.resources.configuration).apply {
                        setLocales(LocaleList(Locale.forLanguageTag(language)))
                        fontScale = font
                    }
                    val context = activity.createConfigurationContext(configuration)
                    texts = textResolver(context)
                    read = context.getString(R.string.room_timeline_mark_read)
                    activity.setContent {
                        // The font as the system scales it, not linear from Android 14 on.
                        val density = Density(context)
                        row = with(density) { 48.dp.roundToPx() }
                        CompositionLocalProvider(LocalContext provides context, LocalConfiguration provides configuration, LocalDensity provides density) {
                            RustketTheme(darkTheme = dark) {
                                key(name) {
                                    ProvideTexts {
                                        Surface(Modifier.fillMaxSize()) {
                                            Column(Modifier.safeDrawingPadding()) {
                                                bars.forEachIndexed { i, bar ->
                                                    Box(Modifier.width(360.dp).onSizeChanged { heights[i] = it.height }) {
                                                        UnreadBarLine(bar, onJump = jumps::incrementAndGet, onMarkRead = reads::incrementAndGet)
                                                    }
                                                }
                                                // Tells these bars from those of the case before.
                                                Text(name)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                val said = bars.map { SpokenRules.unreadBar(texts.resolve(it.title), texts.resolve(it.words)) }
                val stops = said.flatMap { listOf(it, read) } + name
                assertTrue("$name: $stops, not ${stops()}", waitFor { stops() == stops })
                picture(File(out, "$name.png"))
                for (i in bars.indices) {
                    // Larger, the words may wrap: the pictures show it.
                    if (font <= 1.3f) assertEquals("$name, bar $i", row, heights[i])
                }
                val clicks = nodes().filter { it.isClickable }
                // Two that jump, and the four that mark the room read.
                assertEquals(name, 6, clicks.size)
                for (node in clicks) node.performAction(AccessibilityNodeInfo.ACTION_CLICK)
                assertTrue("$name: $jumps jumps, $reads reads", waitFor { jumps.get() == 2 && reads.get() == 4 })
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

    private fun nodes(from: AccessibilityNodeInfo? = instrumentation.uiAutomation.rootInActiveWindow): List<AccessibilityNodeInfo> =
        if (from == null) emptyList() else listOf(from) + (0 until from.childCount).flatMap { nodes(from.getChild(it)) }

    /** What a screen reader stops at, in its order. */
    private fun stops(): List<String> = nodes().mapNotNull { (it.contentDescription ?: it.text)?.toString()?.ifEmpty { null } }

    private fun picture(file: File) {
        // The theme settles: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        file.outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
