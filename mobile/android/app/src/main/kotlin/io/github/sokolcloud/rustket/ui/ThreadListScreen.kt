package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Bell
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.ListFooter
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ThreadListRules
import io.github.sokolcloud.rustket.app.ThreadListSession
import io.github.sokolcloud.rustket.app.ThreadListState
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListRow

/**
 * The room's Threads button in its top bar, while threads are on there, with the room list's
 * indicator of its unread threads; a tap opens the thread list (on "Unread" while some are).
 */
@Composable
fun ThreadsAction(core: AppCore, screen: Screen.Room) {
    val session by core.session.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.key == OpenRoom(screen.serverId, screen.rid) && it.thread == null } ?: return
    val header = s.timeline.collectAsStateWithLifecycle().value?.header
    val button = ThreadListRules.button(header) ?: return
    val name = str(R.string.room_header_threads)
    val unread = button.badge?.let { b ->
        listOfNotNull(tr(RowRules.badgeText(b)), RowRules.badgeKindText(b)?.let { tr(it) }).joinToString(", ")
    } ?: button.dot?.let { tr(text("mobile.room_mark.unread")) }
    IconButton(
        onClick = { core.openThreadList(s.key, ThreadListRules.startQuery(button)) },
        modifier = Modifier.semantics {
            contentDescription = name
            unread?.let { stateDescription = it }
        },
    ) {
        BadgedBox(
            badge = {
                val badge = button.badge
                val dot = button.dot
                if (badge != null) {
                    val (bg, fg) = toneColors(badge.tone)
                    Badge(containerColor = bg, contentColor = fg) { Text(badge.count.toString()) }
                } else if (dot != null) {
                    Badge(containerColor = toneColors(dot).first)
                }
            },
        ) {
            Icon(AppIcons.Thread, contentDescription = null)
        }
    }
}

