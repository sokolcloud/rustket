package io.github.sokolcloud.rustket.ui

import android.app.LocaleManager
import android.content.Context
import android.content.res.Resources
import android.graphics.Rect
import android.os.Build
import android.os.SystemClock
import android.text.SpannableString
import android.text.style.LocaleSpan
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.composed
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.offset
import io.github.sokolcloud.rustket.app.LastMedia
import io.github.sokolcloud.rustket.app.LastRoom
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.unit.Dp
import io.github.sokolcloud.rustket.app.LayoutRules
import io.github.sokolcloud.rustket.app.ReaderPlace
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
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusTarget
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.semantics.hintText
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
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

/** The picture or video the viewer comes back from ([LastMedia]): the shell provides its own. */
val LocalLastMedia = compositionLocalOf { LastMedia() }

/** Where a screen reader goes on the screen beside the list when its own place went ([BackButton]); null: nowhere. */
val LocalBackStop = compositionLocalOf<ReaderStop?> { null }

/** The text field in the bar over the list on screen (a search, the page that picks a room); null: none is there. */
val LocalBarField = compositionLocalOf<FieldPlace?> { null }

/** Back in a screen's bar. */
@Composable
fun BackButton(onClick: () -> Unit) {
    val stop = LocalBackStop.current
    IconButton(onClick = onClick, modifier = if (stop != null) Modifier.readerStop(stop) else Modifier) {
        Icon(AppIcons.Back, contentDescription = str(R.string.login_back))
    }
}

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

