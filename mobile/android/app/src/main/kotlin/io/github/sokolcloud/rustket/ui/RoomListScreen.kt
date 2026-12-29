package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.traversalIndex
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.os.ConfigurationCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.BadgePalette
import io.github.sokolcloud.rustket.app.BadgeTone
import io.github.sokolcloud.rustket.app.FindRules
import io.github.sokolcloud.rustket.app.FoldMark
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.ListContent
import io.github.sokolcloud.rustket.app.ListHold
import io.github.sokolcloud.rustket.app.ListRules
import io.github.sokolcloud.rustket.app.OutcomeWatch
import io.github.sokolcloud.rustket.app.RoomItem
import io.github.sokolcloud.rustket.app.RoomListView
import io.github.sokolcloud.rustket.app.RoomTime
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.ScrollAnchor
import io.github.sokolcloud.rustket.app.SearchItem
import io.github.sokolcloud.rustket.app.SearchLines
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.app.text
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.semantics.selected
import java.time.ZoneId
import kotlinx.coroutines.CancellationException

/**
 * The room list of a signed-in (or suspended) account, with the strip and the search's states;
 * rows at most [Widths.List] wide. [newButton]: the "+" button is over the list, which ends with
 * room for it ([NEW_BUTTON_SPACE]); [selected]: the room open beside the list, marked.
 */
@Composable
fun RoomListScreen(
    core: AppCore,
    entry: AccountEntry,
    timed: TimedSnapshot,
    listState: LazyListState,
    padding: PaddingValues,
    newButton: Boolean,
    selected: String?,
) {
    val bottom = if (newButton) NEW_BUTTON_SPACE else 0.dp
    val view by entry.view.collectAsStateWithLifecycle()
    val search by entry.search.collectAsStateWithLifecycle()
    // From the moment the search opens, so that its first text counts as a change.
    val outcome = remember(entry, search == null) { OutcomeWatch(search?.filter.orEmpty().trim(), null) }
    if (search?.filter.isNullOrBlank()) OutcomeSayBy(outcome, "", null, null)
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        ConnectionStrip(core, entry, timed)
        EncryptionBannerLine(core, entry, timed)
        val filter = search?.filter ?: ""
        HeldList(view, filter, listState) { content ->
            when {
                // The search's own rows, then the people and rooms the server adds.
                filter.isNotBlank() -> SearchRooms(core, entry, content, filter, outcome, listState, bottom, selected)
                else -> when (content) {
                ListContent.Searching -> LoadingBar(Modifier.fillMaxWidth())
                ListContent.Loading -> Centered { Progress(str(R.string.app_loading_rooms)) }
                ListContent.NoRooms -> Centered { Quiet(str(R.string.sidebar_no_rooms)) }
                ListContent.NothingFound -> Centered { Quiet(str(R.string.sidebar_no_results)) }
                is ListContent.Rooms -> Rooms(core, entry, content.view, listState, bottom, selected)
                }
            }
        }
    }
}

/**
 * Holds the list still while a finger is on it or it scrolls ([ListHold]); a list that was at
 * its top stays at its top when rows are added above (Compose keeps the first visible row
 * otherwise, which would hide a room that moved to the top); when the first visible room itself
 * moves away, the line after it takes its place ([ScrollAnchor]) instead of the list following
 * the room.
 */
@Composable
private fun HeldList(
    view: RoomListView,
    filter: String,
    listState: LazyListState,
    content: @Composable (ListContent) -> Unit,
) {
    val hold = remember { ListHold(view) }
    var shown by remember { mutableStateOf(hold.shown) }
    var touching by remember { mutableStateOf(false) }
    val busy = touching || listState.isScrollInProgress
    fun swap() {
        val atTop = listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0
        val before = shown
        val after = hold.shown
        shown = after
        if (atTop) {
            listState.requestScrollToItem(0)
        } else if (before.filter == after.filter) {
            val oldKeys = before.items.map { it.key }
            val newKeys = after.items.map { it.key }
            val first = listState.firstVisibleItemIndex
            ScrollAnchor.replacement(oldKeys, newKeys, first)?.let { key ->
                val sizes = listState.layoutInfo.visibleItemsInfo.associate { (it.key as? String ?: "") to it.size }
                val place = ScrollAnchor.placement(oldKeys, newKeys, first, listState.firstVisibleItemScrollOffset, sizes, key)
                if (place != null) {
                    listState.requestScrollToItem(place.index, place.offset)
                } else {
                    listState.requestScrollToItem(newKeys.indexOf(key))
                }
            }
        }
    }
    LaunchedEffect(view) { if (hold.offer(view)) swap() }
    LaunchedEffect(busy) { if (hold.hold(busy)) swap() }
    Box(
        modifier = Modifier
            .fillMaxSize()
            .pointerInput(Unit) {
                awaitEachGesture {
                    try {
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        touching = true
                        do {
                            val event = awaitPointerEvent(PointerEventPass.Initial)
                        } while (event.changes.any { it.pressed })
                    } catch (e: CancellationException) {
                        touching = false
                        throw e
                    }
                    touching = false
                }
            },
    ) {
        content(ListRules.content(shown, filter))
    }
}

