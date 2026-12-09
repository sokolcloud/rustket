package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Composer
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.FollowRules
import io.github.sokolcloud.rustket.app.LaidOut
import io.github.sokolcloud.rustket.app.OnScreen
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.QuoteBars
import io.github.sokolcloud.rustket.app.QuoteDraft
import io.github.sokolcloud.rustket.app.QuoteRules
import io.github.sokolcloud.rustket.app.ReportGate
import io.github.sokolcloud.rustket.app.RoomPhase
import io.github.sokolcloud.rustket.app.RoomPresence
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ScrollTarget
import io.github.sokolcloud.rustket.app.SendText
import io.github.sokolcloud.rustket.app.TimelineItem
import io.github.sokolcloud.rustket.app.TimelineView
import io.github.sokolcloud.rustket.app.TopState
import io.github.sokolcloud.rustket.app.UnreadBar
import io.github.sokolcloud.rustket.app.VisibleRows
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.SendAvailability
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

private val TOP_KEY = TimelineItem.Top(TopState.More).key

/** The room screen: its messages, the unread bar, the typing line and the composer. */
@Composable
fun RoomScreen(
    core: AppCore,
    entry: AccountEntry,
    screen: Screen.Room,
    state: RoomScreenState,
    covered: Boolean,
    padding: PaddingValues,
) {
    when (state) {
        is RoomScreenState.Shown -> {
            val session by core.session.collectAsStateWithLifecycle()
            val s = session?.takeIf { it.key == OpenRoom(screen.serverId, screen.rid) }
            if (s == null) {
                ScreenColumn(padding) { Progress(str(R.string.room_timeline_loading)) }
            } else {
                Room(core, entry, screen, s, state.row, covered, padding)
            }
        }
        RoomScreenState.Waiting -> ScreenColumn(padding) { Progress(str(R.string.app_loading_rooms)) }
        // Left or deleted meanwhile: back to the list.
        RoomScreenState.Gone -> LaunchedEffect(screen) { core.back(screen) }
    }
}

/**
 * A thread over its room: the room screen's code over the thread's session
 * ([AppCore.threadSession]); in a loading state until its handle (and first snapshot) is in.
 */
@Composable
fun ThreadScreen(
    core: AppCore,
    entry: AccountEntry,
    screen: Screen.Thread,
    state: RoomScreenState,
    covered: Boolean,
    padding: PaddingValues,
) {
    when (state) {
        is RoomScreenState.Shown -> {
            val session by core.threadSession.collectAsStateWithLifecycle()
            val s = session?.takeIf { it.thread == screen.key }
            if (s == null) {
                ScreenColumn(padding) { Progress(str(R.string.room_timeline_loading)) }
            } else {
                Room(core, entry, screen, s, state.row, covered, padding)
            }
        }
        RoomScreenState.Waiting -> ScreenColumn(padding) { Progress(str(R.string.app_loading_rooms)) }
        // The room left or deleted meanwhile: the thread closes (its room's screen then leaves too).
        RoomScreenState.Gone -> LaunchedEffect(screen) { core.back(screen) }
    }
}

/**
 * Tells [session] whether the room is on screen ([RoomPresence]): this screen is composed (so
 * it is the one on top), the activity is resumed, its window has the focus, and no dialog of
 * the app covers it. A pause hides the room at once, before the app's move to the background
 * suspends the core; leaving the screen hides it too.
 */
@Composable
private fun Presence(session: RoomSession, covered: Boolean) {
    val owner = LocalLifecycleOwner.current
    val focused = LocalWindowInfo.current.isWindowFocused
    val presence = remember(session) { RoomPresence(session::screen, covered) }
    DisposableEffect(session, owner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> presence.resumed(true)
                Lifecycle.Event.ON_PAUSE -> presence.resumed(false)
                else -> Unit
            }
        }
        // The observer is told the events up to the current state at once (ON_RESUME when resumed).
        owner.lifecycle.addObserver(observer)
        onDispose {
            owner.lifecycle.removeObserver(observer)
            presence.gone()
        }
    }
    SideEffect {
        presence.covered(covered)
        presence.focused(focused)
    }
}