/** [content] with the width it is given (a pane, a window), for what stands beside or under each other by it. */
@Composable
fun ByWidth(content: @Composable (width: Dp) -> Unit) {
    BoxWithConstraints { content(maxWidth) }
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
 * place where the line alone does not say what it is about. Not [live] where the screen's title says it,
 * or a screen reader is sent to it ([readerAnswer]).
 */
@Composable
fun ErrorLine(text: String, modifier: Modifier = Modifier, spoken: String? = null, live: Boolean = true) {
    Text(
        text,
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodyMedium,
        modifier = modifier.semantics {
            if (live) liveRegion = LiveRegionMode.Polite
            if (spoken != null) contentDescription = spoken
        },
    )
}

/**
 * Says a sentence once to a screen reader: for what happens and has no text of its own on screen
 * (a text that is there and changes is a polite live region instead, never both; not one that changes
 * again within ten seconds, which TalkBack leaves out). The only place
 * that announces. In the app's own language ([inAppLanguage]).
 */
@Composable
fun rememberSay(): (String) -> Unit {
    val view = LocalView.current
    return remember(view) {
        { text ->
            @Suppress("DEPRECATION")
            SpokenRules.said(text)?.let { view.announceForAccessibility(it.inAppLanguage(view.context)) }
        }
    }
}

/** Whether the phone's own voice speaks the app's language: the app may have one of its own in the phone's settings. */
@Composable
private fun sameVoice(): Boolean {
    val context = LocalContext.current
    val app = LocalConfiguration.current.locales[0].language
    val phone = remember(context, app) {
        val own = if (Build.VERSION.SDK_INT >= 33) context.getSystemService(LocaleManager::class.java)?.systemLocales?.get(0) else null
        (own ?: Resources.getSystem().configuration.locales[0]).language
    }
    return app == phone
}

/** A field whose text has [error], as [FieldErrorLine] under it shows; [answer]: what was sent was refused ([SpokenRules.fieldError]). */
@Composable
fun Modifier.fieldError(error: String?, answer: Boolean): Modifier {
    val own = SpokenRules.fieldError(error, answer, sameVoice()) ?: return this
    return semantics { error(own) }
}

/**
 * An error in the `supportingText` of its field ([fieldError]). [answer]: the refusal it shows (null: found
 * while the person types), to which a screen reader goes, at [stop]; it is a stop beside the field then.
 */
@Composable
fun FieldErrorLine(text: String, answer: Any?, stop: ReaderStop = rememberReaderStop()) {
    val same = sameVoice()
    val say = rememberSay()
    if (answer == null && !same) LaunchedEffect(text) { say(text) }
    val line = if (answer == null) Modifier else Modifier.readerAnswer(answer, text, stop)
    Text(text, modifier = if (answer == null && same) Modifier else line.semantics(mergeDescendants = true) {})
}

/** This text for a voice of the language the app is in: what no node on screen carries is read by the phone's own voice otherwise. */
internal fun String.inAppLanguage(context: Context): CharSequence =
    SpannableString(this).apply { setSpan(LocaleSpan(context.resources.configuration.locales[0]), 0, length, 0) }

/**
 * The name a window's screen or sheet has for a screen reader, which says it when it opens or changes.
 * The windows' own titles stay as they are made: TalkBack keeps the reader's place by the window's
 * title and its pane's, and one that changed under a sheet would be another window. It forgets the
 * pane's whenever the phone's windows change (another app, the shade, a sheet, the soft keyboard):
 * the pane is told again once this window is back in front, or, for a name that came while the
 * keyboard was up, once that has gone. Whether TalkBack finds the place then depends on which it
 * heard first, so the reader is also put back where it stood ([ReaderReturn]).
 */
fun Modifier.namedPane(title: String): Modifier = composed {
    val view = LocalView.current
    val front = LocalWindowInfo.current.isWindowFocused
    val reader = rememberTouchExploration()
    val back = remember(view, reader) { ReaderReturn(view, reader) }
    DisposableEffect(back) {
        val parent = view.parent as? View
        parent?.accessibilityDelegate = back
        onDispose { parent?.accessibilityDelegate = null }
    }
    var left by remember { mutableStateOf(false) }
    val now by rememberUpdatedState(title)
    LaunchedEffect(front) {
        if (!front) {
            left = true
            back.leave()
        } else if (left) {
            left = false
            view.tellPane(now)
            back.come()
        }
    }
    val keyboard by rememberUpdatedState(LocalWindowLayout.current.keyboard)
    LaunchedEffect(title) {
        // Gone with the screen before, not later by the person's hand: the name was heard then.
        if (!keyboard || withTimeoutOrNull(KEYBOARD_GOES_MS) { snapshotFlow { keyboard }.first { !it } } == null) return@LaunchedEffect
        delay(WINDOWS_MS)
        view.tellPane(title)
    }
    onPreviewKeyEvent { e -> KeyPress.note(e).let { false } }.semantics { paneTitle = title }
}

/** How long the soft keyboard of the screen before may take to go. */
private const val KEYBOARD_GOES_MS = 2_000L

/** How long after the soft keyboard has gone from this window TalkBack still hears of the phone's windows. */
private const val WINDOWS_MS = 300L

/**
 * A screen reader's place in [view]'s window over the time another window or app is in front: [leave]
 * keeps it, [come] puts the reader back where TalkBack did not. Once, at the first place the reader is
 * seen after the return (TalkBack's own choice, also the field that has the input focus); then the person
 * moves it ([SpokenRules.readerBack]). A [ReaderStop] asked for meanwhile goes before.
 */
private class ReaderReturn(private val view: View, private val reader: () -> Boolean) : View.AccessibilityDelegate() {
    /** Where the reader was put last: when the window hears that it is left, Android has taken the reader from it. */
    private var last: AccessibilityNodeInfo? = null
    private var kept: AccessibilityNodeInfo? = null
    private var asks = 0

    /** A finger came to something in the window since it was left: what the reader does then is the person's. */
    private var touched = false

    /** The parent of the view hears each move of the reader in it, and of an exploring finger. */
    override fun onRequestSendAccessibilityEvent(host: ViewGroup, child: View, event: AccessibilityEvent): Boolean {
        if (event.eventType == AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED) last = at()
        if (event.eventType == AccessibilityEvent.TYPE_VIEW_HOVER_ENTER) touched = true
        return super.onRequestSendAccessibilityEvent(host, child, event)
    }

    private fun at(): AccessibilityNodeInfo? = view.accessibilityNodeProvider?.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)

    fun leave() {
        touched = false
        // Kept still where it came back only for a moment (from a sheet that opened a picker).
        if (kept != null) return
        kept = last
        asks = readerAsks
    }

    suspend fun come() {
        val place = kept
        val start = withFrameNanos { it }
        while (place != null && reader() && withFrameNanos { it } - start < RETURN_NANOS) {
            val now = at()
            // Two infos are equal by the node they stand for.
            val back = SpokenRules.readerBack(seen = now != null, kept = now == place, asked = asks != readerAsks, touched = touched) ?: continue
            val provider = view.accessibilityNodeProvider
            if (back && provider != null) {
                val node = view.semanticsNodes().firstOrNull { provider.createAccessibilityNodeInfo(it.id) == place }
                if (node != null) provider.performAction(node.id, AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS, null)
            }
            break
        }
        kept = null
    }
}

