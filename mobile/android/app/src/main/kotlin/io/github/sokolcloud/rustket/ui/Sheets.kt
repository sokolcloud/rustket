package io.github.sokolcloud.rustket.ui

import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetState
import androidx.compose.material3.SheetValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.offset
import androidx.compose.ui.window.DialogWindowProvider
import io.github.sokolcloud.rustket.app.OldAndroidRules
import io.github.sokolcloud.rustket.app.SheetRules
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first

/**
 * The state of a modal sheet that opens afresh after a configuration change (a rotation), as on
 * its first open. Material's `rememberModalBottomSheetState` keeps the sheet's place in the saved
 * state: a sheet open at full height in landscape comes back `Expanded` in portrait, where it can
 * also be half open, and Material's Back then only lowers it to half instead of closing it (the
 * first Back seemed ignored: the Files' player kept playing with its controls on screen). Every
 * modal sheet of the app takes its state from here. A short sheet passes [skipPartiallyExpanded]:
 * with no half state, one Back closes it however it became expanded (content that came late, a
 * drag up); only the message menu and the reaction picker (a grid taller than the screen) keep a
 * half state, and only for a finger: for a screen reader and the keyboard, which do not reach what
 * lies below a half, both open whole ([rememberWholeSheet]).
 * The user's card has none: its member's actions lie below a half, and a card
 * without them gains nothing from one.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun rememberSheetState(skipPartiallyExpanded: Boolean = false, confirmValueChange: (SheetValue) -> Boolean = { true }): SheetState {
    val density = LocalDensity.current
    return remember(skipPartiallyExpanded, density) {
        // Material's own thresholds (`BottomSheetDefaults`: 56 dp, 125 dp per second).
        SheetState(
            skipPartiallyExpanded = skipPartiallyExpanded,
            positionalThreshold = { with(density) { 56.dp.toPx() } },
            velocityThreshold = { with(density) { 125.dp.toPx() } },
            initialValue = SheetValue.Hidden,
            confirmValueChange = confirmValueChange,
            skipHiddenState = false,
        )
    }
}

/**
 * Every modal sheet of the app: Material's, whose height does not change with its place. Material keeps a
 * sheet's content clear of the status bar by as much as the sheet reaches under it. A sheet a little lower
 * than the window so grew while it was dragged to the top, its place there moved with each frame, and the
 * animation to it never ended: no tap arrived any more. Here such a sheet has the window's height from the
 * start ([SheetRules.fills]); at rest it stands as before.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppSheet(
    onDismissRequest: () -> Unit,
    modifier: Modifier,
    sheetState: SheetState,
    properties: ModalBottomSheetProperties = ModalBottomSheetProperties(),
    content: @Composable ColumnScope.() -> Unit,
) {
    val handle = remember { mutableStateOf(false) }
    ModalBottomSheet(
        onDismissRequest = onDismissRequest,
        modifier = modifier,
        sheetState = sheetState,
        dragHandle = { BottomSheetDefaults.DragHandle(Modifier.watchHeld(handle)) },
        contentWindowInsets = { BottomSheetDefaults.modalWindowInsets },
        properties = properties,
    ) {
        val inside = remember { mutableStateOf(false) }
        val held = remember { derivedStateOf { handle.value || inside.value } }
        Column(Modifier.steadyHeight(sheetState, BottomSheetDefaults.modalWindowInsets).watchHeld(inside)) {
            CompositionLocalProvider(LocalSheetHeld provides held) { content() }
        }
    }
}

/** Whether a finger is down on the handle or the content of the sheet around this. */
private val LocalSheetHeld = compositionLocalOf<State<Boolean>> { mutableStateOf(false) }

/** Sets [held] while a finger is down here. It takes nothing from what is here. */
private fun Modifier.watchHeld(held: MutableState<Boolean>): Modifier = pointerInput(held) {
    try {
        awaitPointerEventScope {
            while (true) held.value = awaitPointerEvent(PointerEventPass.Initial).changes.any { it.pressed }
        }
    } finally {
        held.value = false
    }
}

/** On all of a sheet's content below its handle: the height of [SheetRules.fills], with the sheet's [insets]. */
@OptIn(ExperimentalMaterial3Api::class)
private fun Modifier.steadyHeight(state: SheetState, insets: WindowInsets): Modifier = layout { measurable, constraints ->
    val content = measurable.measure(constraints)
    val bar = insets.getTop(this)
    val offset = try {
        state.requireOffset().toInt()
    } catch (e: IllegalStateException) {
        // Not placed yet: Material reckons with the top.
        0
    }
    val fills = constraints.hasBoundedHeight && SheetRules.fills(constraints.maxHeight - content.height, SheetRules.kept(offset, bar), bar)
    layout(content.width, if (fills) constraints.maxHeight else content.height) { content.place(0, 0) }
}

