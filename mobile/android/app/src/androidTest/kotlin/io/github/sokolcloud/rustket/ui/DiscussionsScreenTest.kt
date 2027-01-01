package io.github.sokolcloud.rustket.ui

import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Rect
import android.os.LocaleList
import android.view.KeyEvent
import android.view.WindowManager
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import io.github.sokolcloud.rustket.app.ButtonRules
import io.github.sokolcloud.rustket.app.DiscussionForm
import io.github.sokolcloud.rustket.app.Discussions
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.PeoplePicker
import io.github.sokolcloud.rustket.app.TeamChannels
import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionRow
import io.github.sokolcloud.rustket.ffi.DiscussionStub
import io.github.sokolcloud.rustket.ffi.DiscussionsPage
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.NewDiscussion
import io.github.sokolcloud.rustket.ffi.ParentRoom
import io.github.sokolcloud.rustket.ffi.TeamChannelRow
import io.github.sokolcloud.rustket.ffi.TeamChannelsPage
import java.io.File
import java.util.Locale
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The lists of a room's discussions and of a team's rooms and the form of a new discussion, 320 dp wide in the five
 * languages, light and dark, at fonts of 1 and 2, and right to left: what can be tapped is at least 48 dp high and
 * inside the page and says all of its row; the keyboard reaches it. Leaves its pictures in the app's external files,
 * `discussions/`.
 */