/** How long TalkBack may take to choose a place in a window that is back in front. */
private const val RETURN_NANOS = 2_000_000_000L

/** How often a [ReaderStop] was asked for, in any window; on the main thread only. */
private var readerAsks = 0

private fun View.semanticsNodes() = (this as? RootForTest)?.semanticsOwner?.getAllSemanticsNodes(mergingEnabled = false).orEmpty()

/** What Compose sends when a pane called [title] appears, sent for the one that is there. */
private fun View.tellPane(title: String) {
    if (Build.VERSION.SDK_INT < 28) return
    if (context.getSystemService(AccessibilityManager::class.java)?.isEnabled != true) return
    val pane = semanticsNodes().firstOrNull { it.config.getOrNull(SemanticsProperties.PaneTitle) == title } ?: return
    @Suppress("DEPRECATION")
    val event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED)
    event.contentChangeTypes = AccessibilityEvent.CONTENT_CHANGE_TYPE_PANE_APPEARED
    event.className = View::class.java.name
    event.packageName = context.packageName
    event.setSource(this, pane.id)
    event.text.add(title)
    parent?.requestSendAccessibilityEvent(this, event)
}

/**
 * A place a screen reader is sent to ([take]): where a tap's answer stands when that is not under the
 * finger, or what stays when the pressed control goes. By itself the reader would start again at the
 * top of the screen, and cut off what is being said. Marked with [readerStop].
 */
class ReaderStop(private val view: View, private val reader: () -> Boolean) {
    /** When this was asked for last, among all stops ([readerAsks]). */
    private var asked = 0

    /**
     * Moves the reader here once this is on screen; it then reads this stop, so that nothing else
     * need be said. False: no reader explores the screen, it stands here already, or this never came.
     */
    suspend fun take(): Boolean {
        if (!reader()) return false
        asked = ++readerAsks
        return within { focus() }
    }

    /** [take]; [say] for a reader that could not be sent: it stands here already (this reads another text now), or this never came. */
    suspend fun takeOr(say: () -> Unit) {
        if (!take() && reader()) say()
    }

    /**
     * [take], where what goes with the tap had the input focus: Android gives that to the first
     * control of the screen, and the reader follows it there, more than once. It is held here until
     * that is over, or it is sent on to another stop; also one that stands here already. After a
     * touch a reader the person moves on by a swipe or a touch is let go ([SpokenRules.readerHeld]).
     */
    suspend fun takeSettled(): Boolean {
        if (!reader()) return false
        asked = ++readerAsks
        var came = false
        var here = false
        within(SETTLE_NANOS) {
            if (asked != readerAsks) return@within true
            val nodes = view.semanticsNodes()
            val stop = nodes.firstOrNull { it.config.getOrNull(ReaderStopKey) === this } ?: return@within false
            if (!here) {
                // Refused only where the reader stands already.
                if (focus(stop)) came = true
                here = true
                return@within false
            }
            when (SpokenRules.readerHeld(byKey = SubmitRules.pressedByKey(KeyPress.msAgo()), place = place(stop, nodes))) {
                true -> if (focus(stop)) came = true
                false -> return@within true
                null -> Unit
            }
            false
        }
        return came
    }

    /**
     * [takeSettled], for what begins as a sheet of this window closes (an edit from a message's menu):
     * the window is in front again first, and TalkBack has chosen its place there, which would undo it.
     */
    suspend fun takeReturned(): Boolean {
        if (!reader()) return false
        val mine = ++readerAsks
        asked = mine
        within(RETURN_NANOS) { mine != readerAsks || view.hasWindowFocus() && at() != null }
        return mine == readerAsks && takeSettled()
    }

