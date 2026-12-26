package io.github.sokolcloud.rustket.ui

import android.content.ClipboardManager
import android.os.Bundle
import android.os.Parcel
import android.os.Parcelable
import android.os.SystemClock
import android.text.Selection
import android.text.Spannable
import android.util.SparseArray
import android.view.Choreographer
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.acceptTermsForTest
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.OpenText
import io.github.sokolcloud.rustket.app.SelectRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** The page of a message's text as the platform draws it. The times go to the instrumentation's output. */
@RunWith(AndroidJUnit4::class)
class SelectTextScreenTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as RustketApp

    /** What the page said. */
    private val told = CopyOnWriteArrayList<LocalizedText>()

    private fun page(text: String, cut: Boolean = false, extras: Map<String, Boolean> = emptyMap()) =
        OpenText(OpenRoom("s", "r"), null, "m", 1, "Bob", text, cut, extras)

    private fun View.find(): SelectTextView? = when (this) {
        is SelectTextView -> this
        is ViewGroup -> (0 until childCount).firstNotNullOfOrNull { getChildAt(it).find() }
        else -> null
    }

    private fun waitFor(what: String, limitMs: Long = 60_000, done: () -> Boolean) {
        val end = SystemClock.uptimeMillis() + limitMs
        while (true) {
            var yes = false
            instrumentation.runOnMainSync { yes = done() }
            if (yes) return
            assertTrue(what, SystemClock.uptimeMillis() < end)
            SystemClock.sleep(10)
        }
    }

    /** Shows [text]'s page and runs [then] once it is laid out. */
    private fun shown(text: OpenText, then: (ActivityScenario<MainActivity>, SelectTextView) -> Unit) {
        app.acceptTermsForTest()
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var activity: MainActivity
            scenario.onActivity {
                activity = it
                it.setContent { RustketTheme(darkTheme = false) { ProvideTexts { SelectTextScreen(text, PaddingValues(top = 120.dp)) { told += it } } } }
            }
            var view: SelectTextView? = null
            waitFor("laid out") {
                view = activity.window.decorView.find()
                view?.body?.let { it.text.length == text.text.length && it.layout != null && it.height > 0 } == true
            }
            then(scenario, view!!)
        }
    }

    /** The time to the page and the longest gap between two frames while it opens and is scrolled. */
    private fun measure(name: String, text: String) {
        app.acceptTermsForTest()
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            val open = mutableStateOf<OpenText?>(null)
            lateinit var activity: MainActivity
            scenario.onActivity {
                activity = it
                it.setContent { RustketTheme(darkTheme = false) { ProvideTexts { open.value?.let { t -> SelectTextScreen(t, PaddingValues()) {} } } } }
            }
            instrumentation.waitForIdleSync()
            SystemClock.sleep(1_000)
            var last = 0L
            var gap = 0L
            var running = true
            instrumentation.runOnMainSync {
                Choreographer.getInstance().postFrameCallback(object : Choreographer.FrameCallback {
                    override fun doFrame(now: Long) {
                        if (last != 0L) gap = maxOf(gap, now - last)
                        last = now
                        if (running) Choreographer.getInstance().postFrameCallback(this)
                    }
                })
            }
            val from = SystemClock.uptimeMillis()
            instrumentation.runOnMainSync { open.value = page(text.substring(0, SelectRules.end(text))) }
            waitFor("laid out") { activity.window.decorView.find()?.body?.let { it.text.length == SelectRules.end(text) && it.layout != null && it.height > 0 && !it.isLayoutRequested } == true }
            val took = SystemClock.uptimeMillis() - from
            SystemClock.sleep(500)
            var opening = 0L
            instrumentation.runOnMainSync { opening = gap; gap = 0 }
            instrumentation.runOnMainSync { activity.window.decorView.find()!!.let { it.scrollTo(0, it.getChildAt(0).height / 2) } }
            SystemClock.sleep(500)
            instrumentation.runOnMainSync { running = false }
            instrumentation.sendStatus(
                0,
                Bundle().apply { putString("stream", "\n$name: ${SelectRules.end(text)} of ${text.length} characters, shown after $took ms, longest frame ${opening / 1_000_000} ms, scrolled to the middle ${gap / 1_000_000} ms\n") },
            )
        }
    }

    @Test
    fun theLongestTextOpens() {
        val words = "The quick brown fox jumps over the lazy dog. "
        measure("a short text", words)
        measure("one line, the longest", words.repeat(LONGEST / words.length + 1).take(LONGEST))
        measure("one word", "x".repeat(LONGEST))
        measure("many lines", (words.trim() + "\n").repeat(LONGEST / words.length + 1).take(LONGEST))
        measure("empty lines", "\n".repeat(LONGEST - 1) + "x")
        measure("ten characters a line", "123456789\n".repeat(LONGEST / 10))
        for ((name, part) in SHAPED) measure(name, part.repeat(LONGEST / part.length))
    }

    /** One finger held at [x], [y] of the text until [done], then lifted. */
    private fun press(view: SelectTextView, x: Float, y: Float, what: String, done: () -> Boolean) {
        waitFor("the window") { view.hasWindowFocus() }
        val at = IntArray(2)
        instrumentation.runOnMainSync { view.body.getLocationOnScreen(at) }
        val down = SystemClock.uptimeMillis()
        fun touch(action: Int) = instrumentation.sendPointerSync(
            MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, at[0] + x, at[1] + y, 0)
                // Without a touch screen's source the platform shows neither the bar nor the handles.
                .apply { source = InputDevice.SOURCE_TOUCHSCREEN },
        )
        touch(MotionEvent.ACTION_DOWN)
        waitFor(what, 10_000, done)
        touch(MotionEvent.ACTION_UP)
    }

    /** What is selected; empty for nothing. */
    private fun SelectTextView.selected(): String = body.text.substring(maxOf(body.selectionStart, 0), maxOf(body.selectionEnd, 0))

    @Test
    fun aLongPressSelectsTheWordUnderTheFinger() {
        for (length in listOf(3_000, 6_000, 100_000)) {
            // No word twice: the one selected is the one meant.
            val text = buildString { var i = 0; while (this.length < length) append("word").append(i++).append(' ') }.trim()
            shown(page(text)) { _, view ->
                for (middle in listOf(false, true)) {
                    var x = 0f
                    var y = 0f
                    var word = ""
                    instrumentation.runOnMainSync {
                        if (middle) view.scrollTo(0, view.getChildAt(0).height / 2)
                        val layout = view.body.layout
                        val line = layout.getLineForVertical(view.scrollY + view.height / 3)
                        val shown = text.substring(layout.getLineStart(line), layout.getLineEnd(line)).trimEnd()
                        val from = shown.indexOf(' ', shown.length / 2) + 1
                        word = shown.substring(from).substringBefore(' ')
                        // The place by the letters' own widths, not by the layout, which is what is tried here.
                        val width = { part: String -> view.body.paint.measureText(part) }
                        x = width(shown.substring(0, from)) + width(word) / 2
                        y = (layout.getLineTop(line) + layout.getLineBottom(line)) / 2f
                    }
                    assertTrue(word, word.startsWith("word"))
                    val what = "$word of $length characters"
                    press(view, x, y, "$what is selected") { view.selected().isNotEmpty() }
                    // The platform settles the selection with the bar.
                    waitFor("the bar") { view.body.bar != null }
                    instrumentation.runOnMainSync {
                        assertEquals(what, word, view.selected())
                        view.body.bar!!.finish()
                        Selection.removeSelection(view.body.text as Spannable)
                    }
                    waitFor("nothing selected") { view.body.bar == null && view.selected().isEmpty() }
                }
            }
        }
    }

    @Test
    fun aRefusedCopyIsSaid() {
        // More than one call to the system carries.
        val text = "a few words ".repeat(150_000)
        instrumentation.runOnMainSync {
            val clipboard = app.getSystemService(ClipboardManager::class.java)
            val view = SelectTextView(app, emptyMap(), TextPlace()) { told += it }
            view.show(text)
            view.body.onTextContextMenuItem(android.R.id.selectAll)
            assertEquals(text.length, view.body.selectionEnd)
            assertFalse(view.body.onTextContextMenuItem(android.R.id.copy))
            assertEquals(listOf(text("room_timeline.action_failed", "action" to text("room_timeline.act_copy_text"))), told.toList())
            assertEquals("the selection stays", text.length, view.body.selectionEnd)
            Selection.setSelection(view.body.text as Spannable, 0, 5)
            assertTrue(view.body.onTextContextMenuItem(android.R.id.copy))
            assertEquals(1, told.size)
        }
    }

    @Test
    fun theBarOffersWhatThePhoneOffersAndItsCopyIsMarked() {
        shown(page("one two three\nfour https://chat.example.com five", cut = true, extras = EncryptionRules.clipExtras())) { _, view ->
            assertTrue(view.body.isTextSelectable)
            // What the platform asks for before it lists the other apps' entries.
            assertTrue(view.body.id != View.NO_ID)
            assertFalse(view.note.isTextSelectable)
            assertEquals(View.VISIBLE, view.note.visibility)
            instrumentation.runOnMainSync {
                assertTrue(view.body.urls.isEmpty())
                view.body.requestFocus()
                assertEquals("the focus selects nothing", view.body.selectionStart, view.body.selectionEnd)
            }
            press(view, 10f, view.body.lineHeight / 2f, "the word") { view.selected() == "one" }
            waitFor("the bar") { view.body.bar != null }
            instrumentation.runOnMainSync {
                val menu = view.body.bar!!.menu
                val ids = (0 until menu.size()).map { menu.getItem(it).itemId }
                val names = (0 until menu.size()).map { menu.getItem(it).title.toString() }
                instrumentation.sendStatus(0, Bundle().apply { putString("stream", "\nthe bar: $names\n") })
                for (id in listOf(android.R.id.copy, android.R.id.selectAll, android.R.id.shareText)) assertTrue("$names", id in ids)
                for (id in listOf(android.R.id.cut, android.R.id.paste)) assertFalse("$names", id in ids)
                for (id in listOf(android.R.id.cut, android.R.id.paste)) assertFalse(view.body.onTextContextMenuItem(id))
                menu.performIdentifierAction(android.R.id.copy, 0)
            }
            waitFor("the bar is gone") { view.body.bar == null }
            instrumentation.runOnMainSync {
                val clip = app.getSystemService(ClipboardManager::class.java).primaryClip!!
                assertEquals("one", clip.getItemAt(0).text.toString())
                assertTrue(clip.description.extras.getBoolean("android.content.extra.IS_SENSITIVE"))
                assertEquals("one two three\nfour https://chat.example.com five", view.body.text.toString())
            }
        }
    }

    @Test
    fun theKeysScrollAndNothingOfTheTextIsSaved() {
        val text = (1..2_000).joinToString("\n") { "line $it" }
        shown(page(text)) { scenario, view ->
            fun press(code: Int): Boolean {
                var taken = false
                instrumentation.runOnMainSync { taken = view.body.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code)) }
                return taken
            }
            waitFor("focus") { view.body.requestFocus() || view.body.isFocused }
            assertEquals(0, view.scrollY)
            assertTrue(press(KeyEvent.KEYCODE_DPAD_DOWN))
            assertEquals(view.body.lineHeight, view.scrollY)
            assertTrue(press(KeyEvent.KEYCODE_PAGE_DOWN))
            assertEquals(view.body.lineHeight + view.height, view.scrollY)
            assertTrue(press(KeyEvent.KEYCODE_PAGE_UP))
            assertTrue(press(KeyEvent.KEYCODE_DPAD_UP))
            assertEquals(0, view.scrollY)
            instrumentation.runOnMainSync {
                // Also with a selection, whose place a view saves by itself.
                Selection.setSelection(view.body.text as Spannable, 0, 6)
                val state = SparseArray<Parcelable>()
                view.saveHierarchyState(state)
                val parcel = Parcel.obtain()
                for (i in 0 until state.size()) parcel.writeParcelable(state.valueAt(i), 0)
                val all = Bundle()
                scenario.onActivity { instrumentation.callActivityOnSaveInstanceState(it, all) }
                parcel.writeBundle(all)
                assertFalse("something was saved", all.isEmpty)
                val saved = String(parcel.marshall(), Charsets.UTF_16LE) + String(parcel.marshall(), Charsets.UTF_8)
                parcel.recycle()
                assertFalse(saved.contains("line 1"))
            }
        }
    }

    private companion object {
        /** What the core keeps of one text (docs/mobile.md, Sizes of a row). */
        const val LONGEST = 256 * 1024

        /** Texts the platform has to shape. */
        val SHAPED = listOf(
            "emoji with spaces" to "\uD83D\uDE00 \uD83D\uDE80 \uD83C\uDF89 ",
            "Arabic, Hebrew and Latin" to "مرحبا بالعالم שלום עולם hello world ",
            "Hindi" to "यह एक लंबा संदेश है ",
        )
    }
}