/**
 * In the content of a sheet whose `confirmValueChange` refuses to hide it while it [stays]. Back then goes to
 * [onBack], which closes the sheet or, while it is busy, does nothing: Material's own handler would draw the
 * sheet smaller under the gesture and leave it so. And a sheet refused on its way down comes back ([keepShown]).
 *
 * With the keyboard up Back is the keyboard's, as long as the window's own handler was there before it.
 * Material's is off while the sheet is below its half: the window, left without one, would take its place anew
 * above the keyboard, and that Back would close the sheet with the text. So one stays on beside the keyboard.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun SheetStays(sheet: SheetState, stays: Boolean, onBack: () -> Unit) {
    val now by rememberUpdatedState(stays)
    val held by LocalSheetHeld.current
    LaunchedEffect(sheet) { sheet.keepShown({ held }) { now } }
    BackHandler(enabled = stays || WindowInsets.isImeVisible, onBack = onBack)
}

/**
 * Runs in the content of a sheet whose `confirmValueChange` can come to refuse its hiding. Refused while
 * Material already moves the sheet, it can end off the screen but open, under a window that takes every
 * tap: while [stays], a sheet resting there is shown again, but not while it is [held] by a finger, which
 * may rest without holding Material's drag.
 */
@OptIn(ExperimentalMaterial3Api::class)
suspend fun SheetState.keepShown(held: () -> Boolean, stays: () -> Boolean) {
    while (true) {
        val place = snapshotFlow { if (stays() && !held()) downAt() else null }.filterNotNull().first()
        delay(SHEET_RESTS_MS)
        if (held() || downAt() != place) continue
        try {
            show()
        } catch (e: CancellationException) {
            // A finger took the sheet (it goes before an animation), or the sheet is gone.
            currentCoroutineContext().ensureActive()
        }
    }
}

/** Where the sheet stands when it is nearer to its hidden place and no animation moves it; null otherwise. */
@OptIn(ExperimentalMaterial3Api::class)
private fun SheetState.downAt(): Float? {
    if (targetValue != SheetValue.Hidden || isAnimationRunning) return null
    return try {
        requireOffset()
    } catch (e: IllegalStateException) {
        // Not placed yet.
        null
    }
}

/** How long a sheet stands still before [keepShown] moves it. */
private const val SHEET_RESTS_MS = 100L

/**
 * On a sheet's content: clear of what covers the sheet at its sides, three buttons or the cut-out of a turned
 * phone ([SheetRules.side]). The bottom is Material's (`BottomSheetDefaults.modalWindowInsets`); what scrolls
 * under the buttons there has their ground over it ([ButtonsGround]).
 */
@Composable
fun Modifier.sheetSides(): Modifier {
    ButtonsGround()
    val insets = WindowInsets.safeDrawing
    val window = LocalWindowInfo.current
    return layout { measurable, constraints ->
        val sheet = constraints.maxWidth
        val left = SheetRules.side(insets.getLeft(this, layoutDirection), window.containerSize.width, sheet)
        val right = SheetRules.side(insets.getRight(this, layoutDirection), window.containerSize.width, sheet)
        val content = measurable.measure(constraints.offset(horizontal = -(left + right)))
        layout(content.width + left + right, content.height) { content.place(left, 0) }
    }
}

/**
 * Before Android 10: the sheet's colour behind the system's buttons at the lower edge, on the sheet's
 * own window. From 10 on the system draws a ground there itself.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ButtonsGround() {
    val window = (LocalView.current.parent as? DialogWindowProvider)?.window ?: return
    val bottom = WindowInsets.navigationBars.getBottom(LocalDensity.current) > 0
    if (!OldAndroidRules.sheetNeedsGround(Build.VERSION.SDK_INT, bottom)) return
    val ground = BottomSheetDefaults.ContainerColor.copy(alpha = 0.9f).toArgb()
    SideEffect {
        // Without effect only from Android 15 on.
        @Suppress("DEPRECATION")
        window.navigationBarColor = ground
    }
}

/**
 * A modal sheet's name for a screen reader, on the `ModalBottomSheet` itself: there it takes the
 * place of Material's own title ("Bottom Sheet"); on what is inside, the two would come in the
 * same moment and only Material's would be heard. The sheet's window has no title of its own ([namedPane]).
 */
fun Modifier.sheetTitle(title: String): Modifier = namedPane(title)
