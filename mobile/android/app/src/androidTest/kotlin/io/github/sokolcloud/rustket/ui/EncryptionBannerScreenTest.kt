package io.github.sokolcloud.rustket.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Rect
import android.os.Build
import android.os.LocaleList
import android.view.View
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
import io.github.sokolcloud.rustket.app.EncryptionBanner
import io.github.sokolcloud.rustket.app.EncryptionBannerKind
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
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
 * The encryption banner of each kind, 360 dp wide in the five languages (in Russian 411 dp too), light and dark: one
 * row, and what its parts say and do. Leaves its pictures in the app's external files, `encryption-banner/`.
 */
@RunWith(AndroidJUnit4::class)
class EncryptionBannerScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    /** Two screens: at a large font not all fit on one. */
    private val pages = mapOf(
        "open" to listOf(Encryption.PassphraseToSave, Encryption.PassphraseNeeded(false), Encryption.ReadOnly),
        "failed" to listOf(Encryption.Failed(EncryptionFailure.STORAGE, false), Encryption.Failed(EncryptionFailure.KEYS_UNUSABLE, true)),
    ).mapValues { (_, states) ->
        // Of the two failures the second one's retry runs: its button is off.
        states.map { EncryptionRules.banner(it, hidden = false, retryInFlight = it is Encryption.Failed && it.failure == EncryptionFailure.KEYS_UNUSABLE)!! }
    }

    @Test
    fun oneRowOfEachKind() {
        (instrumentation.targetContext.applicationContext as RustketApp).acceptTermsForTest()
        val out = File(instrumentation.targetContext.getExternalFilesDir(null), "encryption-banner").apply { deleteRecursively(); mkdirs() }
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            for ((language, width) in listOf("ru" to 411, "ru" to 360, "en" to 360, "es" to 360, "th" to 360, "zh" to 360)) {
                for (font in listOf(1f, 1.3f, 1.5f, 2f)) for (dark in listOf(false, true)) for ((page, banners) in pages) {
                    val name = listOf(language, width, (font * 100).toInt(), if (dark) "dark" else "light", page).joinToString("-")
                    val heights = ConcurrentHashMap<Int, Int>()
                    val actions = AtomicInteger()
                    val laters = AtomicInteger()
                    lateinit var texts: TextResolver
                    lateinit var later: String
                    var touch = 0
                    var whole = 0
                    scenario.onActivity { activity ->
                        val configuration = Configuration(activity.resources.configuration).apply {
                            setLocales(LocaleList(Locale.forLanguageTag(language)))
                            fontScale = font
                        }
                        val context = activity.createConfigurationContext(configuration)
                        texts = textResolver(context)
                        later = context.getString(R.string.e2e_later)
                        activity.setContent {
                            // The font as the system scales it, not linear from Android 14 on.
                            val density = Density(context)
                            touch = with(density) { 48.dp.roundToPx() }
                            whole = with(density) { width.dp.roundToPx() }
                            CompositionLocalProvider(LocalContext provides context, LocalConfiguration provides configuration, LocalDensity provides density) {
                                RustketTheme(darkTheme = dark) {
                                    key(name) {
                                        ProvideTexts {
                                            Surface(Modifier.fillMaxSize()) {
                                                Column(Modifier.safeDrawingPadding()) {
                                                    banners.forEachIndexed { i, banner ->
                                                        Box(Modifier.width(width.dp).onSizeChanged { heights[i] = it.height }) {
                                                            EncryptionBannerView(banner, onAction = actions::incrementAndGet, onLater = laters::incrementAndGet)
                                                        }
                                                    }
                                                    // Tells these banners from those of the case before.
                                                    Text(name)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // What a screen reader hears, each once: the words, then the cross or Retry.
                    val stops = banners.flatMap { b ->
                        listOfNotNull(b.text, b.detail).map(texts::resolve) +
                            listOfNotNull(later.takeIf { b.later }, b.action?.takeIf { b.kind == EncryptionBannerKind.FAILED }?.let(texts::resolve))
                    } + name
                    val heard = waitFor { stops() == stops }
                    assertTrue("$name: $stops, not ${stops()}", heard)
                    picture(File(out, "$name.png"))
                    val words = nodes().filter { it.liveRegion == View.ACCESSIBILITY_LIVE_REGION_POLITE }
                    assertEquals(name, banners.size, words.size)
                    for ((i, banner) in banners.withIndex()) check("$name, ${banner.kind}", banner, words[i], heights.getValue(i), texts, later, font, width, touch, whole)
                    for (node in nodes().filter { it.isClickable && it.isEnabled }) node.performAction(AccessibilityNodeInfo.ACTION_CLICK)
                    // Save and enter, and the one Retry that is on.
                    val expected = if (page == "open") 2 to 1 else 1 to 0
                    val done = waitFor { actions.get() to laters.get() == expected }
                    assertTrue("$name: $actions actions, $laters laters", done)
                }
            }
        }
    }

    private fun check(
        name: String, banner: EncryptionBanner, words: AccessibilityNodeInfo, height: Int, texts: TextResolver, later: String,
        font: Float, width: Int, touch: Int, whole: Int,
    ) {
        val opens = banner.kind == EncryptionBannerKind.SAVE || banner.kind == EncryptionBannerKind.ENTER
        assertEquals(name, opens, words.isClickable)
        val at = bounds(words)
        if (opens) {
            assertEquals(name, texts.resolve(banner.action!!), words.actionList.first { it.id == AccessibilityNodeInfo.ACTION_CLICK }.label?.toString())
            assertEquals("$name: the words' button has the whole height", height, at.height())
            assertTrue("$name: $height", height >= touch)
        }
        when (banner.kind) {
            EncryptionBannerKind.SAVE -> {
                assertEquals(name, whole, at.width())
                // Larger, the words may wrap: the pictures show it. Before Android 14 the font grows linearly, and the Spanish ones wrap at 130 %.
                val oneLine = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) 1.3f else 1f
                if (font <= oneLine) assertEquals(name, touch, height)
            }
            EncryptionBannerKind.ENTER -> beside(name, at, button(at, later), touch)
            EncryptionBannerKind.FAILED -> {
                val retry = button(at, texts.resolve(banner.action!!))
                assertEquals(name, banner.actionEnabled, retry.isEnabled)
                if (LargeFont.retryUnder(font, width.toFloat())) {
                    assertTrue("$name: $at, ${bounds(retry)}", bounds(retry).top >= at.bottom)
                } else {
                    beside(name, at, retry, touch)
                    assertTrue("$name: ${at.width()} of $whole", at.width() >= whole * 0.48)
                }
            }
            EncryptionBannerKind.READ_ONLY -> assertEquals(name, whole, at.width())
        }
    }

    /** [button] at the end of the row of [words], in the middle of its height, large enough for a finger. */
    private fun beside(name: String, words: Rect, button: AccessibilityNodeInfo, touch: Int) {
        val at = bounds(button)
        assertTrue("$name: $words, $at", at.left >= words.right && Math.abs(at.centerY() - words.centerY()) <= 1)
        assertTrue("$name: $at", at.width() >= touch && at.height() >= touch)
    }

    /** The first part beside or below [words] that says [label] and nothing else. */
    private fun button(words: Rect, label: String): AccessibilityNodeInfo =
        nodes().first { n -> bounds(n).bottom > words.top && nodes(n).mapNotNull(::own) == listOf(label) }

    private fun own(node: AccessibilityNodeInfo): String? = (node.contentDescription ?: node.text)?.toString()?.ifEmpty { null }

    private fun bounds(node: AccessibilityNodeInfo): Rect = Rect().also(node::getBoundsInScreen)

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

    /** What is said, in its order. */
    private fun stops(): List<String> = nodes().mapNotNull(::own)

    private fun picture(file: File) {
        // The theme settles: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        file.outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
