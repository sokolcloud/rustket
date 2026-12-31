package io.github.sokolcloud.rustket.ui

import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.spring
import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.AnchoredDraggableState
import androidx.compose.foundation.gestures.DraggableAnchors
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.SheetState
import androidx.compose.material3.SheetValue
import androidx.compose.runtime.MonotonicFrameClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** [keepShown] over Material's own sheet state, without a screen. */
@OptIn(ExperimentalMaterial3Api::class)
class KeepShownTest {
    /** 16 ms of an animation per frame, whatever the machine takes for one. */
    private object Frames : MonotonicFrameClock {
        private var now = 0L

        override suspend fun <R> withFrameNanos(onFrame: (Long) -> R): R {
            delay(1)
            Snapshot.sendApplyNotifications()
            now += 16_000_000
            return onFrame(now)
        }
    }

    private var typed by mutableStateOf(false)
    private var held by mutableStateOf(false)

    private val sheet = SheetState(
        enabledValues = setOf(SheetValue.Hidden, SheetValue.Expanded),
        positionalThreshold = { 56f },
        velocityThreshold = { 125f },
        initialValue = SheetValue.Hidden,
        confirmValueChange = { it != SheetValue.Hidden || !typed },
    )

    /** What the sheet's layout sets: Material's springs and the two places. */
    @Suppress("UNCHECKED_CAST")
    private val drag: AnchoredDraggableState<SheetValue> = run {
        fun method(start: String) = SheetState::class.java.methods.single { !it.isSynthetic && it.name.startsWith(start) }
        val move: FiniteAnimationSpec<Float> = spring(dampingRatio = 1f, stiffness = 700f)
        method("setShowMotionSpec").invoke(sheet, move)
        method("setHideMotionSpec").invoke(sheet, move)
        (method("getAnchoredDraggableState").invoke(sheet) as AnchoredDraggableState<SheetValue>).also {
            it.updateAnchors(
                DraggableAnchors {
                    SheetValue.Hidden at DOWN
                    SheetValue.Expanded at UP
                },
                SheetValue.Hidden,
            )
        }
    }

    private fun onFrames(block: suspend CoroutineScope.() -> Unit) = runBlocking { withContext(Frames) { withTimeout(20_000, block) } }

    /** The empty sheet closes after a tap outside, and a late letter arrives on the way: Material leaves it down, but open. */
    private suspend fun CoroutineScope.refusedOnTheWay() {
        sheet.show()
        assertEquals(UP, drag.offset)
        val hiding = launch(start = CoroutineStart.UNDISPATCHED) { sheet.hide() }
        while (drag.offset == UP) delay(1)
        typed = true
        hiding.join()
        assertEquals(DOWN, drag.offset)
        assertTrue(sheet.isVisible)
    }

    private suspend fun shownAgain() {
        while (drag.offset != UP || sheet.isAnimationRunning) {
            Snapshot.sendApplyNotifications()
            delay(1)
        }
        assertTrue(sheet.isVisible)
    }

    @Test
    fun aSheetRefusedOnItsWayDownComesBack() = onFrames {
        val keeper = launch { sheet.keepShown({ held }) { typed } }
        refusedOnTheWay()
        shownAgain()
        keeper.cancel()
    }

    /** Hidden without a refusal (dragged down as it opened): back as well, and more than once. */
    @Test
    fun aHiddenSheetThatStaysComesBack() = onFrames {
        val keeper = launch { sheet.keepShown({ held }) { typed } }
        repeat(2) {
            typed = false
            sheet.show()
            sheet.hide()
            assertEquals(SheetValue.Hidden, sheet.currentValue)
            typed = true
            shownAgain()
        }
        keeper.cancel()
    }

    /** The finger goes before the animation; the sheet is still brought back after it. */
    @Test
    fun aFingerOnTheSheetIsWaitedFor() = onFrames {
        refusedOnTheWay()
        val finger = launch(start = CoroutineStart.UNDISPATCHED) { drag.anchoredDrag(MutatePriority.UserInput) { delay(400) } }
        val keeper = launch { sheet.keepShown({ held }) { typed } }
        finger.join()
        assertEquals(DOWN, drag.offset)
        shownAgain()
        keeper.cancel()
    }

    /** Scrolling content moves the sheet without Material's lock: the finger may rest, the sheet stays under it. */
    @Test
    fun aFingerOnTheContentIsWaitedFor() = onFrames {
        typed = true
        sheet.show()
        val keeper = launch { sheet.keepShown({ held }) { typed } }
        held = true
        drag.dispatchRawDelta(600f)
        Snapshot.sendApplyNotifications()
        delay(400)
        assertEquals(UP + 600f, drag.offset)
        held = false
        shownAgain()
        keeper.cancel()
    }

    @Test
    fun aSheetThatMayCloseStaysDown() = onFrames {
        val keeper = launch { sheet.keepShown({ held }) { false } }
        sheet.show()
        sheet.hide()
        Snapshot.sendApplyNotifications()
        delay(300)
        assertEquals(DOWN, drag.offset)
        keeper.cancel()
    }

    private companion object {
        const val DOWN = 1000f
        const val UP = 200f
    }
}
