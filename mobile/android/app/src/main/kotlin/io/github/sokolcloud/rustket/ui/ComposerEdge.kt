package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.systemBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import io.github.sokolcloud.rustket.app.SheetRules

/**
 * How tall the composer of the room on screen is (or the question or the line in its place), for the
 * app's notices, which stand above it. Of the last room that told it: one that leaves later than the
 * next one came takes nothing with it.
 */
class ComposerEdge {
    private var told by mutableStateOf<Pair<Any, Int>?>(null)

    val heightPx: Int get() = told?.second ?: 0

    fun tell(owner: Any, px: Int) {
        told = owner to px
    }

    fun gone(owner: Any) {
        if (told?.first === owner) told = null
    }
}

val LocalComposerEdge = compositionLocalOf { ComposerEdge() }

/** On a room's composer: tells its height while it is on screen. */
@Composable
fun Modifier.tellsComposerEdge(): Modifier {
    val edge = LocalComposerEdge.current
    val owner = remember { Any() }
    DisposableEffect(edge) { onDispose { edge.gone(owner) } }
    return onSizeChanged { edge.tell(owner, it.height) }
}

/** On the notices' host in a `Scaffold`, which puts it above the system's bars: above the keyboard and the composer too ([SheetRules.noticeLift]). */
@Composable
fun Modifier.aboveComposer(edge: ComposerEdge): Modifier {
    val bars = WindowInsets.systemBars
    return consumeWindowInsets(bars.only(WindowInsetsSides.Bottom)).imePadding().layout { measurable, constraints ->
        val notice = measurable.measure(constraints)
        // The Scaffold took the bar at the bottom from the constraints, the padding the keyboard; the one at the top is still in them.
        val room = constraints.maxHeight - bars.getTop(this)
        val lift = SheetRules.noticeLift(edge.heightPx, notice.height, room)
        layout(notice.width, notice.height + lift) { notice.place(0, 0) }
    }
}
