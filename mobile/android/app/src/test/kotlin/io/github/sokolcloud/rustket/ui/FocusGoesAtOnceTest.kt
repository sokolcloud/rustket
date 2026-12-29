package io.github.sokolcloud.rustket.ui

import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Test

/** For a composition that draws nothing. */
internal object NoNodes : AbstractApplier<Unit>(Unit) {
    override fun insertTopDown(index: Int, instance: Unit) = Unit
    override fun insertBottomUp(index: Int, instance: Unit) = Unit
    override fun remove(index: Int, count: Int) = Unit
    override fun move(from: Int, to: Int, count: Int) = Unit
    override fun onClear() = Unit
}

/** [FocusGoesAtOnce] composed without a screen. */
class FocusGoesAtOnceTest {
    /** What happens as the button goes, comes back and goes again; it has the focus only the first time, where [focused]. */
    private fun goes(focused: Boolean, fieldKeys: Boolean): List<String> = runBlocking {
        var there by mutableStateOf(true)
        val button = HasFocus()
        val order = mutableListOf<String>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(coroutineContext + clock)
        val running = launch(clock, start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val composition = Composition(NoNodes, recomposer)
        composition.setContent {
            val shown = there
            // A button that is turned off loses the focus as the change is applied.
            SideEffect { if (!shown) button.now = false }
            FocusGoesAtOnce(shown, button, { fieldKeys }, reader = { order += "reader" }) { order += "field" }
            // The list takes the button away only after this composition.
            SideEffect { order += if (shown) "shown" else "taken away" }
        }
        button.now = focused
        for (now in listOf(false, true, false)) {
            val steps = order.count { it in STEPS }
            there = now
            Snapshot.sendApplyNotifications()
            withTimeout(10_000) {
                while (order.count { it in STEPS } == steps) {
                    clock.sendFrame(0)
                    yield()
                }
            }
        }
        composition.dispose()
        recomposer.cancel()
        running.join()
        order
    }

    @Test
    fun theFieldHasTheFocusBeforeTheButtonIsTakenAway() {
        assertEquals(listOf("shown", "reader", "field", "taken away", "shown", "reader", "taken away"), goes(focused = true, fieldKeys = true))
        val stays = listOf("shown", "reader", "taken away", "shown", "reader", "taken away")
        assertEquals("the focus is elsewhere", stays, goes(focused = false, fieldKeys = true))
        assertEquals("a finger, or a screen reader alone", stays, goes(focused = true, fieldKeys = false))
    }

    private companion object {
        val STEPS = setOf("shown", "taken away")
    }
}