@Composable
private fun Room(
    core: AppCore,
    entry: AccountEntry,
    screen: Screen,
    session: RoomSession,
    row: RoomRow,
    covered: Boolean,
    padding: PaddingValues,
) {
    Presence(session, covered)
    val phase by session.phase.collectAsStateWithLifecycle()
    val view by session.view.collectAsStateWithLifecycle()
    val visible by session.visible.collectAsStateWithLifecycle()
    val timed by entry.timed.collectAsStateWithLifecycle()
    val me = timed.snapshot.me?.username ?: entry.info.username
    val snapshot = view.snapshot
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        view.bar(row, visible)?.let { bar ->
            UnreadBarLine(bar, onJump = session::jumpToFirstUnread, onMarkRead = session::markRead)
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when {
                phase is RoomPhase.Closed -> Unit
                // The first page still loading (also when a live message came meanwhile).
                snapshot == null || snapshot.loadingBefore && !snapshot.firstPageLoaded ->
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        Progress(str(R.string.room_timeline_loading))
                    }
                else -> Messages(core, entry.serverId, session, view, snapshot.header.canReact)
            }
        }
        Typing(snapshot?.typing?.let { tr(it) })
        if (snapshot != null) {
            ComposerArea(session.composer, session, snapshot.header.send)
        }
    }
    val composer = session.composer
    val formats = rememberRoomFormats()
    val onQuote = remember(composer, core) {
        { q: QuoteDraft -> if (!composer.addQuote(q)) core.post(SendText.quoteLimit()) }
    }
    MessageActionsLayer(core, entry.serverId, session, view, me, formats, screen, onQuote)
}

