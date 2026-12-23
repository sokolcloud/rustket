package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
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
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AllItem
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SearchAll
import io.github.sokolcloud.rustket.app.SearchAllBody
import io.github.sokolcloud.rustket.app.SearchAllLines
import io.github.sokolcloud.rustket.app.SearchAllPlace
import io.github.sokolcloud.rustket.app.SearchAllPlaces
import io.github.sokolcloud.rustket.app.SearchAllRules
import io.github.sokolcloud.rustket.app.SearchAllState
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.StatusAction
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.app.text

// The search of every room's messages, over the room list.

/** The room list search's row "Search messages" with the text (after the own rows); a tap opens the search of every room with it. */
@Composable
internal fun SearchMessagesRow(core: AppCore, serverId: String, text: String) {
    // In the room list: beside another screen it asks that screen first ([ListGate]).
    val gate = LocalListGate.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .clickable(role = Role.Button) { gate.open { core.openSearchAll(serverId, text) } }
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Icon(AppIcons.Search, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(24.dp))
        Spacer(Modifier.width(22.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(str(R.string.search_hint_title), style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                text,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The search's top bar: Back leaves it, the field (focused when the screen opens without a text) and its clear button. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SearchAllBar(core: AppCore, screen: Screen.SearchAll) {
    val model by core.searchAll.collectAsStateWithLifecycle()
    val m = model?.takeIf { it.serverId == screen.serverId }
    TopAppBar(
        navigationIcon = { BackButton { core.back(screen) } },
        title = { if (m != null) SearchAllField(m) },
    )
}

@Composable
private fun SearchAllField(m: SearchAll) {
    // The field's own state, so that typing never waits for a flow; the model gets each change.
    var value by remember(m) {
        val typed = m.state.value.text
        mutableStateOf(TextFieldValue(typed, TextRange(typed.length)))
    }
    val focus = remember { FocusRequester() }
    // The keyboard comes up when the screen opens empty, not again after a rotation or a room.
    LaunchedEffect(m) { if (m.takeFocus()) focus.requestFocus() }
    TextField(
        value = value,
        onValueChange = { v ->
            // The facade takes at most this much; a longer paste is cut.
            val cut = TextLimits.cut(v.text, SearchAllRules.MAX_TEXT)
            value = if (cut == v.text) v else TextFieldValue(cut, TextRange(minOf(v.selection.end, cut.length)))
            m.type(cut)
        },
        placeholder = { Text(str(R.string.search_placeholder), maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingIcon = if (value.text.isEmpty()) {
            null
        } else {
            {
                IconButton(
                    onClick = {
                        value = TextFieldValue("")
                        m.type("")
                        focus.requestFocus()
                    },
                ) { Icon(AppIcons.Close, contentDescription = str(R.string.search_clear)) }
            }
        },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { m.submit() }),
        colors = TextFieldDefaults.colors(
            focusedContainerColor = Color.Transparent,
            unfocusedContainerColor = Color.Transparent,
            focusedIndicatorColor = Color.Transparent,
            unfocusedIndicatorColor = Color.Transparent,
        ),
        modifier = Modifier.fillMaxWidth().focusRequester(focus).fieldHint(value.text, str(R.string.search_placeholder)),
    )
}

/** The status line, then the hint, "Nothing found" or the groups in one lazy column. */
@Composable
fun SearchAllScreen(core: AppCore, entry: AccountEntry, screen: Screen.SearchAll, padding: PaddingValues) {
    val model by core.searchAll.collectAsStateWithLifecycle()
    val m = model?.takeIf { it.serverId == screen.serverId } ?: return
    // On display: the handle is opened the first time (and after the facade ended it); nothing is asked here.
    LaunchedEffect(m) { m.shown() }
    val state by m.state.collectAsStateWithLifecycle()
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        Column(Modifier.boundedTo(Widths.List)) { StatusBlock(m, state) }
        when (SearchAllRules.body(state)) {
            SearchAllBody.HINT -> Box(Modifier.boundedTo(Widths.List)) { Hint() }
            SearchAllBody.NOTHING -> Box(Modifier.boundedTo(Widths.List)) { NothingFound() }
            SearchAllBody.LIST -> Groups(core, entry, m, state)
            SearchAllBody.NONE -> Unit
        }
    }
}

/** The phase's sentence (announced: it changes at most every few seconds while a search runs), the counters, the progress, the action. */
@Composable
private fun StatusBlock(m: SearchAll, state: SearchAllState) {
    val status = SearchAllRules.status(state)
    if (status.searching) {
        val f = status.fraction
        if (f != null) {
            LinearProgressIndicator(progress = { f }, modifier = Modifier.fillMaxWidth())
        } else {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }
    }
    if (status.lines.isEmpty() && status.action == StatusAction.NONE) return
    Column(
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 4.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        val spoken = status.spoken?.let { tr(it) }
        // Not a live line: one that changes soon after it was said stays silent, and another line in its place takes the reader's.
        val said = spoken ?: status.lines.firstOrNull()?.let { tr(it) }
        val say = rememberSay()
        LaunchedEffect(said) { said?.let(say) }
        status.lines.forEachIndexed { i, line ->
            val shown = tr(line)
            Text(
                shown,
                style = if (i == 0) MaterialTheme.typography.bodyMedium else MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                // The first line shows the current numbers; a screen reader is told (and reads on
                // focus) only what is announced, so that it is spoken to at most every few
                // seconds while a search runs. Its semantics carry no text of their own: a new
                // number drawn changes nothing a screen reader sees.
                modifier = if (i == 0) {
                    Modifier.clearAndSetSemantics { contentDescription = spoken ?: shown }
                } else {
                    Modifier
                },
            )
        }
        when (status.action) {
            StatusAction.NONE -> Unit
            StatusAction.RETRY -> TextButton(onClick = m::retryOpen, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.login_retry)) }
            StatusAction.SEARCH_AGAIN -> TextButton(onClick = m::searchAgain, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(str(R.string.mobile_search_all_again))
            }
        }
    }
}

@Composable
private fun Hint() {
    Column(modifier = Modifier.fillMaxWidth().padding(24.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            str(R.string.search_hint_title),
            style = MaterialTheme.typography.titleMedium,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().semantics { heading() },
        )
        Text(
            str(R.string.mobile_search_all_hint),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun NothingFound() {
    Column(modifier = Modifier.fillMaxWidth().padding(24.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            str(R.string.search_no_results),
            style = MaterialTheme.typography.bodyLarge,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
        )
        Text(
            str(R.string.search_no_results_body),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/**
 * The groups: the list is the model's ([SearchAllState.lines], built once per snapshot), keyed by
 * room and hit. The lazy list by itself keeps its first visible line by key when lines change, so
 * a group arriving above does not move what is read; the app overrides that only as
 * [SearchAllPlaces] says (another query's lines from their top, the very top kept, the header
 * of a group folded from below), through `requestScrollToItem` before the next layout. Paler while
 * newer lines are awaited ([SearchAllRules.listAlpha]).
 */
@Composable
private fun Groups(core: AppCore, entry: AccountEntry, m: SearchAll, state: SearchAllState) {
    val lines = state.lines
    // The place is kept by the model (a rotation, the return from a room): the line read first, by its key.
    val listState = remember(m) {
        val (index, offset) = SearchAllPlaces.start(m.place, lines)
        LazyListState(index, offset)
    }
    val laidOut = remember(m) { LaidOut(lines) }
    val current by rememberUpdatedState(lines)
    DisposableEffect(m, listState) {
        onDispose {
            val index = listState.firstVisibleItemIndex
            m.place = SearchAllPlace(index, listState.firstVisibleItemScrollOffset, current.items.getOrNull(index)?.key, current.serial)
        }
    }
    // Where the list stood before these lines (read without subscribing: scrolling recomposes nothing here).
    val move = remember(lines) {
        Snapshot.withoutReadObservation {
            val place = SearchAllPlace(listState.firstVisibleItemIndex, listState.firstVisibleItemScrollOffset)
            SearchAllPlaces.afterChange(laidOut.lines, lines, place, laidOut.folded)
        }
    }
    SideEffect {
        if (laidOut.lines !== lines) {
            laidOut.lines = lines
            laidOut.folded = null
            move?.let { (index, offset) -> listState.requestScrollToItem(index, offset) }
        }
    }
    val formats = rememberRoomFormats()
    val serverId = entry.serverId
    // Stale lines' "Show all" / "Show less" would do nothing: disabled (no ripple, announced as such).
    val toggles = SearchAllRules.toggles(state)
    BoundedRows(Widths.List) { side ->
    LazyColumn(
        state = listState,
        contentPadding = PaddingValues(horizontal = side),
        modifier = Modifier.fillMaxSize().alpha(SearchAllRules.listAlpha(state)),
    ) {
        items(lines.items, key = { it.key }, contentType = { it::class.simpleName }) { item ->
            when (item) {
                is AllItem.Group -> GroupHeader(core, serverId, item)
                is AllItem.Hit -> HitRow(serverId, item.hit, formats, core.clock) { core.openAllHit(serverId, item.rid, item.hit, item.roomName) }
                is AllItem.Toggle -> ActionRow(
                    if (item.expanded) str(R.string.mobile_search_all_show_less) else tr(text("mobile.search_all.show_all", "count" to item.count.toLong())),
                    room = item.roomName,
                    state = str(if (item.expanded) R.string.mobile_rooms_expanded else R.string.mobile_rooms_collapsed),
                    enabled = toggles,
                ) {
                    if (!item.expanded) {
                        m.expand(item.rid)
                    } else if (m.fold(item.rid)) {
                        laidOut.folded = item.rid
                    }
                }
                // The lines' own text (a stale line's is the older one).
                is AllItem.More -> ActionRow(str(R.string.mobile_search_all_more_in_room), room = item.roomName) {
                    core.openRoomSearch(serverId, item.rid, lines.query)
                }
                is AllItem.MoreRooms -> Text(
                    tr(text("mobile.search_all.more_rooms", "count" to item.count.toLong())),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                )
            }
        }
    }
    }
}

/** The lines the list last laid out, and the group the user just folded (until the next lines). */
private class LaidOut(var lines: SearchAllLines, var folded: String? = null)

/** A room's header: its picture, kind and name as the room list draws them; a heading; a tap opens the room at its newest hit. */
@Composable
private fun GroupHeader(core: AppCore, serverId: String, item: AllItem.Group) {
    val g = item.group
    val kind = RowRules.kind(g.kind)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { heading() }
            .clickable(role = Role.Button) {
                val newest = g.hits.firstOrNull()
                if (newest != null) core.openAllHit(serverId, g.rid, newest, g.name) else core.openAllRoom(serverId, g.rid, g.name)
            }
            .heightIn(min = 48.dp)
            .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 4.dp),
    ) {
        Avatar(serverId, g.avatarUrl, g.name, kind, 32.dp, core.clock)
        Spacer(Modifier.width(12.dp))
        Icon(
            AppIcons.kind(kind),
            contentDescription = tr(RowRules.kindText(kind)),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(14.dp),
        )
        Spacer(Modifier.width(4.dp))
        Text(
            g.name,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

/**
 * "Show all N", "Show less", "More in this room": a row of at least 48 dp ([enabled]: it takes a
 * tap), read out with its [room]'s name (the list has one of each per room) and its [state].
 */
@Composable
private fun ActionRow(label: String, room: String, state: String? = null, enabled: Boolean = true, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { if (state != null) stateDescription = state }
            .heightIn(min = 48.dp)
            .padding(start = 64.dp, end = 16.dp),
    ) {
        val spoken = SpokenRules.ofRoom(label, room)
        Text(
            label,
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.clearAndSetSemantics { contentDescription = spoken },
        )
    }
}