    private fun at(): AccessibilityNodeInfo? = view.accessibilityNodeProvider?.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY)

    private fun focus(): Boolean = view.semanticsNodes().firstOrNull { it.config.getOrNull(ReaderStopKey) === this }?.let(::focus) == true

    private fun focus(stop: SemanticsNode): Boolean =
        view.accessibilityNodeProvider?.performAction(stop.id, AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS, null) == true

    private fun place(stop: SemanticsNode, nodes: List<SemanticsNode>): ReaderPlace {
        val provider = view.accessibilityNodeProvider ?: return ReaderPlace.NOWHERE
        val at = at() ?: return ReaderPlace.NOWHERE
        if (provider.createAccessibilityNodeInfo(stop.id)?.isAccessibilityFocused == true) return ReaderPlace.STOP
        val rect = Rect().also(at::getBoundsInScreen)
        val origin = IntArray(2).also(view::getLocationOnScreen)
        val first = nodes.filter { SemanticsProperties.Focused in it.config && it.boundsInRoot.height > 0f }.minByOrNull { it.boundsInRoot.top } ?: return ReaderPlace.ELSEWHERE
        return if (rect.top < origin[1] + first.boundsInRoot.bottom) ReaderPlace.TOP else ReaderPlace.ELSEWHERE
    }

    /** [take], once the reader's place went away with what stood there; a reader that keeps its place is left there. */
    suspend fun takeLost() {
        if (!reader()) return
        within { at() == null && focus() }
    }

    /**
     * [take] in this moment from [there], which is about to go: the reader never stands on another control in
     * between, where a second double tap would press that one. A reader that stands elsewhere is left there.
     * False only when it still stands [there]: this is not on screen (a title that a long list scrolled away).
     */
    fun takeAtOnce(there: ReaderStop): Boolean {
        if (!reader() || !there.stands()) return true
        asked = ++readerAsks
        return focus()
    }

    /**
     * [take] from [first], the screen's first control, where TalkBack goes by itself once its place went away; a
     * reader that stands elsewhere, or here already ([takeAtOnce]), is left there.
     */
    suspend fun takeFrom(first: ReaderStop) {
        if (!reader() || stands()) return
        val mine = ++readerAsks
        asked = mine
        within(RETURN_NANOS) { mine != readerAsks || first.stands() && focus() }
    }

    private fun stands(): Boolean {
        val stop = view.semanticsNodes().firstOrNull { it.config.getOrNull(ReaderStopKey) === this } ?: return false
        return view.accessibilityNodeProvider?.createAccessibilityNodeInfo(stop.id)?.isAccessibilityFocused == true
    }

    /** Asks [done] after each frame, until it is or [nanos] went by. */
    private suspend fun within(nanos: Long = READER_NANOS, done: () -> Boolean): Boolean {
        val start = withFrameNanos { it }
        while (!done()) {
            if (withFrameNanos { it } - start > nanos) return false
        }
        return true
    }
}

private val ReaderStopKey = SemanticsPropertyKey<ReaderStop>("ReaderStop")

/** How long a stop may take to come on screen: half a second. */
private const val READER_NANOS = 500_000_000L

/** How long a stop is held against the input focus the reader follows: on a slow phone it does over half a second later. */
private const val SETTLE_NANOS = 1_000_000_000L

@Composable
fun rememberReaderStop(): ReaderStop {
    val view = LocalView.current
    val reader = rememberTouchExploration()
    return remember(view, reader) { ReaderStop(view, reader) }
}

/** This is where [stop] sends the reader: on the node that is the stop itself. */
fun Modifier.readerStop(stop: ReaderStop): Modifier = semantics { set(ReaderStopKey, stop) }

/**
 * A line that answers a tap made elsewhere on the screen, whose control goes or leaves the screen
 * with it ([key]: the answer, null: none yet): a screen reader goes to it and reads it, or is told
 * its [text] ([ReaderStop.takeOr]). Live only for one that does not explore by touch, or it would be heard twice.
 */
@Composable
fun Modifier.readerAnswer(key: Any?, text: String, stop: ReaderStop = rememberReaderStop()): Modifier {
    val reader = rememberTouchExploration()
    val say = rememberSay()
    LaunchedEffect(key) { if (key != null) stop.takeOr { say(text) } }
    return readerStop(stop).semantics { if (!reader()) liveRegion = LiveRegionMode.Polite }
}

private const val OTHER_CARD_MS = 300L

/** What opens the picture or video at [url] from [card] ([LastMedia]): a screen reader and the keyboard are back on it after the viewer. Before the clickable. */
@Composable
fun Modifier.readerBackFrom(url: String, card: String? = null): Modifier {
    val last = LocalLastMedia.current
    val stop = rememberReaderStop()
    val focus = remember { FocusRequester() }
    val input = LocalInputModeManager.current
    LaunchedEffect(last, stop) {
        var began = false
        if (!last.take(url, card)) {
            began = last.began(url)
            if (!last.isOf(url) && !began) return@LaunchedEffect
            // Another card of the same picture: its turn only when the one that opened it did not come. Then the
            // picture the viewer went on from.
            delay(if (began) 2 * OTHER_CARD_MS else OTHER_CARD_MS)
            if (!(if (began) last.takeFirst(url, card) else last.take(url))) return@LaunchedEffect
        }
        if (input.inputMode == InputMode.Keyboard) {
            withFrameNanos {}
            focus.requestFocus()
        }
        // That late TalkBack has chosen a place of its own, or does so now.
        if (began) stop.takeSettled() else stop.take()
    }
    return focusRequester(focus).readerStop(stop)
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
 * of a sideways one, whose keys are the left and right arrows: [orientation]). The ring stands
 * [ringGap] outside of what scrolls, which moves nothing: on the edge it would run over the letters.
 */