@Composable
private fun Rooms(core: AppCore, entry: AccountEntry, view: RoomListView, listState: LazyListState, bottom: Dp, selected: String?) {
    val (roomTime, now) = rememberRoomTime()
    val back = backRow(entry.serverId, listState) { key -> (view.items.firstOrNull { it.key == key } as? RoomItem.Room)?.row?.rid }
    BoundedRows(Widths.List) { side ->
        LazyColumn(
            state = listState,
            contentPadding = PaddingValues(start = side, end = side, bottom = bottom),
            // Read after what stands around the list, "New" too: its rows load without end.
            modifier = Modifier.fillMaxSize().semantics { traversalIndex = 1f },
        ) {
            items(view.items, key = { it.key }, contentType = { if (it is RoomItem.Header) 0 else 1 }) { item ->
                when (item) {
                    is RoomItem.Header -> SectionHeader(item) { core.toggleSection(entry.serverId, item.sectionId) }
                    is RoomItem.Room -> RoomLine(core, entry.serverId, item, roomTime, now, selected = item.row.rid == selected, back = back.takeIf { it.value == item.key })
                }
            }
        }
    }
}

/**
 * The list while the search has text: the account's own rows for it ([content]), then the
 * people and rooms of `Account.find` for the same text ([SearchLines]).
 */
@Composable
private fun SearchRooms(
    core: AppCore,
    entry: AccountEntry,
    content: ListContent,
    filter: String,
    outcome: OutcomeWatch,
    listState: LazyListState,
    bottom: Dp,
    selected: String?,
) {
    val (roomTime, now) = rememberRoomTime()
    val find by entry.find.state.collectAsStateWithLifecycle()
    val latest by entry.view.collectAsStateWithLifecycle()
    val shown = (content as? ListContent.Rooms)?.view ?: latest
    // The list's rows and its direct rooms' partners, whose people the sections leave out.
    val lines = remember(content, find, filter, shown) {
        SearchLines.of(content, find, filter, partner = shown::directWith) { shown.row(it) != null }
    }
    OutcomeSayBy(outcome, filter.trim(), null, SearchLines.outcome(lines))
    // "Retry" goes while the server is asked again: the focus and a screen reader to the field, not to Back, which closes the search.
    val field = LocalBarField.current
    val retryButton = Modifier.goesAtOnce(FindRules.retry(lines), reader = { field?.stop?.takeAtOnce(it) }) { field?.focus?.requestFocus() }
    val back = backRow(entry.serverId, listState) { key ->
        ((lines.firstOrNull { it.key == key } as? SearchItem.Own)?.item as? RoomItem.Room)?.row?.rid
    }
    BoundedRows(Widths.List) { side ->
        LazyColumn(
            state = listState,
            contentPadding = PaddingValues(start = side, end = side, bottom = bottom),
            modifier = Modifier.fillMaxSize(),
        ) {
            items(lines, key = { it.key }, contentType = { it::class.simpleName }) { line ->
                when (line) {
                    is SearchItem.Own -> when (val item = line.item) {
                        is RoomItem.Header -> SectionHeader(item) { core.toggleSection(entry.serverId, item.sectionId) }
                        is RoomItem.Room -> RoomLine(core, entry.serverId, item, roomTime, now, selected = item.row.rid == selected, back = back.takeIf { it.value == line.key })
                    }
                    SearchItem.Waiting -> LoadingBar(Modifier.fillMaxWidth())
                    is SearchItem.Title -> FoundTitle(tr(line.text))
                    is SearchItem.Found -> FoundRow(core, entry.serverId, line.line)
                    SearchItem.Asking -> FindAsking()
                    is SearchItem.Partial -> FindPartial(line.canRetry, retryButton) { entry.find.retry() }
                    SearchItem.Nothing -> FindNothing()
                    is SearchItem.Missing -> Unit
                    is SearchItem.Messages -> SearchMessagesRow(core, entry.serverId, line.text)
                }
            }
        }
    }
}