@RunWith(AndroidJUnit4::class)
class DiscussionsScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val room = OpenRoom("S", "R")
    private val long = "Release plan for the whole of the next quarter with everything that is still open"

    private data class Case(val language: String, val dark: Boolean = false, val font: Float = 1f, val rtl: Boolean = false) {
        val name = listOf(language, if (dark) "dark" else "light", (font * 100).toInt(), if (rtl) "rtl" else "ltr").joinToString("-")
    }

    private val cases = listOf("en", "ru", "es", "th", "zh").flatMap { l -> listOf(Case(l), Case(l, dark = true, font = 2f)) } +
        Case("en", rtl = true) + Case("ru", font = 2f, rtl = true)

    private val out by lazy { File(instrumentation.targetContext.getExternalFilesDir(null), "discussions").apply { mkdirs() } }

    @After
    fun stop() = scope.cancel()

    private fun rows() = DiscussionsPage(
        listOf(
            DiscussionRow("a", long, 12u, 1_700_000_000_000, true),
            DiscussionRow("b", "Lunch", 0u, 1_700_000_000_000, false),
        ),
        2u,
        null,
    )

    @Test
    fun theDiscussionsSayWhatTheyAreAndOpen() = run { scenario ->
        for (case in cases) {
            val opened = CopyOnWriteArrayList<String>()
            val m = Discussions(room, scope, 0, { rows() }, {})
            val t = show(scenario, case) { DiscussionsScreen(m, { opened += "start" }, { rid, _ -> opened += rid }, PaddingValues()) }
            val row = find(case, long)
            val words = said(row)
            assertTrue("${case.name}: $words", words.contains("12"))
            assertTrue("${case.name}: ${said(find(case, "Lunch"))}", said(find(case, "Lunch")).let { it.contains(t.getString(R.string.teams_discussion_empty)) && it.contains(t.getString(R.string.teams_not_joined)) })
            tapEach(case, listOf(t.getString(R.string.room_timeline_act_start_discussion), long, "Lunch"))
            assertTrue("${case.name}: $opened", waitFor { opened.toList() == listOf("start", "a", "b") })
            picture("list-${case.name}")
        }
    }

    @Test
    fun aTeamsRoomsSayWhatTheyAreAndAFailureSaysWhy() = run { scenario ->
        for (case in cases) {
            val opened = CopyOnWriteArrayList<String>()
            var fail = true
            val m = TeamChannels(room, scope, 0, {
                if (fail) throw FfiException.NotConnected()
                TeamChannelsPage(listOf(TeamChannelRow("a", "general-plans", true, false, 7u, "")), 1u, null)
            }, {})
            val t = show(scenario, case) { TeamChannelsScreen(m, { rid, _ -> opened += rid }, PaddingValues()) { } }
            find(case, t.getString(R.string.mobile_invite_not_connected))
            picture("failed-${case.name}")
            fail = false
            tapEach(case, listOf(t.getString(R.string.login_retry)))
            val words = said(find(case, "general-plans"))
            assertTrue("${case.name}: $words", words.contains("7") && words.contains(t.getString(R.string.teams_not_joined)))
            tapEach(case, listOf("general-plans"))
            assertTrue("${case.name}: $opened", waitFor { opened.toList() == listOf("a") })
        }
    }

    @Test
    fun theFormSendsWhatItShowsAndSaysWhyAnEncryptedRoomTakesNoMessage() = run { scenario ->
        for (case in cases) for (encrypted in listOf(false, true)) {
            val sent = CopyOnWriteArrayList<NewDiscussion>()
            val f = DiscussionForm(
                room, "m", CoroutineScope(scope.coroutineContext + SupervisorJob()),
                PeoplePicker(scope, 0, { FindResults(emptyList(), emptyList(), true, null) }, {}, 10),
                loaded = {}, keep = { _, _, _ -> },
                read = { DiscussionDraft(ParentRoom("R", "general"), if (encrypted) "" else long, encrypted, !encrypted) },
                make = { sent += it; throw FfiException.Timeout() },
                log = {}, actionScope = scope, post = {}, started = { _, _ -> }, changed = {},
            )
            val t = show(scenario, case) { StartDiscussionForm(f, PaddingValues()) { } }
            find(case, t.getString(R.string.create_room_discussion_name))
            find(case, t.getString(if (encrypted) R.string.create_room_first_message_encrypted else R.string.create_room_first_message))
            picture("form-${if (encrypted) "encrypted-" else ""}${case.name}")
            if (encrypted) f.name("a name")
            tapEach(case, listOf(t.getString(R.string.create_room_create)))
            assertTrue(case.name, waitFor { sent.toList() == listOf(NewDiscussion("m", if (encrypted) "a name" else long, emptyList(), null, false)) })
            find(case, t.getString(R.string.mobile_discussion_maybe_started))
            picture("form-${if (encrypted) "encrypted-" else ""}${case.name}-lost")
        }
    }

    /** Leaving the form with words in it asks: the question says what goes, and each of its buttons answers. */
    @Test
    fun theFormAsksBeforeItsWordsGo() = run { scenario ->
        val case = Case("en")
        val f = DiscussionForm(
            room, "m", CoroutineScope(scope.coroutineContext + SupervisorJob()),
            PeoplePicker(scope, 0, { FindResults(emptyList(), emptyList(), true, null) }, {}, 10),
            loaded = {}, keep = { _, _, _ -> },
            read = { DiscussionDraft(ParentRoom("R", "general"), long, false, true) },
            make = { throw FfiException.Timeout() },
            log = {}, actionScope = scope, post = {}, started = { _, _ -> }, changed = {},
        )
        val answers = CopyOnWriteArrayList<Boolean>()
        // The question's yes rests first (`QuestionYes`): by this clock, which the test alone moves.
        val now = AtomicLong(1_000)
        val t = show(scenario, case) {
            CompositionLocalProvider(LocalQuestionClock provides now::get) {
                StartDiscussionForm(f, PaddingValues(), answer = { answers += it; f.answerDiscard(it) }) { }
            }
        }
        f.first("the words")
        for ((label, answer) in listOf(R.string.mobile_composer_keep_editing to false, R.string.admin_discard to true)) {
            answers.clear()
            assertTrue(case.name, f.holdLeave())
            find(case, t.getString(R.string.mobile_discussion_unsaved))
            if (!answer) picture("question")
            now.addAndGet(ButtonRules.REST_MS)
            tapEach(case, listOf(t.getString(label)))
            assertTrue("${case.name}: $answers", waitFor { answers.toList() == listOf(answer) })
        }
        assertTrue(case.name, !f.holdLeave())
    }

    @Test
    fun theLinesUnderTheAnnouncementsSayWhoseTheyAre() = run { scenario ->
        val case = Case("en")
        val opened = CopyOnWriteArrayList<String>()
        val t = show(scenario, case) {
            val formats = rememberRoomFormats()
            Column {
                for (name in listOf("Plans", "Lunch")) DiscussionStubLine(DiscussionStub(name, 0u, null), name, formats) { opened += name }
            }
        }
        val empty = t.getString(R.string.teams_discussion_empty)
        for (name in listOf("Plans", "Lunch")) assertTrue(said(find(case, "$name, $empty")), said(find(case, "$name, $empty")).contains(name))
        tapEach(case, listOf("Plans, $empty", "Lunch, $empty"))
        assertTrue("$opened", waitFor { opened.toList() == listOf("Plans", "Lunch") })
        picture("lines")
    }

    @Test
    fun theKeyboardReachesTheListsRows() = run { scenario ->
        val opened = CopyOnWriteArrayList<String>()
        val case = Case("en")
        val m = Discussions(room, scope, 0, { rows() }, {})
        // The keys go to the page alone: an on-screen keyboard on its way out after the search field keeps an Enter to itself.
        scenario.onActivity { it.window.addFlags(WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM) }
        show(scenario, case) { DiscussionsScreen(m, { opened += "start" }, { rid, _ -> opened += rid }, PaddingValues()) }
        find(case, long)
        for (wanted in listOf("start", "a", "b")) {
            // Tab by Tab from the search field on: each stop once, in the list's order.
            var steps = 0
            while (opened.lastOrNull() != wanted && steps++ < 4) {
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_TAB)
                instrumentation.waitForIdleSync()
                instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_ENTER)
                instrumentation.waitForIdleSync()
                Thread.sleep(200)
            }
        }
        assertEquals(listOf("start", "a", "b"), opened.toList())
    }

    private fun run(block: (ActivityScenario<MainActivity>) -> Unit) {
        (instrumentation.targetContext.applicationContext as RustketApp).acceptTermsForTest()
        ActivityScenario.launch(MainActivity::class.java).use(block)
    }

    /** [content] 320 dp wide as [case] says; the context its texts come from. */
    private fun show(scenario: ActivityScenario<MainActivity>, case: Case, content: @Composable () -> Unit): android.content.Context {
        lateinit var context: android.content.Context
        val stamp = "${case.name} ${shown++}"
        scenario.onActivity { activity ->
            val configuration = Configuration(activity.resources.configuration).apply {
                setLocales(LocaleList(Locale.forLanguageTag(case.language)))
                fontScale = case.font
            }
            context = activity.createConfigurationContext(configuration)
            activity.setContent {
                CompositionLocalProvider(
                    LocalContext provides context,
                    LocalConfiguration provides configuration,
                    LocalDensity provides Density(context),
                    LocalLayoutDirection provides if (case.rtl) LayoutDirection.Rtl else LayoutDirection.Ltr,
                ) {
                    RustketTheme(darkTheme = case.dark) {
                        key(stamp) {
                            ProvideTexts {
                                Surface(Modifier.fillMaxSize()) {
                                    Box(Modifier.safeDrawingPadding()) {
                                        Column(Modifier.width(320.dp)) {
                                            // Tells this case from the one before.
                                            Text(stamp, maxLines = 1)
                                            content()
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assertTrue("$stamp: shown", waitFor { nodes().any { it.text?.toString() == stamp } })
        return context
    }

    private var shown = 0

    /** The node that says [words] ([whole]: and nothing else), scrolled to when it is below the fold: the one that takes the tap when it is within one. */
    private fun find(case: Case, words: String, whole: Boolean = false): AccessibilityNodeInfo {
        var found: AccessibilityNodeInfo? = null
        val there = waitFor {
            found = nodes().firstOrNull { n -> n.isVisibleToUser && listOfNotNull(n.text, n.contentDescription, n.hintText).any { if (whole) it.toString() == words else it.contains(words) } }
            if (found == null) nodes().firstOrNull { it.isScrollable }?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD)
            found != null
        }
        assertTrue("${case.name}: no \"$words\" in ${nodes().mapNotNull { it.text }}", there)
        return generateSequence(found) { it.parent }.firstOrNull { it.isClickable && !it.isScrollable } ?: found!!
    }

    /** Taps each of [labels] as a screen reader does, once it was measured. */
    private fun tapEach(case: Case, labels: List<String>) {
        val density = instrumentation.targetContext.resources.displayMetrics.density
        for (label in labels) {
            // "Create" waits for a name; the test's copy of a node may be older than the screen.
            val on = waitFor { find(case, label, whole = true).let { it.refresh() && it.isEnabled } }
            if (!on) picture("off-${case.name}")
            assertTrue("${case.name}: $label is off", on)
            val node = find(case, label, whole = true)
            val at = Rect().also(node::getBoundsInScreen)
            assertTrue("${case.name}: $label takes no tap", node.isClickable)
            assertTrue("${case.name}: $label $at", at.width() <= 320 * density + 1)
            val screen = Rect().also { instrumentation.uiAutomation.rootInActiveWindow.getBoundsInScreen(it) }
            // One cut by the fold is not measured.
            if (at.bottom < screen.bottom - 48 * density) assertTrue("${case.name}: $label $at", at.height() >= 40 * density - 1)
            node.performAction(AccessibilityNodeInfo.ACTION_CLICK)
        }
    }

    /** What a screen reader says of [node]: its own words and those within. */
    private fun said(node: AccessibilityNodeInfo): String = nodes(node).mapNotNull { (it.contentDescription ?: it.text)?.toString() }.joinToString(", ")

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

    private fun picture(name: String) {
        // The theme settles: only the picture depends on it.
        Thread.sleep(400)
        val shot = instrumentation.uiAutomation.takeScreenshot() ?: return
        File(out, "$name.png").outputStream().use { shot.compress(Bitmap.CompressFormat.PNG, 90, it) }
    }
}