/** The typing line: a slot of its own, so that it never pushes the messages. */
@Composable
private fun Typing(text: String?) {
    Box(modifier = Modifier.fillMaxWidth().heightIn(min = 20.dp).padding(horizontal = 16.dp)) {
        if (text != null) {
            Text(
                text,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The bar of an unread room: what it is, "jump to the first unread" and "mark read", as the desktop's bar. */
@Composable
private fun UnreadBarLine(bar: UnreadBar, onJump: () -> Unit, onMarkRead: () -> Unit) {
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(start = 16.dp, end = 4.dp, top = 8.dp)) {
            Text(
                tr(bar.title),
                style = MaterialTheme.typography.labelLarge,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            FlowRow(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
                if (bar.canJump) {
                    TextButton(onClick = onJump) { Text(str(R.string.room_timeline_jump_first_unread)) }
                }
                TextButton(onClick = onMarkRead) { Text(str(R.string.room_timeline_mark_read)) }
            }
        }
    }
}

/**
 * The messages, newest at the bottom (laid out from the bottom: older rows added above and new
 * rows below never move the rows on screen). At the bottom the list follows new messages;
 * scrolled up it stays, and a button to the bottom says how many messages came below.
 */
@Composable
private fun Messages(core: AppCore, serverId: String, session: RoomSession, view: TimelineView, canReact: Boolean) {
    // The place and what the list follows are kept by the session as plain data (a rotation,
    // another screen over the room); the list's state itself lives only in this composition.
    val memory = remember(session, view.epoch) { session.listMemory(view.epoch) }
    val listState = remember(memory) {
        val (index, offset) = memory.start(view)
        LazyListState(index, offset)
    }
    val follow = memory.follow
    LaunchedEffect(memory, listState) {
        snapshotFlow {
            val index = listState.firstVisibleItemIndex
            val key = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.key as? String
            Triple(key, index, listState.firstVisibleItemScrollOffset)
        }.collect { (key, index, offset) -> memory.place(key, index, offset) }
    }
    val atBottom by remember(listState) {
        derivedStateOf { FollowRules.atBottom(listState.firstVisibleItemIndex, listState.firstVisibleItemScrollOffset) }
    }
    // Follow: decided against the view drawn before (kept across a rotation), before the new one is measured.
    val wasAtBottom = atBottom
    SideEffect {
        if (follow.next(view, wasAtBottom)) listState.requestScrollToItem(0)
        if (wasAtBottom) follow.atBottom(view)
    }
    val formats = rememberRoomFormats()
    val newBelow = follow.below(view)
    val highlight by session.highlight.collectAsStateWithLifecycle()
    val busy by session.actions.busy.collectAsStateWithLifecycle()
    val currentView by rememberUpdatedState(view)
    // A quote is tappable only when its message is a row of the view drawn: one lambda for every
    // view, which reads the view where a quote asks (only the quotes follow a new view).
    val canGoTo = remember { { id: String -> QuoteRules.target(id, currentView) != null } }

    // The rows of this list are no report about the next one (a rotation, a new timeline).
    DisposableEffect(session, listState) { onDispose { session.layoutGone() } }

    // What is on screen, reported while the list is settled or follows a finger (not in a fling
    // or a jump); the top reached asks for older messages.
    var touching by remember { mutableStateOf(false) }
    LaunchedEffect(session, listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val lines = info.visibleItemsInfo.map { LaidOut(it.key as? String ?: "", it.offset, it.size) }
            val settled = ReportGate.settled(listState.isScrollInProgress, touching)
            Triple(lines, info.viewportStartOffset to info.viewportEndOffset, settled)
        }.collect { (lines, viewport, settled) ->
            val drawn = currentView
            session.pageIfNeeded(lines.any { it.key == TOP_KEY }, drawn.snapshot)
            if (settled) session.layout(VisibleRows.of(lines, viewport.first, viewport.second) { it in drawn.pending }, drawn.epoch)
        }
    }
    // Each time the room becomes visible: what is on screen once the list drew the latest view.
    val viewing by session.viewing.collectAsStateWithLifecycle()
    LaunchedEffect(session, listState, viewing) {
        withFrameNanos {}
        withFrameNanos {}
        if (ReportGate.settled(listState.isScrollInProgress, touching)) {
            session.layout(rowsNow(listState, currentView), currentView.epoch)
        }
    }

    val jumps = rememberCoroutineScope()
    // Where the session asks the list to go: the first unread (or the oldest row), the bottom.
    val request by session.scroll.collectAsStateWithLifecycle()
    LaunchedEffect(request, listState) {
        val r = request ?: return@LaunchedEffect
        when (val target = r.target) {
            is ScrollTarget.Row -> {
                // Only against a view that holds the row (the page may not be drawn yet).
                val v = withTimeoutOrNull(ROW_WAIT_MS) { snapshotFlow { currentView }.first { it.indexOf(target.id) != null } }
                if (v != null) {
                    if (target.newViewing) {
                        jumpTo(session, listState, { currentView }) { scrollToTop(listState, targetIndex(v, target.id)) }
                    } else {
                        scrollToTop(listState, targetIndex(v, target.id))
                    }
                }
                session.scrolled(r, reached = v != null)
            }
            ScrollTarget.Oldest -> {
                scrollToTop(listState, currentView.items.lastIndex)
                session.scrolled(r)
            }
            ScrollTarget.Bottom -> {
                if (!FollowRules.atBottom(listState.firstVisibleItemIndex, listState.firstVisibleItemScrollOffset)) {
                    jumpToBottom(session, listState) { currentView }
                }
                session.scrolled(r)
            }
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        LazyColumn(
            state = listState,
            reverseLayout = true,
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(Unit) {
                    awaitEachGesture {
                        try {
                            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                            touching = true
                            // The user takes the list: a jump still paging stops.
                            session.cancelJump()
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
            items(view.items, key = { it.key }, contentType = { it.javaClass.simpleName }) { item ->
                when (item) {
                    is TimelineItem.Message -> MessageLine(
                        core,
                        serverId,
                        session,
                        item,
                        view.epoch,
                        formats,
                        highlighted = item.row.id == highlight,
                        canGoTo = canGoTo,
                        canReact = canReact,
                        busy = if (busy.isEmpty()) emptySet() else busy.filterTo(HashSet()) { it.id == item.row.id },
                    )
                    is TimelineItem.Day -> DaySeparator(item, formats)
                    is TimelineItem.Divider -> UnreadDivider()
                    is TimelineItem.Top -> TopLine(item, view.messages, onRetry = session::loadOlder)
                    is TimelineItem.ThreadHead -> ThreadHeadLine(item, onRetry = session::loadOlder)
                    TimelineItem.ThreadDivider -> HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                }
            }
        }
        if (!atBottom) {
            JumpToBottom(newBelow, session.thread != null, Modifier.align(Alignment.BottomEnd).padding(12.dp)) {
                jumps.launch { jumpToBottom(session, listState) { currentView } }
            }
        }
    }
}

/** The message rows of the list's last layout that count as on screen. */
private fun rowsNow(state: LazyListState, view: TimelineView): List<OnScreen> {
    val info = state.layoutInfo
    val lines = info.visibleItemsInfo.map { LaidOut(it.key as? String ?: "", it.offset, it.size) }
    return VisibleRows.of(lines, info.viewportStartOffset, info.viewportEndOffset) { it in view.pending }
}

/**
 * To the newest message, as a new viewing ([RoomSession.beginJump]): the rows passed over were
 * never on screen, so the rows seen before the jump must not bracket them.
 */
private suspend fun jumpToBottom(session: RoomSession, state: LazyListState, view: () -> TimelineView) =
    jumpTo(session, state, view) { state.scrollToItem(0) }

/** An app-made jump ([move]) as a new viewing: what it passes over is never counted as seen. */
private suspend fun jumpTo(session: RoomSession, state: LazyListState, view: () -> TimelineView, move: suspend () -> Unit) {
    session.beginJump()
    var rows: List<OnScreen>? = null
    try {
        move()
        // One frame: the list has drawn where it landed.
        withFrameNanos {}
        rows = if (state.isScrollInProgress) null else rowsNow(state, view())
    } finally {
        session.endJump(rows, view().epoch)
    }
}

private const val ROW_WAIT_MS = 5_000L

/** The list index of row [id] (the view holds it), or of the divider above it. */
private fun targetIndex(view: TimelineView, id: String): Int {
    val index = view.indexOf(id) ?: return -1
    // Newest first: the divider comes right after its row.
    return if (view.items.getOrNull(index + 1) is TimelineItem.Divider) index + 1 else index
}

/** Shows line [index] at the top of the list (laid out from the bottom). */
private suspend fun scrollToTop(state: LazyListState, index: Int) {
    if (index < 0) return
    state.scrollToItem(index)
    val info = state.layoutInfo
    val item = info.visibleItemsInfo.firstOrNull { it.index == index } ?: return
    val room = info.viewportEndOffset - (item.offset + item.size)
    // Backwards (towards the newer rows below), so that the line ends at the top.
    if (room > 0) state.scrollBy(-room.toFloat())
}

@Composable
private fun JumpToBottom(newBelow: Int, thread: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val label = str(R.string.room_timeline_jump_to_latest)
    SmallFloatingActionButton(onClick = onClick, modifier = modifier) {
        if (newBelow > 0) {
            // "New replies: N" in a thread, as the desktop's thread panel says it.
            val count = tr(ThreadRules.newBelow(newBelow, thread))
            BadgedBox(badge = { Badge { Text(newBelow.toString()) } }) {
                Icon(AppIcons.ArrowDown, contentDescription = count)
            }
        } else {
            Icon(AppIcons.ArrowDown, contentDescription = label)
        }
    }
}

/** A thread's parent not there yet: a small progress line, or its failure with "Retry". */
@Composable
private fun ThreadHeadLine(item: TimelineItem.ThreadHead, onRetry: () -> Unit) {
    val modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)
    val error = item.error
    if (error == null) {
        Box(modifier, contentAlignment = Alignment.Center) {
            CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
        }
    } else {
        Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
            ErrorLine(tr(ErrorText.room(error)))
            TextButton(onClick = onRetry) { Text(str(R.string.room_panel_retry)) }
        }
    }
}

@Composable
private fun TopLine(item: TimelineItem.Top, messages: Int, onRetry: () -> Unit) {
    val modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)
    // A retry turns the failure into "loading" at the top of the list: kept as tall, so that
    // the rows on screen do not move (the page that comes then is added above them).
    var failedHeight by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    val retrying = item.state is TopState.Failed || item.state == TopState.Loading
    SideEffect { if (!retrying && failedHeight != 0) failedHeight = 0 }
    when (val s = item.state) {
        TopState.More -> Spacer(Modifier.fillMaxWidth().heightIn(min = 24.dp))
        TopState.Loading -> Box(
            Modifier.fillMaxWidth().heightIn(min = with(density) { failedHeight.toDp() }).then(modifier),
            contentAlignment = Alignment.Center,
        ) {
            Progress(str(R.string.room_timeline_loading_older))
        }
        is TopState.Failed -> Column(
            Modifier.onSizeChanged { failedHeight = it.height }.then(modifier),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            ErrorLine(str(R.string.room_timeline_history_failed))
            Text(tr(ErrorText.room(s.error)), style = MaterialTheme.typography.bodySmall)
            TextButton(onClick = onRetry) { Text(str(R.string.room_timeline_retry)) }
        }
        TopState.Start -> Text(
            str(if (messages == 0) R.string.room_timeline_empty_title else R.string.room_timeline_start_of_conversation),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = modifier,
        )
    }
}

/**
 * The composer: a field that grows to a few lines and a send button, or the line that says why
 * the user cannot send here. The text lives in the app's core ([Composer]): a rotation, leaving
 * the room or a refused send never loses it.
 */
@Composable
private fun ComposerArea(composer: Composer, session: RoomSession, send: SendAvailability) {
    val blocked = SendText.blocked(send)
    if (blocked != null) {
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
            Text(
                tr(blocked),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(16.dp).semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        return
    }
    val state by composer.state.collectAsStateWithLifecycle()
    val editing = state.editing
    // The field's own value (typing never waits for a flow); rebuilt when the core replaced the
    // text (a send took it, a refusal put it back, a restore), each edit tagged with the version
    // it was made on, so that a key typed on a text just taken never brings it back.
    val base = state.version
    var value by remember(composer, base) {
        val (start, end) = state.selection()
        mutableStateOf(TextFieldValue(state.text, TextRange(start, end)))
    }
    // The field takes the focus when an edit begins (the keyboard comes up, as the desktop focuses it).
    val focus = remember { FocusRequester() }
    LaunchedEffect(editing?.id) { if (editing != null) focus.requestFocus() }
    // "Reply in thread" opened this thread: the field takes the focus once.
    LaunchedEffect(session) { if (session.takeComposerFocus()) focus.requestFocus() }
    val density = LocalDensity.current
    val windowDp = with(density) { LocalWindowInfo.current.containerSize.height.toDp() }.value.toInt()
    // A low window with the keyboard up: the box goes into the field's row, so that it never
    // takes the field's place.
    val alsoSend = session.thread != null && editing == null
    val alsoInline = alsoSend && ThreadRules.alsoSendInline(windowDp, keyboard = WindowInsets.ime.getBottom(density) > 0)
    Column(modifier = Modifier.fillMaxWidth()) {
        if (alsoSend && !alsoInline) AlsoSendLine(session)
        state.error?.let { Box(Modifier.padding(horizontal = 16.dp)) { ErrorLine(tr(it)) } }
        if (state.lookingUp) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                Spacer(Modifier.width(8.dp))
                Text(
                    str(R.string.mobile_composer_quote_loading),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
        if (editing != null) EditBar(editing.excerpt, saving = editing.saving, onCancel = session.actions::cancelEdit)
        if (state.quotes.isNotEmpty()) {
            // Bounded: many quotes scroll, and the bars take only what the field and the button
            // leave (down to nothing in a low window with the keyboard up).
            val max = QuoteBars.maxHeightDp(windowDp).dp
            Column(Modifier.weight(1f, fill = false).heightIn(max = max).verticalScroll(rememberScrollState())) {
                for (q in state.quotes) QuoteBar(q) { composer.removeQuote(q.id) }
            }
        }
        Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(start = 8.dp, end = 4.dp, bottom = 4.dp)) {
            if (alsoInline) AlsoSendToggle(session)
            TextField(
                value = value,
                onValueChange = {
                    value = it
                    composer.edit(it.text, base, it.selection.start, it.selection.end)
                },
                placeholder = { Text(str(R.string.room_composer_placeholder)) },
                maxLines = 5,
                // A save under way takes the text as it went.
                readOnly = editing?.saving == true,
                colors = TextFieldDefaults.colors(
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
                shape = MaterialTheme.shapes.large,
                modifier = Modifier.weight(1f).focusRequester(focus),
            )
            Spacer(Modifier.width(4.dp))
            if (editing == null) {
                IconButton(onClick = { session.send(composer, send) }, enabled = state.canSend) {
                    Icon(AppIcons.Send, contentDescription = str(R.string.room_composer_send))
                }
            } else if (editing.saving) {
                val saving = str(R.string.room_composer_save)
                Box(Modifier.size(48.dp).semantics { contentDescription = saving }, contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(modifier = Modifier.size(22.dp), strokeWidth = 2.dp)
                }
            } else {
                IconButton(onClick = session.actions::save, enabled = state.canSend) {
                    Icon(AppIcons.Check, contentDescription = str(R.string.room_composer_save))
                }
            }
        }
    }
}

/** A thread's "Also send to channel" box (a 48 dp row, the whole row toggles it). */
@Composable
private fun AlsoSendLine(session: RoomSession) {
    val checked by session.alsoSend.checked.collectAsStateWithLifecycle()
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .toggleable(value = checked, role = Role.Checkbox, onValueChange = session.alsoSend::set)
            .padding(horizontal = 8.dp),
    ) {
        Checkbox(checked = checked, onCheckedChange = null)
        Spacer(Modifier.width(8.dp))
        Text(str(R.string.room_panel_thread_also_send), style = MaterialTheme.typography.bodyMedium)
    }
}

/**
 * The same box beside the field (a low window with the keyboard up): a 48 dp toggle with its
 * label on one line, cut, at most about a third of the row.
 */
@Composable
private fun AlsoSendToggle(session: RoomSession) {
    val checked by session.alsoSend.checked.collectAsStateWithLifecycle()
    val label = str(R.string.room_panel_thread_also_send)
    val density = LocalDensity.current
    val third = with(density) { LocalWindowInfo.current.containerSize.width.toDp() } / 3
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .heightIn(min = 48.dp)
            .widthIn(max = third)
            .toggleable(value = checked, role = Role.Checkbox, onValueChange = session.alsoSend::set)
            .semantics { contentDescription = label }
            .padding(end = 4.dp),
    ) {
        Checkbox(checked = checked, onCheckedChange = null, modifier = Modifier.size(48.dp))
        Text(
            label,
            style = MaterialTheme.typography.bodySmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            // The row says it: the text is not read a second time.
            modifier = Modifier.clearAndSetSemantics {},
        )
    }
}

/** The message being edited, as the desktop's composer shows it: "Editing message", its start, and "cancel". */
@Composable
private fun EditBar(excerpt: String, saving: Boolean, onCancel: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 10.dp)) {
            Icon(AppIcons.Edit, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    str(R.string.room_composer_editing),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (excerpt.isNotEmpty()) {
                    Text(
                        excerpt,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            // Not while a save is under way: its answer belongs to this edit.
            IconButton(onClick = onCancel, enabled = !saving) {
                Icon(AppIcons.Close, contentDescription = str(R.string.mobile_composer_cancel_edit), modifier = Modifier.size(18.dp))
            }
        }
    }
}

/** A message the next send quotes, as the desktop's composer shows it: whose, its start, and "cancel". */
@Composable
private fun QuoteBar(quote: QuoteDraft, onCancel: () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 10.dp)) {
            Icon(AppIcons.Quote, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    str(R.string.room_composer_quoting, quote.author),
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (quote.excerpt.isNotEmpty()) {
                    Text(
                        quote.excerpt,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            IconButton(onClick = onCancel) {
                Icon(AppIcons.Close, contentDescription = str(R.string.mobile_composer_remove_quote, quote.author), modifier = Modifier.size(18.dp))
            }
        }
    }
}

/** The room's top bar title: avatar, name, and the topic, the partner's presence or the kind. */
@Composable
fun RoomTitle(core: AppCore, serverId: String, state: RoomScreenState) {
    val row = (state as? RoomScreenState.Shown)?.row ?: return
    val session by core.session.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.key == OpenRoom(serverId, row.rid) }
    val timeline = s?.timeline?.collectAsStateWithLifecycle()?.value
    // The handle's placeholder (before the first timeline: epoch and version 0, no avatar) is
    // not the room's header; a real header may have an empty avatar (a very long room id).
    val header = timeline?.takeUnless { it.epoch == 0uL && it.version == 0uL && it.header.avatarUrl.isEmpty() }?.header
    val kind = RowRules.kind(header?.kind ?: row.kind)
    val name = header?.name ?: row.name
    val presence: PresenceStatus? = if (header != null) header.dmStatus else row.dmStatus
    val topic = header?.topic?.takeIf { it.isNotBlank() }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Avatar(
            serverId,
            header?.avatarUrl ?: row.avatarUrl,
            name,
            kind,
            36.dp,
            core.clock,
            presence = presence,
            presenceLabel = presence?.let { tr(RowRules.presenceText(it)) },
        )
        Spacer(Modifier.width(12.dp))
        Column(verticalArrangement = Arrangement.Center) {
            Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    AppIcons.kind(kind),
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(12.dp),
                )
                Spacer(Modifier.width(4.dp))
                Text(
                    topic ?: presence?.let { tr(RowRules.presenceText(it)) } ?: tr(RowRules.kindText(kind)),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** A thread's top bar title: its title and "%{count} reply". */
@Composable
fun ThreadTitle(core: AppCore, screen: Screen.Thread) {
    val session by core.threadSession.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.thread == screen.key }
    val info = s?.timeline?.collectAsStateWithLifecycle()?.value?.thread
    Column {
        Text(info?.let { tr(it.title) } ?: "", maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (info != null) {
            Text(
                tr(ThreadRules.replies(info.replies)),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
    }
}