/** The thread list's top bar title: "Threads" and the room's name. */
@Composable
fun ThreadListTitle(state: RoomScreenState?) {
    val name = (state as? RoomScreenState.Shown)?.row?.name
    Column {
        Text(str(R.string.room_header_threads), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })
        if (name != null) {
            Text(
                name,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The room's thread list ([AppCore.threadListSession]) over its room. */
@Composable
fun ThreadListScreen(core: AppCore, entry: AccountEntry, screen: Screen.ThreadList, state: RoomScreenState, padding: PaddingValues) {
    when (state) {
        is RoomScreenState.Shown -> {
            val session by core.threadListSession.collectAsStateWithLifecycle()
            val s = session?.takeIf { it.key == screen.key }
            if (s == null) {
                ScreenColumn(padding) { Progress(str(R.string.room_timeline_loading)) }
            } else {
                ThreadList(core, entry.serverId, screen, s, padding)
            }
        }
        RoomScreenState.Waiting -> ScreenColumn(padding) { Progress(str(R.string.app_loading_rooms)) }
        // The room left or deleted meanwhile: the list closes (its room's screen then leaves too).
        RoomScreenState.Gone -> LaunchedEffect(screen) { core.back(screen) }
    }
}

@Composable
private fun ThreadList(core: AppCore, serverId: String, screen: Screen.ThreadList, session: ThreadListSession, padding: PaddingValues) {
    val state by session.state.collectAsStateWithLifecycle()
    val busy by session.following.collectAsStateWithLifecycle()
    OutcomeSay(session, state.listed.filter to state.listed.text.trim(), state.generation, ThreadListRules.outcome(state))
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        Column(Modifier.boundedTo(Widths.List)) {
            Pills(state.query.filter, session::setFilter)
            val why = state.block
            if (why == null) {
                SearchField(session)
            } else {
                // A large font scrolls the sentence: the threads keep their place under it.
                SearchOffNote(core, OpenRoom(screen.serverId, screen.rid), why, files = false, Modifier.atMostOfHeight(NOTE_SHARE).verticalScroll(rememberScrollState()))
            }
        }
        HorizontalDivider(Modifier.boundedTo(Widths.List))
        val generation = state.generation
        // A new list starts at its top; the same list (a thread over it, a rotation) where it was.
        val listState = remember(session, generation) {
            val at = session.scrollFor(generation)
            LazyListState(at.index, at.offset)
        }
        DisposableEffect(listState) {
            onDispose { session.keepScroll(generation, listState.firstVisibleItemIndex, listState.firstVisibleItemScrollOffset) }
        }
        val rows = ThreadListRules.showsRows(state)
        val endInView by remember(listState) {
            derivedStateOf {
                val info = listState.layoutInfo
                ThreadListRules.endInView(info.visibleItemsInfo.lastOrNull()?.index, info.totalItemsCount)
            }
        }
        // The lone footer is the end of a list without rows.
        val atEnd = !rows || endInView
        LaunchedEffect(atEnd, state) {
            if (ThreadListRules.wantsMore(state, atEnd)) session.loadMore()
        }
        val formats = rememberRoomFormats()
        val footer = ThreadListRules.footer(state)
        if (!rows) {
            // In the list's place until it has rows: a list composed with only its footer would
            // keep the footer in view when the first page comes in front of it.
            Box(
                contentAlignment = Alignment.TopCenter,
                modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
            ) { Box(Modifier.boundedTo(Widths.List)) { Footer(footer, state, session) } }
        } else {
            BoundedRows(Widths.List, Modifier.weight(1f).fillMaxWidth()) { side ->
                LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
                    items(state.list?.rows.orEmpty(), key = { it.id }) { row ->
                        ThreadRow(
                            serverId,
                            row,
                            ThreadListRules.bell(row, busy),
                            formats,
                            core.clock,
                            onOpen = { core.openThreadFromList(screen.key, row.id) },
                            onFollow = { on -> session.follow(row.id, on) },
                        )
                    }
                    // An Int key: never one of the rows' ids.
                    item(key = 0) { Footer(footer, state, session) }
                }
            }
        }
    }
}

/** How much of the height left for it and the threads the sentence in the search field's place takes at most. */
private const val NOTE_SHARE = 0.4f

/** At most [share] of the height there is. */
private fun Modifier.atMostOfHeight(share: Float) = layout { measurable, constraints ->
    val most = if (constraints.hasBoundedHeight) (constraints.maxHeight * share).toInt() else constraints.maxHeight
    val placed = measurable.measure(constraints.copy(minHeight = 0, maxHeight = most))
    layout(placed.width, placed.height) { placed.place(0, 0) }
}

/** "All", "Following", "Unread": one is selected; a tap on another is a new list. */
@Composable
private fun Pills(selected: ThreadFilter, onSelect: (ThreadFilter) -> Unit) {
    // They wrap: a long label (a large font, Russian) never runs off the screen.
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        itemVerticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
    ) {
        for (filter in ThreadFilter.entries) {
            FilterChip(
                selected = filter == selected,
                onClick = { onSelect(filter) },
                label = { Text(tr(ThreadListRules.filterLabel(filter)), maxLines = 1) },
                leadingIcon = chosenCheck(filter == selected),
            )
        }
    }
}

/** "Search threads": typing is a new list once it pauses; the clear button empties it at once. */
@Composable
private fun SearchField(session: ThreadListSession) {
    // The field's own state, so that typing never waits for a flow; the session gets each change.
    var value by remember(session) {
        val typed = session.state.value.query.text
        mutableStateOf(TextFieldValue(typed, TextRange(typed.length)))
    }
    val focus = remember { FocusRequester() }
    OutlinedTextField(
        value = value,
        onValueChange = { v ->
            // The facade takes at most this much; a longer paste is cut.
            val max = ThreadListRules.MAX_TEXT
            val next = if (v.text.length <= max) v else TextFieldValue(v.text.take(max), TextRange(minOf(v.selection.end, max)))
            value = next
            session.type(next.text)
        },
        placeholder = { Text(str(R.string.room_panel_search_threads), maxLines = 1) },
        leadingIcon = { Icon(AppIcons.Search, contentDescription = null) },
        trailingIcon = if (value.text.isEmpty()) {
            null
        } else {
            {
                IconButton(
                    onClick = {
                        value = TextFieldValue("")
                        session.type("")
                        focus.requestFocus()
                    },
                ) { Icon(AppIcons.Close, contentDescription = str(R.string.search_clear)) }
            }
        },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .focusRequester(focus)
            .fieldHint(value.text, str(R.string.room_panel_search_threads)),
    )
}

