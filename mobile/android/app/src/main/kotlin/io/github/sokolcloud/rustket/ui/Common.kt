package io.github.sokolcloud.rustket.ui

import android.view.accessibility.AccessibilityManager
import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.composed
import androidx.compose.ui.focus.onFocusChanged
import io.github.sokolcloud.rustket.app.LastRoom
import kotlinx.coroutines.delay
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.unit.Dp
import io.github.sokolcloud.rustket.app.LayoutRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.FocusKeys
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.ScrollKey
import io.github.sokolcloud.rustket.app.SheetRules
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.TabMove
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.FocusInteraction
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusTarget
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.hintText
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.l10n.TextResolver
import io.github.sokolcloud.rustket.l10n.textResolver
import kotlinx.coroutines.awaitCancellation

val LocalTexts = staticCompositionLocalOf<TextResolver> { error("no TextResolver provided") }

/** Provides the resolver of the generated strings, one per configuration. */
@Composable
fun ProvideTexts(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val resolver = remember(context) { textResolver(context) }
    CompositionLocalProvider(LocalTexts provides resolver, content = content)
}

/** A text of the logic layer, in the user's language. */
@Composable
fun tr(text: LocalizedText): String = LocalTexts.current.resolve(text)

/**
 * A generated string. Always formatted, also without arguments: the generated files escape a
 * literal `%` as `%%`.
 */
@Composable
fun str(@StringRes id: Int, vararg args: Any): String = stringResource(id, *args)

/**
 * The content widths every screen uses ([LayoutRules]; mobile/android/README.md, "Window
 * sizes"): a screen states no width of its own, it goes through these and [boundedTo] or
 * [BoundedRows].
 */
object Widths {
    /** Forms: sign-in, settings, the profile. */
    val Form: Dp = LayoutRules.FORM_DP.dp

    /** Lists: the room list, threads, details, members, files, search results, the directory. */
    val List: Dp = LayoutRules.LIST_DP.dp

    /** The chat: timeline, composer, suggestions, typing line, unread bar. */
    val Chat: Dp = LayoutRules.CHAT_DP.dp
}

/**
 * The window as the shell measured it (dp): its size and whether the keyboard is up. Screens
 * read this, never the window themselves, so that one place decides from it.
 */
@Immutable
data class WindowLayout(val widthDp: Int, val heightDp: Int, val keyboard: Boolean)

val LocalWindowLayout = compositionLocalOf { WindowLayout(0, 0, keyboard = false) }

/**
 * How the room list opens something ([LayoutRules.listOpensAsk]): beside a screen that is not
 * the list ([beside], two panes) it first asks that screen whether it may be left ([holds]:
 * `AppCore.holdsLeave`, which shows the screen's own question) and opens nothing while it holds;
 * a row of the room that is itself the screen beside opens nothing ([LayoutRules.rowTapOpens]).
 * In one pane, or beside the list's placeholder, it opens at once.
 */
class ListGate(private val beside: Screen?, private val holds: (Screen) -> Boolean) {
    fun open(action: () -> Unit) {
        if (beside == null || !holds(beside)) action()
    }

    fun openRoom(rid: String, action: () -> Unit) {
        if (beside != null && !LayoutRules.rowTapOpens(beside, rid)) return
        open(action)
    }
}

/** The list's [ListGate]: the shell provides it to the list pane; elsewhere it opens at once. */
val LocalListGate = compositionLocalOf { ListGate(null) { false } }

/** The room the one pane's list comes back from ([LastRoom]): the shell provides its own. */
val LocalLastRoom = compositionLocalOf { LastRoom() }

/** Centred, at most [max] wide, in the width it is given (a pane, a window). */
fun Modifier.boundedTo(max: Dp): Modifier =
    this.fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = max).fillMaxWidth()

/**
 * A scrolling list whose rows are at most [max] wide and centred: [content] gets the side padding
 * ([LayoutRules.sidePaddingDp]) for its `contentPadding`, so that the list itself keeps the whole
 * width and a drag in the margin scrolls it.
 */
@Composable
fun BoundedRows(max: Dp, modifier: Modifier = Modifier, content: @Composable (side: Dp) -> Unit) {
    // It fills what it is given (a weight, a pane), as the list inside does.
    BoxWithConstraints(modifier.fillMaxSize()) {
        val side = LayoutRules.sidePaddingDp(maxWidth.value.toInt(), max.value.toInt()).dp
        content(side)
    }
}

/**
 * A form field of a [ScreenColumn] that comes into view whole, its label and supporting text
 * included: the text field itself keeps only its inner line in view, which leaves an outlined
 * field's label above the top edge in a low window. While it has the focus this asks for the
 * field's decorated bounds (this modifier's node, which holds the label's space) once the
 * keyboard has settled, again when the keyboard opens or closes or the window changes
 * ([LocalWindowLayout]'s derived flag and size, not each frame of the keyboard's animation). A
 * field already whole in view (a phone upright) does not move.
 */
