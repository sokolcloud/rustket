package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.acceptTermsForTest
import io.github.sokolcloud.rustket.app.AttachmentNode
import io.github.sokolcloud.rustket.app.RichBlock
import io.github.sokolcloud.rustket.app.RichKind
import io.github.sokolcloud.rustket.app.RichRun
import io.github.sokolcloud.rustket.app.Shown
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Quotes and cards taller than a constraint can hold are laid out and drawn, without the bounds a row's model sets before; a text that grows keeps the reader's place. */
@RunWith(AndroidJUnit4::class)
class TallRowsTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as RustketApp

    @Test
    fun aLongQuoteIsLaidOut() {
        app.acceptTermsForTest()
        val lines = "\n".repeat(30_000)
        val quoted = listOf(RichBlock(RichKind.Paragraph, 2, listOf(RichRun(lines))))
        val code = listOf(RichBlock(RichKind.Code(null), 0, listOf(RichRun(lines, code = true))))
        val nodes = listOf(
            AttachmentNode(Shown.Quote("bob", null, 1_000L, code, null)),
            AttachmentNode(Shown.Card("Build", null, null, code)),
        )
        val body = AtomicInteger()
        val attached = AtomicInteger()
        val laidOut = CountDownLatch(2)
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.setContent {
                    RustketTheme(darkTheme = false) {
                        ProvideTexts {
                            val formats = rememberRoomFormats()
                            Column(Modifier.verticalScroll(rememberScrollState())) {
                                Box(Modifier.onSizeChanged { if (body.getAndSet(it.height) == 0) laidOut.countDown() }) {
                                    RichBlocks(quoted, revealed = true, onReveal = { _, _ -> }, formatTime = formats.stamp, open = {})
                                }
                                Box(Modifier.onSizeChanged { if (attached.getAndSet(it.height) == 0) laidOut.countDown() }) {
                                    Attachments(nodes, AttachmentContext("s1", formats, true, { _, _ -> }, {}, {}, { 0L }))
                                }
                            }
                        }
                    }
                }
            }
            assertTrue("laid out", laidOut.await(60, TimeUnit.SECONDS))
            // Drawn too, and still there.
            InstrumentationRegistry.getInstrumentation().waitForIdleSync()
            scenario.onActivity { assertTrue(!it.isFinishing) }
        }
        // 18 bits of pixels: what a fixed height cannot hold. The two attachments share theirs.
        assertTrue("${body.get()}", body.get() > 262_143)
        assertTrue("${attached.get()}", attached.get() > 2 * 262_143)
    }

    @Test
    fun aTextThatGrowsIsShownFromWhereItWasCut() {
        app.acceptTermsForTest()
        val place = CutPlace()
        val open = mutableStateOf(false)
        val laidOut = CountDownLatch(1)
        val shown = CountDownLatch(1)
        val list = LazyListState()
        val cut = AtomicInteger()
        val whole = AtomicInteger()
        val view = AtomicInteger()
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.setContent {
                    // As the room's list: laid out from the bottom.
                    LazyColumn(state = list, reverseLayout = true, modifier = Modifier.fillMaxSize().onSizeChanged { view.set(it.height) }) {
                        item {
                            val opened = open.value
                            LaunchedEffect(opened) {
                                if (!opened) return@LaunchedEffect
                                place.show(linesBack = 50f)
                                shown.countDown()
                            }
                            Spacer(
                                Modifier.fillMaxWidth().height(if (opened) 10_000.dp else 1_500.dp)
                                    .cutPlace(place, isCut = !opened)
                                    .onSizeChanged {
                                        (if (opened) whole else cut).set(it.height)
                                        if (!opened) laidOut.countDown()
                                    },
                            )
                        }
                    }
                }
            }
            assertTrue("laid out", laidOut.await(60, TimeUnit.SECONDS))
            scenario.onActivity { open.value = true }
            assertTrue("shown", shown.await(60, TimeUnit.SECONDS))
            InstrumentationRegistry.getInstrumentation().waitForIdleSync()
            scenario.onActivity {
                // How far the top of the view is into the text.
                val top = whole.get() - list.firstVisibleItemScrollOffset - view.get()
                assertEquals(cut.get() - 50f, top.toFloat(), 2f)
            }
        }
    }
}
