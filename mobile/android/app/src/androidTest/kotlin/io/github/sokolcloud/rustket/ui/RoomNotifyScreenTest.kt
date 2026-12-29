package io.github.sokolcloud.rustket.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Rect
import android.os.LocaleList
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.acceptTermsForTest
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import java.io.File
import java.util.Locale
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * A room's notification settings 320 dp wide in the five languages, light and dark, at fonts of 1 and 2, and right to
 * left: four switches and four choices, each at least 48 dp high and inside the page, which say their state and change
 * the one thing they name; without a connection all disabled. Leaves its pictures in the app's external files,
 * `room-notify/`.
 */
@RunWith(AndroidJUnit4::class)
class RoomNotifyScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val shown = RoomNotifications(true, PhoneAlert.MENTIONS, PhoneAlert.ALL, false, true, false)

    private data class Case(val language: String, val dark: Boolean, val font: Float, val rtl: Boolean = false, val online: Boolean = true) {
        val name = listOf(language, if (dark) "dark" else "light", (font * 100).toInt(), if (rtl) "rtl" else "ltr", if (online) "online" else "offline").joinToString("-")
    }

    @Test
    fun everyControlSaysItsStateAndChangesOneThing() {
        (instrumentation.targetContext.applicationContext as RustketApp).acceptTermsForTest()
        val out = File(instrumentation.targetContext.getExternalFilesDir(null), "room-notify").apply { deleteRecursively(); mkdirs() }
        val cases = listOf("en", "ru", "es", "th", "zh").flatMap { l -> listOf(1f, 2f).flatMap { f -> listOf(false, true).map { Case(l, it, f) } } } +
            Case("en", dark = false, font = 1f, rtl = true) + Case("ru", dark = true, font = 2f, rtl = true) + Case("en", dark = false, font = 1f, online = false)
        ActivityScenario.launch(MainActivity::class.java).use { scenario -> for (case in cases) check(scenario, case, out) }
    }

    private fun check(scenario: ActivityScenario<MainActivity>, case: Case, out: File) {
        val changes = CopyOnWriteArrayList<RoomNotificationsChanges>()
        var row = 0
        var width = 0
        lateinit var labels: List<String>
        scenario.onActivity { activity ->
            val configuration = Configuration(activity.resources.configuration).apply {
                setLocales(LocaleList(Locale.forLanguageTag(case.language)))
                fontScale = case.font
            }
            val context = activity.createConfigurationContext(configuration)
            labels = listOf(
                R.string.mobile_room_notify_on, R.string.room_panel_alert_all, R.string.room_panel_alert_mentions, R.string.room_panel_alert_nothing,
                R.string.room_panel_mute_group_mentions, R.string.room_panel_show_counter, R.string.room_panel_show_mentions,
            ).map(context::getString)
            activity.setContent {
                val density = Density(context)
                row = with(density) { 48.dp.roundToPx() }
                width = with(density) { 320.dp.roundToPx() }
                CompositionLocalProvider(
                    LocalContext provides context,
                    LocalConfiguration provides configuration,
                    LocalDensity provides density,
                    LocalLayoutDirection provides if (case.rtl) LayoutDirection.Rtl else LayoutDirection.Ltr,
                ) {
                    RustketTheme(darkTheme = case.dark) {
                        key(case) {
                            ProvideTexts {
                                Surface(Modifier.fillMaxSize()) {
                                    Box(Modifier.safeDrawingPadding()) {
                                        Column(Modifier.width(320.dp).verticalScroll(rememberScrollState()).padding(horizontal = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                            // Tells this case from the one before.
                                            Text(case.name)
                                            NotifySettings(shown, case.online) { changes += it }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assertTrue("${case.name}: shown", waitFor { nodes().any { it.text?.toString() == case.name } && controls().isNotEmpty() })
        picture(File(out, "${case.name}.png"))
        // By the node: one half scrolled out says less.
        val seen = linkedMapOf<AccessibilityNodeInfo, String>()
        // Each is measured and tapped as it comes into view: what is below the fold comes with the scroll.
        var scrolled = false
        var places = emptyList<Pair<AccessibilityNodeInfo, Int>>()
        waitFor {
            // In the page's order: by their places, once two looks agree that nothing scrolls.
            val now = controls().sortedBy(::top)
            val rest = now.map { it to top(it) }
            if (rest != places) {
                places = rest
                return@waitFor false
            }
            for (c in now) if (c.isVisibleToUser && seen.putIfAbsent(c, words(c)) == null) {
                measure(case, c, row, width)
                if (case.online) c.performAction(AccessibilityNodeInfo.ACTION_CLICK)
            }
            if (seen.size < 8) scrolled = nodes().firstOrNull { it.isScrollable }?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) == true || scrolled
            seen.size == 8
        }
        if (scrolled) picture(File(out, "${case.name}-end.png"))
        assertEquals("${case.name}: ${seen.values}", 8, seen.size)
        // On, default, all, mentions, nothing, @all, counter, badges.
        assertEquals(case.name, listOf(true, false, false, true, false, false, true, false), seen.keys.map { it.isChecked })
        assertTrue(case.name, seen.keys.all { it.isEnabled == case.online })
        val named = seen.values.toList().let { it.take(1) + it.drop(2) }
        for ((label, said) in labels.zip(named)) assertTrue("${case.name}: $said is not $label", said.startsWith(label))
        val expected = if (!case.online) emptyList() else listOf(
            RoomNotificationsChanges(on = false), RoomNotificationsChanges(phones = PhoneAlert.DEFAULT), RoomNotificationsChanges(phones = PhoneAlert.ALL),
            RoomNotificationsChanges(phones = PhoneAlert.MENTIONS), RoomNotificationsChanges(phones = PhoneAlert.NOTHING),
            RoomNotificationsChanges(muteGroupMentions = true), RoomNotificationsChanges(showCounter = false), RoomNotificationsChanges(showMentions = true),
        )
        assertTrue("${case.name}: $changes", waitFor { changes.toList() == expected })
    }

    private fun measure(case: Case, node: AccessibilityNodeInfo, row: Int, width: Int) {
        val at = Rect().also(node::getBoundsInScreen)
        assertTrue("${case.name}: ${words(node)} $at", at.width() <= width)
        // One cut by the fold is measured by its height only once it is whole.
        val screen = Rect().also { instrumentation.uiAutomation.rootInActiveWindow.getBoundsInScreen(it) }
        if (at.top > screen.top && at.bottom < screen.bottom - row) assertTrue("${case.name}: ${words(node)} $at", at.height() >= row - 1)
    }

    private fun top(node: AccessibilityNodeInfo): Int = Rect().also(node::getBoundsInScreen).top

    private fun controls(): List<AccessibilityNodeInfo> = nodes().filter { it.isCheckable }

    /** What a screen reader says of [node]: its own words, else those within. */
    private fun words(node: AccessibilityNodeInfo): String =
        (node.contentDescription ?: node.text)?.toString()?.ifEmpty { null } ?: nodes(node).drop(1).mapNotNull { it.text?.toString() }.joinToString(", ")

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

    private fun picture(file: File) {
        // The theme settles: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        file.outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