/** After the rows: a progress row, a failed page or open with "Retry", or "No threads". */
@Composable
private fun Footer(footer: ListFooter, state: ThreadListState, session: ThreadListSession) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    when (footer) {
        ListFooter.NONE -> Unit
        ListFooter.LOADING -> Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(16.dp),
        ) { Progress(str(R.string.room_timeline_loading)) }
        ListFooter.EMPTY -> Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier.fillMaxWidth().padding(24.dp),
        ) { Text(str(R.string.room_panel_no_threads), color = quiet, style = MaterialTheme.typography.bodyLarge) }
        ListFooter.ERROR -> FailedLine(
            tr(ThreadListRules.failed()),
            state.list?.error?.let { tr(ErrorText.room(it)) },
            onRetry = session::loadMore,
        )
        ListFooter.FAILED -> FailedLine(tr(ThreadListRules.failed()), state.failed?.let { tr(it) }, onRetry = session::retryOpen)
    }
}

@Composable
private fun FailedLine(sentence: String, detail: String?, onRetry: () -> Unit) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxWidth().padding(16.dp),
    ) {
        ErrorLine(sentence)
        if (detail != null) {
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        TextButton(onClick = onRetry) { Text(str(R.string.room_panel_retry)) }
    }
}

/**
 * One thread: its author, the parent's time and two lines of its text; the followers, the
 * replies and the last reply under it; the bell and the unread mark at its end. A tap opens it.
 */
@Composable
private fun ThreadRow(
    serverId: String,
    row: ThreadListRow,
    bell: Bell,
    formats: RoomFormats,
    clock: () -> Long,
    onOpen: () -> Unit,
    onFollow: (Boolean) -> Unit,
) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val primary = MaterialTheme.colorScheme.primary
    fun time(ms: Long) = ThreadRules.lastReplyTime(ms, formats.today, formats.zone, formats.time, formats.stamp)
    Row(
        verticalAlignment = Alignment.Top,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onOpen)
            .padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
    ) {
        Avatar(serverId, row.author.avatarUrl, row.author.name, KindIcon.DIRECT, 36.dp, clock)
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.author.name,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Spacer(Modifier.width(8.dp))
                Text(time(row.tsMs), style = MaterialTheme.typography.labelSmall, color = quiet, maxLines = 1)
            }
            Text(
                tr(row.preview.text),
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                val followers = ThreadListRules.followers(row)
                if (followers.count != null) {
                    val description = tr(followers.count)
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.clearAndSetSemantics { contentDescription = description },
                    ) {
                        for (p in followers.faces) {
                            Avatar(serverId, p.avatarUrl, "", KindIcon.DIRECT, FACE, clock)
                            Spacer(Modifier.width(2.dp))
                        }
                        val more = followers.more ?: if (followers.faces.isEmpty()) description else null
                        more?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = quiet, maxLines = 1) }
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(AppIcons.Thread, contentDescription = null, tint = primary, modifier = Modifier.size(14.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(tr(ThreadListRules.replies(row.replies)), style = MaterialTheme.typography.labelMedium, color = primary, maxLines = 1)
                }
                row.unsent?.let { UnsentReply(it) }
                row.lastReplyMs?.let { ms ->
                    Text(
                        tr(ThreadListRules.lastReply(time(ms))),
                        style = MaterialTheme.typography.labelSmall,
                        color = quiet,
                        maxLines = nameLines(),
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            BellButton(bell, onFollow)
            row.unread?.let { ThreadMarkDot(it) }
        }
    }
}

private val FACE = 18.dp
