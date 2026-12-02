package io.github.sokolcloud.rustket.ui

import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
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
import io.github.sokolcloud.rustket.app.FoldMark
import io.github.sokolcloud.rustket.app.ListContent
import io.github.sokolcloud.rustket.app.ListHold
import io.github.sokolcloud.rustket.app.ListRules
import io.github.sokolcloud.rustket.app.LoadTracker
import io.github.sokolcloud.rustket.app.RoomItem
import io.github.sokolcloud.rustket.app.RoomListView
import io.github.sokolcloud.rustket.app.RoomTime
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.ScrollAnchor
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.SyncStatus
import java.time.ZoneId
import kotlinx.coroutines.CancellationException

/** The room list of a signed-in (or suspended) account, with the strip and the search's states. */
@Composable
fun RoomListScreen(core: AppCore, entry: AccountEntry, timed: TimedSnapshot, listState: LazyListState, padding: PaddingValues) {
    val view by entry.view.collectAsStateWithLifecycle()
    val search by entry.search.collectAsStateWithLifecycle()
    val load by entry.load.collectAsStateWithLifecycle()
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        Strip(core, entry, timed)
        HeldList(view, search?.filter ?: "", load, listState) { content ->
            when (content) {
                ListContent.Searching -> LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                ListContent.Loading -> Centered { Progress(str(R.string.app_loading_rooms)) }
                ListContent.NoRooms -> Centered { Quiet(str(R.string.sidebar_no_rooms)) }
                ListContent.NothingFound -> Centered { Quiet(str(R.string.sidebar_no_results)) }
                is ListContent.Rooms -> Rooms(core, entry, content.view, listState)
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
    load: LoadTracker,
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
        content(ListRules.content(shown, filter, load.loadedFor(shown)))
    }
}

@Composable
private fun Rooms(core: AppCore, entry: AccountEntry, view: RoomListView, listState: LazyListState) {
    val config = LocalConfiguration.current
    val context = LocalContext.current
    // Wall-clock "now" for the times; ticks so that "today" turns into "Yesterday" at midnight.
    val now = rememberNow(System::currentTimeMillis, enabled = true, periodMs = 60_000)
    // The 12/24-hour setting and the time zone are no configuration change: read again on each
    // tick, so a change shows within a minute.
    val is24 = remember(now) { DateFormat.is24HourFormat(context) }
    val zone = remember(now) { ZoneId.systemDefault() }
    val roomTime = remember(config, is24, zone) {
        val locale = ConfigurationCompat.getLocales(config)[0] ?: java.util.Locale.getDefault()
        val icuZone = android.icu.util.TimeZone.getTimeZone(zone.id)
        RoomTime(zone, is24) { skeleton ->
            val format = android.icu.text.DateFormat.getInstanceForSkeleton(skeleton, locale).apply { timeZone = icuZone }
            return@RoomTime { ms: Long -> format.format(java.util.Date(ms)) }
        }
    }
    LazyColumn(state = listState, modifier = Modifier.fillMaxSize()) {
        items(view.items, key = { it.key }, contentType = { if (it is RoomItem.Header) 0 else 1 }) { item ->
            when (item) {
                is RoomItem.Header -> SectionHeader(item) { core.toggleSection(entry.serverId, item.sectionId) }
                is RoomItem.Room -> RoomLine(core, entry.serverId, item, roomTime, now)
            }
        }
    }
}

@Composable
private fun SectionHeader(header: RoomItem.Header, onToggle: () -> Unit) {
    val emphasis = header.mark != null
    val label = str(if (header.folded) R.string.sidebar_menu_expand else R.string.sidebar_menu_collapse)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClickLabel = label, onClick = onToggle)
            .semantics { heading() }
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
                Pill(mark.count.toString(), mark.tone, Modifier.semantics { contentDescription = description })
            }
            is FoldMark.Dot -> {
                val description = tr(text("sidebar.unread_collapsed", "count" to mark.rooms.toString()))
                Dot(mark.tone, Modifier.semantics { contentDescription = description })
            }
            null -> Unit
        }
    }
}

@Composable
private fun RoomLine(core: AppCore, serverId: String, item: RoomItem.Room, roomTime: RoomTime, now: Long) {
    val row = item.row
    val look = item.look
    val colors = MaterialTheme.colorScheme
    // The desktop's Rocket.Chat look: highlighted rows bright, the others secondary.
    val bright = if (look.bold) colors.onSurface else colors.onSurfaceVariant
    // Small icons grow with the font size, as the text next to them does.
    val iconSize = with(LocalDensity.current) { 14.sp.toDp() }
    val unread = RowRules.unreadText(look)?.let { tr(it) }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { unread?.let { stateDescription = it } }
            .clickable { core.openRoom(serverId, row) }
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
                        maxLines = 1,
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
                row.lastActivityMs?.let {
                    Text(
                        tr(roomTime.format(it, now)),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.onSurfaceVariant,
                        maxLines = 1,
                        modifier = Modifier.padding(start = 8.dp),
                    )
                }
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
                look.badge?.let { badge ->
                    val description = tr(RowRules.badgeText(badge))
                    val kind = RowRules.badgeKindText(badge)?.let { tr(it) }
                    Pill(
                        badge.count.toString(),
                        badge.tone,
                        Modifier.padding(start = 8.dp).clearAndSetSemantics {
                            contentDescription = description
                            kind?.let { stateDescription = it }
                        },
                    )
                }
                look.dot?.let { Dot(it, Modifier.padding(start = 8.dp)) }
            }
        }
    }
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

/**
 * Above the list while the session is not online (or a sync waits to retry): what the account
 * screen says, with the countdown and "Retry now".
 */
@Composable
private fun Strip(core: AppCore, entry: AccountEntry, timed: TimedSnapshot) {
    val snapshot = timed.snapshot
    val delayMs = ListRules.stripDelayMs(snapshot)
    // Since when the session has not been online, without a break.
    val offline = ListRules.strip(snapshot, 0).isNotEmpty()
    val since = remember(offline) { core.clock() }
    val counting = snapshot.connection is Connection.Reconnecting || snapshot.sync is SyncStatus.Retrying
    val waiting = offline && delayMs > 0
    val now = rememberNow(core.clock, enabled = counting || waiting, periodMs = if (waiting && !counting) 250 else 1_000)
    val lines = ListRules.strip(snapshot, (now - timed.receivedAtMs).coerceAtLeast(0))
    // The delay is measured on the clock read now: `now` is refreshed only while it ticks, and a
    // state without a delay must not wait for a tick that never comes.
    if (lines.isEmpty() || delayMs > 0 && core.clock() - since < delayMs) return
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            for (line in lines) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(tr(line.text), style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        line.detail?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall) }
                    }
                    if (line.retry) {
                        TextButton(onClick = { core.reconnect(entry.serverId) }) { Text(str(R.string.connection_retry)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun Centered(content: @Composable () -> Unit) {
    Box(modifier = Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) { content() }
}

@Composable
private fun Quiet(text: String) {
    Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
}