@Composable
fun Modifier.keyScroll(state: ScrollableState, orientation: Orientation = Orientation.Vertical, ringGap: Dp = 4.dp, viewPx: () -> Int): Modifier {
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
        .outset(ringGap)
        .focusProperties { canFocus = scrolls && input.inputMode == InputMode.Keyboard }
        .focusTarget()
        .indication(source, LocalIndication.current)
        .padding(ringGap)
}

/**
 * What follows is [gap] larger on every side without moving anything: a ring drawn there stands
 * off a text that has no margin of its own. Followed by `padding(gap)`.
 */
fun Modifier.outset(gap: Dp): Modifier = layout { measurable, constraints ->
    val px = gap.roundToPx()
    val placeable = measurable.measure(constraints.offset(2 * px, 2 * px))
    layout(placeable.width - 2 * px, placeable.height - 2 * px) { placeable.place(-px, -px) }
}

/**
 * Text that can be selected ([SelectionContainer]) without being a stop of the keyboard, which has
 * nothing to do on it and would see no ring. A selection made by touch keeps the focus it took.
 */
@Composable
fun Selectable(content: @Composable () -> Unit) {
    val input = LocalInputModeManager.current
    var holds by remember { mutableStateOf(false) }
    SelectionContainer(
        Modifier.onFocusChanged { holds = it.isFocused }.focusProperties { canFocus = holds || input.inputMode != InputMode.Keyboard },
        content,
    )
}

/**
 * Where the keyboard goes on when what has its focus in here goes away or is turned off (Compose
 * then drops the focus): [lost] is called once [content], which stands for what can be pressed
 * here, changed and nothing in here has the focus any more. For what stays itself (a container,
 * a button that is turned off). Only in the keyboard's input mode. To a text field only where
 * that opens no soft keyboard ([rememberFieldKeys]); a screen reader itself is sent to it, or to the
 * line that says why it was refused ([field]: its stop), or it would follow the focus to the first control.
 */