/**
 * The key of the row the keyboard's focus goes to when the list comes back from a room
 * ([LastRoom]): once, only in the keyboard's input mode, and only a row that is on screen.
 * [rid]: the room of the row with a key.
 */
@Composable
private fun backRow(serverId: String, listState: LazyListState, rid: (String) -> String?): MutableState<String?> {
    val lastRoom = LocalLastRoom.current
    val input = LocalInputModeManager.current
    val ridOf by rememberUpdatedState(rid)
    val key = remember { mutableStateOf<String?>(null) }
    LaunchedEffect(serverId) {
        val room = lastRoom.take(serverId)
        if (room == null || input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        // The list's state outlives its screen: after a frame its layout is of this one.
        withFrameNanos {}
        key.value = listState.layoutInfo.visibleItemsInfo.firstNotNullOfOrNull { item -> (item.key as? String)?.takeIf { ridOf(it) == room } }
    }
    return key
}

/** The room list's clock and formats: the time of each row's last activity. */
@Composable
private fun rememberRoomTime(): Pair<RoomTime, Long> {
    val config = LocalConfiguration.current
    // Wall-clock "now" for the times; ticks so that "today" turns into "Yesterday" at midnight.
    val now = rememberNow(System::currentTimeMillis, enabled = true, periodMs = 60_000)
    // The app's clock (it follows the device's switch as it changes); the time zone is no
    // configuration change: read again on each tick, so a change shows within a minute.
    val is24 = LocalIs24.current
    val zone = remember(now) { ZoneId.systemDefault() }
    val roomTime = remember(config, is24, zone) {
        val locale = ConfigurationCompat.getLocales(config)[0] ?: java.util.Locale.getDefault()
        val icuZone = android.icu.util.TimeZone.getTimeZone(zone.id)
        RoomTime(zone, is24) { skeleton ->
            val format = android.icu.text.DateFormat.getInstanceForSkeleton(skeleton, locale).apply { timeZone = icuZone }
            return@RoomTime { ms: Long -> format.format(java.util.Date(ms)) }
        }
    }
    return roomTime to now
}

@Composable
private fun SectionHeader(header: RoomItem.Header, onToggle: () -> Unit) {
    val emphasis = header.mark != null
    val label = str(if (header.folded) R.string.sidebar_menu_expand else R.string.sidebar_menu_collapse)
    val state = str(if (header.folded) R.string.mobile_rooms_collapsed else R.string.mobile_rooms_expanded)
    val kind = header.mark?.let { RowRules.badgeKindText(it.tone) }?.let { tr(it) }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClickLabel = label, onClick = onToggle)
            .semantics {
                heading()
                stateDescription = state
            }
            .padding(start = 12.dp, end = 16.dp)
            .heightIn(min = 48.dp),
    ) {
        Icon(
            if (header.folded) AppIcons.Folded else AppIcons.Expanded,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(20.dp),
        )
        Spacer(Modifier.width(8.dp))
        Text(
            LocalTexts.current.resolve(header.title),
            style = MaterialTheme.typography.titleSmall,
            fontWeight = if (emphasis) FontWeight.Bold else FontWeight.Medium,
            color = if (emphasis) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        when (val mark = header.mark) {
            is FoldMark.Count -> {
                val description = tr(text("sidebar.unread_collapsed", "count" to mark.count.toString()))
                Pill(mark.count.toString(), mark.tone, Modifier.markWords(description, kind))
            }
            is FoldMark.Dot -> {
                val description = tr(text("sidebar.unread_collapsed", "count" to mark.rooms.toString()))
                Dot(mark.tone, Modifier.markWords(description, kind))
            }
            null -> Unit
        }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun RoomLine(core: AppCore, serverId: String, item: RoomItem.Room, roomTime: RoomTime, now: Long, selected: Boolean, back: MutableState<String?>?) {
    val row = item.row
    val look = item.look
    val colors = MaterialTheme.colorScheme
    // The desktop's Rocket.Chat look: highlighted rows bright, the others secondary.
    val bright = if (look.bold) colors.onSurface else colors.onSurfaceVariant
    // Small icons grow with the font size, as the text next to them does.
    val iconSize = with(LocalDensity.current) { 14.sp.toDp() }
    val unread = RowRules.unreadText(look)?.let { tr(it) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(back != null) {
        if (back == null) return@LaunchedEffect
        // Once: not again when the row scrolls out and back in.
        focus.requestFocus()
        back.value = null
    }
    val scale = LocalDensity.current.fontScale
    val timeBelow = LargeFont.timeBelow(scale)
    val time = row.lastActivityMs?.let { tr(roomTime.format(it, now)) }
    // Beside another screen (two panes) the list asks it first ([ListGate]).
    val gate = LocalListGate.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            // The room open beside the list: Material's selected row.
            .then(if (selected) Modifier.background(colors.secondaryContainer, MaterialTheme.shapes.large) else Modifier)
            .semantics(mergeDescendants = true) {
                unread?.let { stateDescription = it }
                if (selected) this.selected = true
            }
            .focusRequester(focus)
            // A long press: the room's actions (favourite, hide, leave) in a sheet.
            .combinedClickable(
                role = Role.Button,
                onClickLabel = str(R.string.sidebar_thread_open_room),
                onLongClickLabel = str(R.string.mobile_details_actions),
                onLongClick = { core.openRoomSheet(serverId, row) },
                onClick = { gate.openRoom(row.rid) { core.openRoom(serverId, row) } },
            )
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Avatar(
            serverId,
            row.avatarUrl,
            row.name,
            look.kind,
            44.dp,
            core.clock,
            presence = look.presence,
            presenceLabel = look.presence?.let { tr(RowRules.presenceText(it)) },
        )
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.weight(1f)) {
                    Icon(
                        AppIcons.kind(look.kind),
                        contentDescription = tr(RowRules.kindText(look.kind)),
                        tint = bright,
                        modifier = Modifier.size(iconSize),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text(
                        row.name,
                        style = MaterialTheme.typography.bodyLarge,
                        fontWeight = if (look.bold) FontWeight.Bold else FontWeight.Normal,
                        color = bright,
                        maxLines = LargeFont.titleLines(scale),
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    for (mark in look.marks) {
                        Spacer(Modifier.width(4.dp))
                        Icon(
                            AppIcons.mark(mark),
                            contentDescription = tr(RowRules.markText(mark)),
                            tint = colors.onSurfaceVariant,
                            modifier = Modifier.size(iconSize),
                        )
                    }
                }
                if (!timeBelow) time?.let { RowTime(it) }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.preview?.let { tr(it.text) } ?: "",
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = if (look.bold) FontWeight.Medium else FontWeight.Normal,
                    color = bright,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (timeBelow) time?.let { RowTime(it) }
                look.badge?.let { badge ->
                    val description = tr(RowRules.badgeText(badge))
                    val kind = RowRules.badgeKindText(badge)?.let { tr(it) }
                    Pill(
                        badge.count.toString(),
                        badge.tone,
                        Modifier.padding(start = 8.dp).markWords(description, kind),
                    )
                }
                look.dot?.let { Dot(it, Modifier.padding(start = 8.dp)) }
            }
        }
    }
}

/** When the room was last active: beside its name, at a large font beside its preview. */
@Composable
private fun RowTime(time: String) {
    Text(
        time,
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        modifier = Modifier.padding(start = 8.dp),
    )
}

/** What a badge or a dot says in place of its number: how much is unread, and what its colour means. */
private fun Modifier.markWords(description: String, kind: String?): Modifier = clearAndSetSemantics {
    contentDescription = description
    kind?.let { stateDescription = it }
}

/** The colours of a badge ([BadgePalette]: the desktop's fixed sidebar palette, not the theme's roles). */
@Composable
fun toneColors(tone: BadgeTone): Pair<Color, Color> {
    val dark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val c = BadgePalette.of(tone, dark)
    return Color(c.background) to Color(c.content)
}

@Composable
private fun Pill(label: String, tone: BadgeTone, modifier: Modifier = Modifier) {
    val (bg, fg) = toneColors(tone)
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .defaultMinSize(minWidth = 20.dp, minHeight = 20.dp)
            .clip(CircleShape)
            .background(bg)
            .padding(horizontal = 6.dp),
    ) {
        Text(label, color = fg, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold, maxLines = 1)
    }
}

@Composable
private fun Dot(tone: BadgeTone, modifier: Modifier = Modifier) {
    Box(modifier.size(10.dp).clip(CircleShape).background(toneColors(tone).first))
}

@Composable
private fun Centered(content: @Composable () -> Unit) {
    Box(modifier = Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) { content() }
}

@Composable
private fun Quiet(text: String) {
    Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
}

/** The room list's room at its end for the "+" button (56 dp and its 16 dp margin, and a gap), so that the last row's time and badge scroll clear of it. */
private val NEW_BUTTON_SPACE = 88.dp
