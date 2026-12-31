package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.SuggestHeight
import io.github.sokolcloud.rustket.app.SuggestKey
import io.github.sokolcloud.rustket.app.SuggestList
import io.github.sokolcloud.rustket.app.SuggestRules
import io.github.sokolcloud.rustket.ffi.SuggestIcon
import io.github.sokolcloud.rustket.ffi.Suggestion
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

/** Where the composer's top edge is in the window, and how wide the composer is (pixels). */
private data class SuggestAnchor(val top: Int, val width: Int)

/** The list's window: its lower edge on the composer's top edge, as wide as the composer. */
private object AboveTheComposer : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize) =
        IntOffset(anchorBounds.left, anchorBounds.top - popupContentSize.height)
}

/**
 * The list of suggestions above the composer, from a place of no height at the composer's top
 * (it moves nothing: neither the timeline nor the field). It is a window of its own (a
 * [Popup]) growing upward from there, so that it may cover the top bar in a low window, never a
 * system bar: its height ([SuggestRules.height]) is bounded by the space from the
 * composer's top up to the status bar's or the cutout's lower edge, and no list is shown when not
 * even one row fits (its title goes first, and is then only said). The window takes no focus (the keyboard stays, typing goes on), leaves Back
 * and taps outside it to the screen (nothing of it is dismissed by them), and keeps the system's
 * back gesture over it. More rows scroll inside.
 */
@Composable
internal fun SuggestPopup(
    list: SuggestList?,
    serverId: String,
    clock: () -> Long,
    chosen: ChosenSuggestion,
    enabled: Boolean,
    onPick: (Suggestion) -> Unit,
) {
    val density = LocalDensity.current
    var anchor by remember { mutableStateOf<SuggestAnchor?>(null) }
    Box(
        modifier = Modifier.fillMaxWidth().onGloballyPositioned {
            anchor = SuggestAnchor(it.positionInWindow().y.roundToInt(), it.size.width)
        },
    ) {
        val at = anchor
        if (list != null && at != null && at.width > 0) {
            val windowPx = with(density) { LocalWindowLayout.current.heightDp.dp.roundToPx() }
            val aboveKeyboard = windowPx - WindowInsets.ime.getBottom(density)
            val free = at.top - WindowInsets.safeDrawing.getTop(density)
            val height = SuggestRules.height(
                with(density) { aboveKeyboard.coerceAtLeast(0).toDp() }.value.toInt(),
                with(density) { free.coerceAtLeast(0).toDp() }.value.toInt(),
                density.fontScale,
            )
            if (height != null) {
                Popup(
                    popupPositionProvider = AboveTheComposer,
                    properties = PopupProperties(
                        focusable = false,
                        dismissOnBackPress = false,
                        dismissOnClickOutside = false,
                        excludeFromSystemGesture = false,
                    ),
                ) {
                    DisposableEffect(chosen) {
                        chosen.shown = true
                        onDispose { chosen.shown = false }
                    }
                    SuggestBox(list, serverId, clock, height, with(density) { at.width.toDp() }, chosen.index, enabled, onPick)
                }
            }
        }
    }
}

@Composable
private fun SuggestBox(
    list: SuggestList,
    serverId: String,
    clock: () -> Long,
    height: SuggestHeight,
    width: Dp,
    chosen: Int?,
    enabled: Boolean,
    onPick: (Suggestion) -> Unit,
) {
    Box {
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shadowElevation = 6.dp,
            shape = RoundedCornerShape(topStart = 12.dp, topEnd = 12.dp),
            modifier = Modifier.width(width),
        ) {
            val title = tr(SuggestRules.title(list.kind))
            // The number once the list stands still, not at every key.
            var count by remember(list.kind) { mutableStateOf<Int?>(null) }
            LaunchedEffect(list) {
                if (list.loading) return@LaunchedEffect
                delay(COUNT_AFTER_MS)
                count = list.items.size
            }
            val counted = count?.let { tr(SuggestRules.counted(title, it)) }
            // Announced when the list appears (and when its kind changes), then with its number. Not a live line: one that
            // changes soon after it was said stays silent, and another line in its place takes the reader's.
            val said = counted ?: title
            val say = rememberSay()
            LaunchedEffect(said) { say(said) }
            Column(Modifier.heightIn(max = height.maxDp.dp).then(if (height.title) Modifier else Modifier.semantics { contentDescription = said })) {
                if (height.title) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().heightIn(min = SuggestRules.HEADER_DP.dp).padding(horizontal = 16.dp),
                    ) {
                        Text(
                            title,
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false).semantics {
                                heading()
                                if (counted != null) contentDescription = counted
                            },
                        )
                        if (list.loading) {
                            Spacer(Modifier.width(8.dp))
                            // Quiet: the server may still add rows.
                            CircularProgressIndicator(modifier = Modifier.size(12.dp).clearAndSetSemantics {}, strokeWidth = 1.5.dp)
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                }
                val rows = rememberLazyListState()
                LaunchedEffect(chosen) {
                    if (chosen == null) return@LaunchedEffect
                    val info = rows.layoutInfo
                    val at = info.visibleItemsInfo.firstOrNull { it.index == chosen }
                    val whole = at != null && at.offset >= info.viewportStartOffset && at.offset + at.size <= info.viewportEndOffset
                    if (!whole) rows.scrollToItem(chosen)
                }
                LazyColumn(Modifier.weight(1f, fill = false), state = rows) {
                    itemsIndexed(list.items) { i, item -> SuggestionRow(item, serverId, clock, chosen = i == chosen, enabled) { onPick(item) } }
                }
            }
        }
    }
}

