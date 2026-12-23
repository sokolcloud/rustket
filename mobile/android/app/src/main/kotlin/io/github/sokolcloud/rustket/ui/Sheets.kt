package io.github.sokolcloud.rustket.ui

import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.SheetState
import androidx.compose.material3.SheetValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp

/**
 * The state of a modal sheet that opens afresh after a configuration change (a rotation), as on
 * its first open. Material's `rememberModalBottomSheetState` keeps the sheet's place in the saved
 * state: a sheet open at full height in landscape comes back `Expanded` in portrait, where it can
 * also be half open, and Material's Back then only lowers it to half instead of closing it (the
 * first Back seemed ignored: the Files' player kept playing with its controls on screen). Every
 * modal sheet of the app takes its state from here. A short sheet passes [skipPartiallyExpanded]:
 * with no half state, one Back closes it however it became expanded (content that came late, a
 * drag up); only the message menu and the reaction picker (a grid taller than the screen) keep a
 * half state (the picker opens whole for a screen reader and the keyboard: [rememberWholeSheet]).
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