@Composable
fun Modifier.focusGoesOn(content: Any?, field: ReaderStop? = null, lost: () -> Unit): Modifier {
    val input = LocalInputModeManager.current
    val fieldKeys = rememberFieldKeys()
    val goOn by rememberUpdatedState(lost)
    var inside by remember { mutableStateOf(false) }
    // As it was before this change is applied.
    val had = inside
    LaunchedEffect(content) {
        if (!had || input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        withFrameNanos {}
        if (inside) return@LaunchedEffect
        if (field == null || fieldKeys()) goOn()
        field?.takeSettled()
    }
    return onFocusChanged { inside = it.hasFocus }
}

/** Whether one control has the keyboard's focus ([FocusGoesAtOnce]); its `onFocusChanged` sets it. */
internal class HasFocus {
    var now = false
}

/**
 * [focusGoesOn] from one button ([there]: it is shown and on) to a text field that stays: [toField] is called
 * already in the composition in which the button goes or is turned off, if it had the focus ([button]). So the focus
 * stands on no other control at the next key: a second Enter would press that one (Back, or a sheet's handle, which closes it).
 * [reader] is called with it, whatever had the focus: a screen reader's own place ([ReaderStop.takeAtOnce]).
 */
@Composable
internal fun FocusGoesAtOnce(
    there: Boolean,
    button: HasFocus,
    fieldKeys: () -> Boolean = rememberFieldKeys(),
    reader: () -> Unit = {},
    toField: () -> Unit,
) {
    val was = remember { booleanArrayOf(there) }
    // As it was before this change is applied.
    val had = button.now
    SideEffect {
        if (was[0] && !there) {
            // A button that is taken away may not say that it lost the focus.
            button.now = false
            reader()
            if (had && fieldKeys()) toField()
        }
        was[0] = there
    }
}

/** A text field that stays where a button of its screen goes ([goesAtOnce]): the [focus] and the [stop] that send the keyboard and a screen reader to it. */
class FieldPlace(val stop: ReaderStop) {
    val focus = FocusRequester()
    private val view = BringIntoViewRequester()

    /** On the field. */
    val here: Modifier = Modifier.bringIntoViewRequester(view).focusRequester(focus).readerStop(stop)

    /** A screen reader goes to the field, which a long list may have scrolled away: it is scrolled back first. */
    suspend fun take() {
        view.bringIntoView()
        stop.take()
    }
}

@Composable
fun rememberFieldPlace(): FieldPlace {
    val stop = rememberReaderStop()
    return remember(stop) { FieldPlace(stop) }
}

/**
 * On a button that goes, or is turned off, as it is pressed ([there]: it is shown and on): [FocusGoesAtOnce] to a text
 * field ([toField]), a screen reader by [reader], which gets the button's [stop]. Made outside the lazy list the button
 * stands in, which takes it away later; in a column it has gone by then ([goingButton]).
 */
@Composable
internal fun Modifier.goesAtOnce(there: Boolean, reader: (ReaderStop) -> Unit, stop: ReaderStop = rememberReaderStop(), toField: () -> Unit): Modifier {
    val focused = remember { HasFocus() }
    FocusGoesAtOnce(there, focused, reader = { reader(stop) }, toField = toField)
    return onFocusChanged { focused.now = it.hasFocus }.readerStop(stop)
}

/** What a button that goes needs ([goingButton]). */
internal class GoingButton(val modifier: Modifier, val onClick: () -> Unit)

/**
 * [goesAtOnce] for a button in a form's column, to this field: a screen reader is sent there as the button is pressed,
 * before [press] takes it away, also where the field is scrolled back first.
 */
@Composable
internal fun FieldPlace.goingButton(there: Boolean, press: () -> Unit): GoingButton {
    val from = rememberReaderStop()
    val modifier = Modifier.goesAtOnce(there, reader = {}, stop = from) { focus.requestFocus() }
    val scope = rememberCoroutineScope()
    return GoingButton(modifier) {
        if (stop.takeAtOnce(from)) press() else scope.launch { try { take() } finally { press() } }
    }
}

/** Reads whether a text field may be given the focus unasked now ([SubmitRules.fieldKeys]). */
@Composable
fun rememberFieldKeys(): () -> Boolean {
    val input = LocalInputModeManager.current
    val reader = rememberTouchExploration()
    return remember(input, reader) { { SubmitRules.fieldKeys(input.inputMode == InputMode.Keyboard, reader(), KeyPress.msAgo()) } }
}

/** When a control was last pressed by a key of a real keyboard, in any window of the app ([namedPane] notes it). */
private object KeyPress {
    private var at: Long? = null

    fun msAgo(): Long? = at?.let { SystemClock.uptimeMillis() - it }

    /** A soft keyboard's own Enter comes from no real device. */
    fun note(e: KeyEvent) {
        if (e.key in PRESSING && e.nativeKeyEvent.device?.isVirtual == false) at = e.nativeKeyEvent.eventTime
    }

    private val PRESSING = setOf(Key.Enter, Key.NumPadEnter, Key.DirectionCenter, Key.Spacebar)
}

/** A form's field while the form is sent ([SubmitRules.fieldEnabled]); it takes no edit then in either case. */
@Composable
fun fieldEnabled(busy: Boolean): Boolean =
    SubmitRules.fieldEnabled(busy, keyboard = LocalInputModeManager.current.inputMode == InputMode.Keyboard, reader = rememberTouchExploration()())

/** Whether that field is read-only then ([SubmitRules.fieldReadOnly]); its `onValueChange` refuses the edit too. */
@Composable
fun fieldReadOnly(busy: Boolean): Boolean = SubmitRules.fieldReadOnly(busy, reader = rememberTouchExploration()())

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

/**
 * That a trip to the background emptied what was typed. A screen reader goes to it once the window
 * is back: said by itself it would be lost under the emptied field and the keyboard.
 */
@Composable
fun ClearedLine() {
    val back = LocalWindowInfo.current.isWindowFocused
    var seen by remember { mutableStateOf(false) }
    if (back) SideEffect { seen = true }
    val cleared = str(R.string.mobile_profile_cleared)
    Text(
        cleared,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.readerAnswer(true.takeIf { seen }, cleared),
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