/** How long the list stands still before its number is said. */
private const val COUNT_AFTER_MS = 1_000L

/** The row of the list a hardware keyboard chose ([suggestKeys]); null: none. */
@Stable
internal class ChosenSuggestion {
    var index by mutableStateOf<Int?>(null)

    /** Whether the list is really on screen: with no room for a row it is not drawn. */
    var shown = false
}

/**
 * The keys of the field while [list] is on screen: Down and Up choose a row ([SuggestRules.move]),
 * Enter and Tab pick the one chosen. Without one, or with another key held, each key means what it
 * means without a list. The field keeps the focus.
 */
internal fun Modifier.suggestKeys(list: SuggestList?, chosen: ChosenSuggestion, onPick: (Suggestion) -> Unit): Modifier = onPreviewKeyEvent { e ->
    if (list == null || !chosen.shown || e.isShiftPressed || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed) return@onPreviewKeyEvent false
    val arrow = when (e.key) {
        Key.DirectionDown -> SuggestKey.DOWN
        Key.DirectionUp -> SuggestKey.UP
        Key.Enter, Key.NumPadEnter, Key.Tab -> null
        else -> return@onPreviewKeyEvent false
    }
    val down = e.type == KeyEventType.KeyDown
    if (arrow != null) {
        if (down) chosen.index = SuggestRules.move(chosen.index, list.items.size, arrow)
        true
    } else {
        val item = chosen.index?.let(list.items::getOrNull) ?: return@onPreviewKeyEvent false
        if (down) onPick(item)
        true
    }
}

/**
 * One row: the icon, the title (with a command's hint), the second line quieter; one button for
 * TalkBack. [chosen] by the keyboard: a fill and a border, the colour alone would hardly show.
 */
@Composable
private fun SuggestionRow(item: Suggestion, serverId: String, clock: () -> Long, chosen: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val row = SuggestRules.row(item)
    val title = row.hint?.let { "${row.title} ${tr(it)}" } ?: row.title
    val second = row.subtitle ?: row.subtitleText?.let { tr(it) }
    val description = SuggestRules.spoken(title, second, SuggestRules.iconText(item.icon)?.let { tr(it) })
    val colors = MaterialTheme.colorScheme
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .then(if (chosen) Modifier.background(colors.secondaryContainer).border(2.dp, colors.primary) else Modifier)
            // The field keeps the focus and the keys: in a window of its own the first row would take the
            // ring, and it would stay there while the arrows choose another.
            .focusProperties { canFocus = false }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = description
                if (chosen) selected = true
            }
            .padding(horizontal = 16.dp, vertical = 6.dp),
    ) {
        Box(Modifier.size(32.dp).clearAndSetSemantics {}, contentAlignment = Alignment.Center) {
            SuggestionIcon(item.icon, row.title, serverId, clock)
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(
                title,
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.clearAndSetSemantics {},
            )
            if (second != null) {
                Text(
                    second,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.clearAndSetSemantics {},
                )
            }
        }
    }
}

@Composable
private fun SuggestionIcon(icon: SuggestIcon, name: String, serverId: String, clock: () -> Long) {
    val tint = MaterialTheme.colorScheme.onSurfaceVariant
    when (icon) {
        is SuggestIcon.User -> Avatar(serverId, icon.avatarUrl, name, KindIcon.DIRECT, 32.dp, clock, presence = icon.status)
        SuggestIcon.Broad -> Icon(AppIcons.Members, contentDescription = null, tint = tint, modifier = Modifier.size(24.dp))
        is SuggestIcon.Room -> {
            val kind = RowRules.kind(icon.kind)
            if (icon.avatarUrl.isNotEmpty()) {
                Avatar(serverId, icon.avatarUrl, name, kind, 32.dp, clock)
            } else {
                Icon(AppIcons.kind(kind), contentDescription = null, tint = tint, modifier = Modifier.size(24.dp))
            }
        }
        is SuggestIcon.Emoji -> Text(icon.glyph, style = MaterialTheme.typography.titleLarge, maxLines = 1, textAlign = TextAlign.Center)
        is SuggestIcon.CustomEmoji -> {
            val bitmap = ((rememberPicture(serverId, icon.url, 28.dp).value as? PictureState.Loaded)?.picture as? Picture.Bitmap)
            if (bitmap != null) {
                Image(bitmap.image, contentDescription = null, contentScale = ContentScale.Fit, modifier = Modifier.size(28.dp))
            }
        }
        SuggestIcon.Command -> Text(
            "/",
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.primary,
            textAlign = TextAlign.Center,
        )
    }
}