fun Modifier.wholeInView(): Modifier = composed {
    val requester = remember { BringIntoViewRequester() }
    var focused by remember { mutableStateOf(false) }
    val window = LocalWindowLayout.current
    LaunchedEffect(focused, window) {
        if (!focused) return@LaunchedEffect
        // After the keyboard's travel (a new window or keyboard state starts this again): the
        // field is fitted into the viewport that stays.
        delay(SETTLE_MS)
        requester.bringIntoView()
    }
    this.bringIntoViewRequester(requester).onFocusChanged { focused = it.hasFocus }
}

/** About the keyboard's travel. */
private const val SETTLE_MS = 350L

/**
 * A screen's scrolling column: inside the bars, above the keyboard, at most [Widths.Form] wide;
 * [scroll] held by the caller when the place must outlive the screen.
 */
@Composable
fun ScreenColumn(padding: PaddingValues, scroll: ScrollState = rememberScrollState(), content: @Composable ColumnScope.() -> Unit) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = Widths.Form)
                .fillMaxWidth()
                .verticalScroll(scroll)
                .padding(horizontal = 24.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

/**
 * Work in progress in words. Silent, unless it took the place of the button just tapped and no title says so ([live]):
 * then one node, since a live region does not say what its parts say as stops of their own.
 */
@Composable
fun Progress(label: String, live: Boolean = false) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = if (live) Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite } else Modifier) {
        // Material's ring is a stop of its own, also inside a merged node; the words say it.
        CircularProgressIndicator(modifier = Modifier.clearAndSetSemantics {}.size(20.dp), strokeWidth = 2.dp)
        Text(label, modifier = Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

/**
 * An error; a screen reader announces it when it appears or changes. [spoken]: what is read in its
 * place where the line alone does not say what it is about. Not [live] where the screen's title says it.
 */
@Composable
fun ErrorLine(text: String, spoken: String? = null, live: Boolean = true) {
    Text(
        text,
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.semantics {
            if (live) liveRegion = LiveRegionMode.Polite
            if (spoken != null) contentDescription = spoken
        },
    )
}

/**
 * Says a sentence once to a screen reader: for what happens and has no text of its own on screen
 * (a text that is there and changes is a polite live region instead, never both). The only place
 * that announces.
 */
@Composable
fun rememberSay(): (String) -> Unit {
    val view = LocalView.current
    return remember(view) {
        { text ->
            @Suppress("DEPRECATION")
            SpokenRules.said(text)?.let { view.announceForAccessibility(it) }
        }
    }
}

/**
 * Whether a tall sheet opens whole ([SheetRules.whole]): a screen reader or the keyboard's keys in
 * use, as it was when the sheet opened (a change under an open sheet would close it).
 */
@Composable
fun rememberWholeSheet(): Boolean {
    val reader = rememberTouchExploration()
    val input = LocalInputModeManager.current
    return remember { SheetRules.whole(reader(), input.inputMode == InputMode.Keyboard) }
}

/** Reads whether a screen reader explores by touch now. */
@Composable
fun rememberTouchExploration(): () -> Boolean {
    val context = LocalContext.current
    return remember(context) { { context.getSystemService(AccessibilityManager::class.java)?.isTouchExplorationEnabled == true } }
}

/** [size] at the user's font size: a small sign that grows with the text beside it. */
@Composable
fun fontDp(size: TextUnit): Dp = with(LocalDensity.current) { size.toDp() }

/** One line for a name, two at a larger font ([LargeFont]). */
@Composable
fun nameLines(): Int = LargeFont.lines(LocalDensity.current.fontScale)

/**
 * Texts beside each other: at the usual font size one line, on which the one that takes
 * [content]'s modifier gives way; at a larger one they wrap instead ([LargeFont]).
 */
@Composable
fun WrappingLine(gap: Dp, modifier: Modifier = Modifier, content: @Composable (givesWay: Modifier) -> Unit) {
    if (LargeFont.wraps(LocalDensity.current.fontScale)) {
        FlowRow(modifier, horizontalArrangement = Arrangement.spacedBy(gap), itemVerticalAlignment = Alignment.CenterVertically) { content(Modifier) }
    } else {
        Row(modifier, horizontalArrangement = Arrangement.spacedBy(gap), verticalAlignment = Alignment.CenterVertically) {
            content(Modifier.weight(1f, fill = false))
        }
    }
}

/**
 * Tab and Shift+Tab leave a field of several lines ([FocusKeys.tab]); by itself it would type a tab
 * character, and a keyboard could not get out. Every field that is not of a single line has it.
 */
@Composable
fun Modifier.tabLeaves(): Modifier {
    val focus = LocalFocusManager.current
    return onPreviewKeyEvent { e ->
        if (e.key != Key.Tab) return@onPreviewKeyEvent false
        when (FocusKeys.tab(e.type == KeyEventType.KeyDown, e.isShiftPressed, e.isCtrlPressed, e.isAltPressed, e.isMetaPressed)) {
            TabMove.NEXT -> focus.moveFocus(FocusDirection.Next)
            TabMove.PREVIOUS -> focus.moveFocus(FocusDirection.Previous)
            TabMove.NOTHING -> {}
            null -> return@onPreviewKeyEvent false
        }
        true
    }
}

/**
 * Ctrl+Enter in a field of several lines does what its button would ([FocusKeys.sends]); [onSend]
 * itself refuses what the button would not take. Enter alone is a new line.
 */
fun Modifier.ctrlEnter(onSend: () -> Unit): Modifier = onPreviewKeyEvent { e ->
    if (e.key != Key.Enter && e.key != Key.NumPadEnter) return@onPreviewKeyEvent false
    if (!FocusKeys.sends(e.isCtrlPressed, e.isShiftPressed, e.isAltPressed, e.isMetaPressed)) return@onPreviewKeyEvent false
    // Once a press: a key held down repeats itself.
    if (e.type == KeyEventType.KeyDown && e.nativeKeyEvent.repeatCount == 0) onSend()
    true
}

/**
 * The name of a field that has only a placeholder ([hint], the same words): with text in it the
 * placeholder is gone for a screen reader too. Never a `contentDescription`, which would hide the text.
 */
fun Modifier.fieldHint(text: CharSequence, hint: String): Modifier {
    val said = SpokenRules.hint(text, hint) ?: return this
    return semantics { hintText = said }
}

/**
 * The arrow and page keys scroll [state] ([FocusKeys.scroll]); at its end they move the focus on.
 * While there is something to scroll, a keyboard can stop here (with the focus ring); a touch
 * never does. Not `focusable()`: its semantics would make a screen reader read all that is inside
 * as one. Apply it outside the scrolling modifier. [viewPx]: the height of what is seen (the width
 * of a sideways one, whose keys are the left and right arrows: [orientation]).
 */
@Composable
fun Modifier.keyScroll(state: ScrollableState, orientation: Orientation = Orientation.Vertical, viewPx: () -> Int): Modifier {
    val input = LocalInputModeManager.current
    val style = MaterialTheme.typography.bodyMedium
    val line = with(LocalDensity.current) { style.lineHeight.toPx() }
    val scrolls by remember(state) { derivedStateOf { viewPx() > 0 && (state.canScrollBackward || state.canScrollForward) } }
    val source = remember { MutableInteractionSource() }
    var focused by remember { mutableStateOf(false) }
    LaunchedEffect(focused) {
        if (!focused) return@LaunchedEffect
        val focus = FocusInteraction.Focus()
        source.emit(focus)
        try {
            awaitCancellation()
        } finally {
            source.tryEmit(FocusInteraction.Unfocus(focus))
        }
    }
    return this
        .onKeyEvent { e ->
            if (e.type != KeyEventType.KeyDown || e.isShiftPressed || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed) return@onKeyEvent false
            val sideways = orientation == Orientation.Horizontal
            val key = when (e.key) {
                Key.DirectionLeft -> ScrollKey.LEFT.takeIf { sideways }
                Key.DirectionRight -> ScrollKey.RIGHT.takeIf { sideways }
                Key.DirectionUp -> ScrollKey.UP.takeUnless { sideways }
                Key.DirectionDown -> ScrollKey.DOWN.takeUnless { sideways }
                Key.PageUp -> ScrollKey.PAGE_UP.takeUnless { sideways }
                Key.PageDown -> ScrollKey.PAGE_DOWN.takeUnless { sideways }
                else -> null
            } ?: return@onKeyEvent false
            val by = FocusKeys.scroll(key, line, viewPx().toFloat(), state.canScrollBackward, state.canScrollForward) ?: return@onKeyEvent false
            state.dispatchRawDelta(by)
            true
        }
        .onFocusChanged { focused = it.isFocused }
        .focusProperties { canFocus = scrolls && input.inputMode == InputMode.Keyboard }
        .focusTarget()
        .indication(source, LocalIndication.current)
}

/**
 * Where the keyboard goes on when what has its focus in here goes away or is turned off (Compose
 * then drops the focus): [lost] is called once [content], which stands for what can be pressed
 * here, changed and nothing in here has the focus any more. For what stays itself (a container,
 * a button that is turned off). Only in the keyboard's input mode.
 */
@Composable
fun Modifier.focusGoesOn(content: Any?, lost: () -> Unit): Modifier {
    val input = LocalInputModeManager.current
    val goOn by rememberUpdatedState(lost)
    var inside by remember { mutableStateOf(false) }
    // As it was before this change is applied.
    val had = inside
    LaunchedEffect(content) {
        if (!had || input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        withFrameNanos {}
        if (!inside) goOn()
    }
    return onFocusChanged { inside = it.hasFocus }
}

/** A form's field while the form is sent ([SubmitRules.fieldEnabled]); it takes no edit then in either case. */
@Composable
fun fieldEnabled(busy: Boolean): Boolean = SubmitRules.fieldEnabled(busy, keyboard = LocalInputModeManager.current.inputMode == InputMode.Keyboard)

/**
 * A form's button. While [busy] it stays where it is and keeps the focus (a disabled button loses
 * the keyboard's place): a ring and [busyLabel] in it, and a tap does nothing ([SubmitRules]).
 * [outlined]: it looks as an `OutlinedButton`, in its height.
 */
@Composable
fun SubmitButton(
    label: String,
    busyLabel: String,
    busy: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    outlined: Boolean = false,
) {
    Button(
        onClick = { if (SubmitRules.takesTap(busy, enabled)) onClick() },
        enabled = SubmitRules.enabled(busy, enabled),
        modifier = (if (outlined) modifier else modifier.heightIn(min = 48.dp)).semantics { if (busy) stateDescription = busyLabel },
        shape = if (outlined) ButtonDefaults.outlinedShape else ButtonDefaults.shape,
        colors = if (outlined) ButtonDefaults.outlinedButtonColors() else ButtonDefaults.buttonColors(),
        elevation = if (outlined) null else ButtonDefaults.buttonElevation(),
        border = if (outlined) ButtonDefaults.outlinedButtonBorder(enabled = SubmitRules.enabled(busy, enabled)) else null,
    ) {
        if (busy) {
            // The button's own colour: the ring's default is the button's background.
            CircularProgressIndicator(
                modifier = Modifier.clearAndSetSemantics {}.size(18.dp),
                color = LocalContentColor.current,
                strokeWidth = 2.dp,
            )
            Spacer(Modifier.width(8.dp))
        }
        Text(if (busy) busyLabel else label)
    }
}

/** Two buttons side by side, each half of the width; at a larger font as wide as their words, under each other where they do not fit. */
@Composable
fun TwoButtons(content: @Composable (each: Modifier) -> Unit) {
    if (LargeFont.wraps(LocalDensity.current.fontScale)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) { content(Modifier) }
    } else {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) { content(Modifier.weight(1f)) }
    }
}

/** That a trip to the background emptied what was typed; said when the app is back. */
@Composable
fun ClearedLine() {
    Text(
        str(R.string.mobile_profile_cleared),
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** A chosen chip's check, its `leadingIcon`: the colours alone hardly differ. The chip itself says that it is selected. */
fun chosenCheck(selected: Boolean): (@Composable () -> Unit)? =
    if (selected) ({ Icon(AppIcons.Check, contentDescription = null, modifier = Modifier.size(18.dp)) }) else null

/** A ring that says what it stands for (Material's own says only "in progress"); nothing is announced. The size is Material's. */
@Composable
fun LoadingRing(modifier: Modifier = Modifier, label: String = str(R.string.sidebar_thread_loading), size: Dp = 40.dp, strokeWidth: Dp = 4.dp) {
    CircularProgressIndicator(modifier = modifier.semantics { contentDescription = label }.size(size), strokeWidth = strokeWidth)
}

/** [LoadingRing]'s bar: [modifier] says how wide and where. */
@Composable
fun LoadingBar(modifier: Modifier = Modifier, label: String = str(R.string.sidebar_thread_loading)) {
    LinearProgressIndicator(modifier = modifier.semantics { contentDescription = label })
}

/**
 * Brings its text into view when [key] comes or changes (null: not now): what a tap further down the screen
 * answered. [settled]: once what else moves the screen came to rest (a sheet over it closed, with its keyboard).
 */
@Composable
fun Modifier.intoViewWhen(key: Any?, settled: Boolean = false): Modifier {
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(key) {
        if (key == null) return@LaunchedEffect
        if (settled) delay(SETTLE_MS)
        requester.bringIntoView()
    }
    return bringIntoViewRequester(requester)
}

/**
 * [clock] read every [periodMs] while the screen is resumed and [enabled] (for countdowns);
 * otherwise the time of the last read.
 */
@Composable
fun rememberNow(clock: () -> Long, enabled: Boolean, periodMs: Long = 1_000): Long {
    var now by remember { mutableLongStateOf(clock()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(enabled, lifecycle, periodMs) {
        now = clock()
        if (!enabled) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                now = clock()
                delay(periodMs)
            }
        }
    }
    return now
}
