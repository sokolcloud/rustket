package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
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
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusTarget
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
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
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.unit.Constraints
import io.github.sokolcloud.rustket.app.LayoutRules
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.RoomScreenRules
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.AttachRules
import io.github.sokolcloud.rustket.app.FileRoute
import io.github.sokolcloud.rustket.app.JoinRules
import io.github.sokolcloud.rustket.app.Composer
import io.github.sokolcloud.rustket.app.EncryptionOpen
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.HiddenWords
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.FailedSaid
import io.github.sokolcloud.rustket.app.FocusKeys
import io.github.sokolcloud.rustket.app.HeldLine
import io.github.sokolcloud.rustket.app.FollowRules
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.LaidOut
import io.github.sokolcloud.rustket.app.OnScreen
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.QuoteBars
import io.github.sokolcloud.rustket.app.QuoteDraft
import io.github.sokolcloud.rustket.app.ListLook
import io.github.sokolcloud.rustket.app.LoadMoreRules
import io.github.sokolcloud.rustket.app.RevealPlace
import io.github.sokolcloud.rustket.app.RoomPhase
import io.github.sokolcloud.rustket.app.RoomPresence
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ScrollTarget
import io.github.sokolcloud.rustket.app.SendText
import io.github.sokolcloud.rustket.app.SeenFrames
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.SuggestRules
import io.github.sokolcloud.rustket.app.TabMove
import io.github.sokolcloud.rustket.app.TimelineItem
import io.github.sokolcloud.rustket.app.TimelineRules
import io.github.sokolcloud.rustket.app.TimelineView
import io.github.sokolcloud.rustket.app.TopState
import io.github.sokolcloud.rustket.app.UnreadBar
import io.github.sokolcloud.rustket.app.VisibleRows
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Suggestion
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.RoomHeader
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

private val TOP_KEY = TimelineItem.Top(TopState.More).key

/** The uploads strip's most height; it scrolls beyond. */
private const val UPLOADS_MAX_DP = 160

/** How long after "Mark as read" the bar's end is still that tap's. */
private const val MARK_READ_MS = 15_000L

/** How long something is loaded in silence before a screen reader is told. */
private const val SAY_LOADING_MS = 1_000L

/**
 * The composer's field, for the room around it: [take] gives it the focus while it is on screen,
 * [goOn] sends a screen reader ([stop]) there too, from what went with its press. [toList]: into the messages.
 */
private class ComposerFocus(private val keys: () -> Boolean, val stop: ReaderStop, private val scope: CoroutineScope) {
    val field = FocusRequester()
    var shown = false
    var toList: () -> Unit = {}

    fun take(): Boolean = shown && keys() && field.requestFocus()

    fun goOn(): Boolean {
        readerGoesOn()
        return take()
    }

    fun readerGoesOn() {
        scope.launch { if (shown) stop.takeSettled() }
    }
}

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
                // One composition per room (keys that a process death keeps, for the pickers): a
                // room back from under another on the stack never starts from a frame of the room
                // that was on screen (its view, its list memory).
                key(s.key, s.thread) { Room(core, entry, screen, s, state.row, covered, padding) }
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
                // One composition per room (keys that a process death keeps, for the pickers): a
                // room back from under another on the stack never starts from a frame of the room
                // that was on screen (its view, its list memory).
                key(s.key, s.thread) { Room(core, entry, screen, s, state.row, covered, padding) }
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
    row: RoomRow?,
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
    val encryption = timed.snapshot.encryption
    // A locked message's placeholder opens the passphrase sheet while the account asks for it.
    val onUnlock: (() -> Unit)? = if (EncryptionRules.canOpen(EncryptionOpen.UNLOCK, encryption)) {
        { core.openEncryption(entry.serverId, EncryptionOpen.UNLOCK) }
    } else {
        null
    }
    // An encrypted room's body in place of (or above) its messages, as the facade says.
    val encryptedBody = snapshot?.header?.let { EncryptionRules.body(it.encryption, it.name) }
    val hiddenWords = EncryptionRules.hiddenWords(encryption, snapshot?.header?.encryption?.key, explained = encryptedBody != null)
    val calls = rememberCallContext(core, entry, session.key, StatusText.online(timed.snapshot))
    // The pickers belong to the screen, so that an answer after a rotation finds them.
    val attach = rememberAttach(core, session)
    var attachOpen by rememberSaveable { mutableStateOf(false) }
    val fieldKeys = rememberFieldKeys()
    val composerStop = rememberReaderStop()
    val scope = rememberCoroutineScope()
    val composerFocus = remember(session, composerStop) { ComposerFocus(fieldKeys, composerStop, scope) }
    // A jump sends a screen reader to its message.
    var jumped by remember(session) { mutableStateOf(false) }
    val bar = view.bar(row, visible)
    SayFailedSends(session, visible)
    val onMarkRead = sayMarkedRead(session, bar != null, visible, composerFocus::readerGoesOn)
    val input = LocalInputModeManager.current
    RoomColumn(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
        // Only while saved data is on screen (docs/mobile.md, "Offline cache").
        strip = { ConnectionStrip(core, entry, timed, savedRows = snapshot?.savedRows == true, onlySaved = true) },
        bar = {
            // Its buttons go with what they did, "Jump" also alone.
            Box(Modifier.focusGoesOn((bar != null) to (bar?.canJump == true)) {
                if (visible) if (jumped) composerFocus.take() else composerFocus.goOn()
                jumped = false
            }) {
                bar?.let {
                    Box(Modifier.boundedTo(Widths.Chat)) {
                        UnreadBarLine(it, onJump = {
                            // Into the messages, where the jump ends and a key can stop it: the field would bring up its keyboard over them.
                            // Not under a screen reader, which would read the newest message until the jump sends it on.
                            if (fieldKeys()) composerFocus.toList()
                            jumped = true
                            session.jumpToFirstUnread()
                        }, onMarkRead = {
                            jumped = false
                            onMarkRead()
                        })
                    }
                }
            }
        },
        timeline = {
            Box(modifier = Modifier.fillMaxSize()) {
                when {
                    phase is RoomPhase.Closed -> Unit
                    // A preview the server lets no non-member read: join, or it cannot be read.
                    JoinRules.unreadable(snapshot) != null -> Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
                        Text(
                            tr(JoinRules.unreadable(snapshot)!!),
                            style = MaterialTheme.typography.bodyLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            textAlign = TextAlign.Center,
                        )
                    }
                    // An encrypted room the account cannot read yet: the body alone while there are no rows.
                    encryptedBody != null && view.messages == 0 ->
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                            EncryptedBodyView(core, entry.serverId, encryptedBody)
                        }
                    // The rows the facade sends stay visible below it.
                    encryptedBody != null -> Column(Modifier.fillMaxSize()) {
                        EncryptedBodyView(core, entry.serverId, encryptedBody, Modifier.fillMaxWidth(), compact = true)
                        Box(Modifier.weight(1f).fillMaxWidth()) {
                            // The body says why: locked and waiting rows are one short line each.
                            Messages(core, entry.serverId, session, view, snapshot.header.canReact, onUnlock, hiddenWords, composerFocus, calls)
                        }
                    }
                    // The first page still loading (also when a live message came meanwhile), unless
                    // saved rows stand in for it.
                    snapshot == null || TimelineRules.loadingFirst(snapshot) ->
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                            Progress(str(R.string.room_timeline_loading))
                        }
                    else -> Messages(core, entry.serverId, session, view, snapshot.header.canReact, onUnlock, hiddenWords, composerFocus, calls)
                }
            }
        },
        typing = { Typing(snapshot?.typing?.let { tr(it) }) },
        composer = {
            if (snapshot != null) {
                ComposerArea(core, entry.serverId, encryption, session.composer, session, snapshot.header, core.clock, composerFocus, onAttach = { attachOpen = true })
            }
        },
    )
    // How a file would go, from the header alone: warned before a file is picked and beside each one to send.
    val fileRoute = snapshot?.header?.let(FileRoute::of)
    if (attachOpen) AttachSheet(attach, FileRoute.warning(fileRoute)) { attachOpen = false }
    SendFilesSheet(session, fileRoute, snapshot?.header?.send?.let(EncryptionRules::question), snapshot?.header?.encryption?.sending, core.clock)
    val composer = session.composer
    val formats = rememberRoomFormats()
    val say = rememberSay()
    val resolver = LocalTexts.current
    var quoted by remember(session) { mutableIntStateOf(0) }
    // The menu closed over a field that shows the quote: said, and the keyboard goes there, a screen
    // reader with it. At a touch the field does not take the focus (its keyboard would come up).
    LaunchedEffect(quoted) { if (quoted > 0 && composerFocus.take()) composerFocus.stop.takeReturned() }
    val onQuote = remember(composer, core, say, resolver, input) {
        { q: QuoteDraft ->
            if (composer.addQuote(q)) {
                say(resolver.resolve(text("room_composer.quoting", "user" to q.author)))
                if (input.inputMode == InputMode.Keyboard) quoted++
            } else {
                core.post(SendText.quoteLimit())
            }
        }
    }
    MessageActionsLayer(core, entry.serverId, session, view, me, formats, screen, onQuote)
}

/**
 * Says the messages whose sending failed ([FailedSaid]), also those that are not on screen. What
 * fails while the room is not [visible] (nothing is spoken for a stopped window) is said on return.
 */
@Composable
private fun SayFailedSends(session: RoomSession, visible: Boolean) {
    val say = rememberSay()
    val resolver = LocalTexts.current
    LaunchedEffect(session, visible, say, resolver) {
        if (!visible) return@LaunchedEffect
        // A retry's end may be on screen before its answer is in: judged again then.
        combine(session.timeline.filterNotNull(), session.failures.retries) { t, _ -> t }.collect { t ->
            val failed = session.failures.next(t)
            if (failed.isNotEmpty()) say(SpokenRules.notSent(failed, t.header.send, resolver::resolve))
        }
    }
}

/** "Mark as read": the bar goes from under the finger once the room is marked, which is said then. */
@Composable
private fun sayMarkedRead(session: RoomSession, bar: Boolean, visible: Boolean, onSaid: () -> Unit): () -> Unit {
    val say = rememberSay()
    val done = str(R.string.mobile_room_marked_read)
    var asked by remember(session) { mutableIntStateOf(0) }
    val gone by rememberUpdatedState(!bar && visible)
    LaunchedEffect(asked) {
        if (asked > 0 && withTimeoutOrNull(MARK_READ_MS) { snapshotFlow { gone }.first { it } } != null) {
            say(done)
            onSaid()
        }
    }
    return {
        session.markRead()
        asked++
    }
}

/**
 * The room's column, the composer served first: it may take the whole height (inside it the
 * field's row comes first, then the bars and uploads, which scroll in what is left). The
 * timeline gets what is left when that is at least a message row, otherwise nothing (never a
 * sliver), and the optional lines (the connection strip, the unread bar, the typing slot) only
 * where the timeline keeps a row beside them ([LayoutRules.roomColumn]). In a tall window this
 * is a plain column; in a short one with the keyboard up the field, an edit or quote bar and
 * the newest messages stay readable. Each slot is one node, at most [Widths.Chat] wide where it
 * holds the chat.
 */
@Composable
private fun RoomColumn(
    modifier: Modifier,
    strip: @Composable () -> Unit,
    bar: @Composable () -> Unit,
    timeline: @Composable () -> Unit,
    typing: @Composable () -> Unit,
    composer: @Composable () -> Unit,
) {
    Layout(
        contents = listOf(
            { Column(Modifier.fillMaxWidth()) { strip() } },
            { Column(Modifier.fillMaxWidth()) { bar() } },
            { Box(Modifier.fillMaxSize()) { timeline() } },
            { Box(Modifier.boundedTo(Widths.Chat)) { typing() } },
            { Column(Modifier.boundedTo(Widths.Chat).tellsComposerEdge()) { composer() } },
        ),
        modifier = modifier,
    ) { slots, constraints ->
        val width = constraints.maxWidth
        val row = LayoutRules.MESSAGE_ROW_DP.dp.roundToPx()
        val total = if (constraints.hasBoundedHeight) constraints.maxHeight else Int.MAX_VALUE / 2
        val line = { max: Int -> Constraints(minWidth = width, maxWidth = width, minHeight = 0, maxHeight = max.coerceAtLeast(0)) }
        val composerP = slots[4].first().measure(line(total))
        val optional = listOf(slots[0], slots[1], slots[3]).map { it.first().measure(line(total)) }
        val plan = LayoutRules.roomColumn(total, composerP.height, optional.map { it.height }, row)
        val shown = plan.shown
        val timelineP = slots[2].first().measure(Constraints.fixed(width, plan.timelinePx))
        val used = composerP.height + plan.timelinePx + optional.indices.sumOf { if (shown[it]) optional[it].height else 0 }
        val height = if (constraints.hasBoundedHeight) constraints.maxHeight else used
        layout(width, height) {
            // Top down: the strip, the bar, the timeline; the typing slot and the composer at the bottom.
            var y = 0
            if (shown[0]) {
                optional[0].placeRelative(0, y)
                y += optional[0].height
            }
            if (shown[1]) {
                optional[1].placeRelative(0, y)
                y += optional[1].height
            }
            timelineP.placeRelative(0, y)
            val composerTop = height - composerP.height
            composerP.placeRelative(0, composerTop)
            if (shown[2]) optional[2].placeRelative(0, composerTop - optional[2].height)
        }
    }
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

/**
 * The bar of an unread room, one quiet line: its words jump to the first unread, the ticks mark the room read, as
 * the desktop's bar. Where it cannot jump the words are no button.
 */
@Composable
internal fun UnreadBarLine(bar: UnreadBar, onJump: () -> Unit, onMarkRead: () -> Unit) {
    val spoken = SpokenRules.unreadBar(tr(bar.title), tr(bar.words))
    val jump = bar.jumpLabel?.let { tr(it) }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainer,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(end = 4.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .weight(1f)
                    .then(if (bar.canJump) Modifier.clickable(onClickLabel = jump, role = Role.Button, onClick = onJump) else Modifier)
                    .heightIn(min = 48.dp)
                    // The arrow stands under the one of "Back".
                    .padding(start = if (bar.canJump) 19.dp else 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            ) {
                if (bar.canJump) {
                    Icon(AppIcons.ArrowUp, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(fontDp(18.sp)))
                    Spacer(Modifier.width(8.dp))
                }
                Text(
                    tr(bar.words),
                    // A count in Russian is one line at a 130 % font, 360 dp wide.
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { contentDescription = spoken },
                )
            }
            IconButton(onClick = onMarkRead, modifier = Modifier.size(48.dp)) {
                Icon(AppIcons.DoneAll, contentDescription = str(R.string.room_timeline_mark_read), modifier = Modifier.size(20.dp))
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
private fun Messages(
    core: AppCore,
    serverId: String,
    session: RoomSession,
    view: TimelineView,
    canReact: Boolean,
    onUnlock: (() -> Unit)?,
    hiddenWords: HiddenWords,
    composerFocus: ComposerFocus,
    calls: CallContext,
) {
    // The place and what the list follows are kept by the session as plain data (a rotation,
    // another screen over the room); the list's state itself lives only in this composition.
    val memory = remember(session, view.epoch) { session.listMemory(view.epoch) }
    val listState = remember(memory) {
        val (index, offset) = memory.start(view)
        LazyListState(index, offset)
    }
    val follow = memory.follow
    // The collapsed rows the user showed: with the timeline's memory (a rotation, scrolling away).
    val shownRows by memory.shown.collectAsStateWithLifecycle()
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
    val reached by session.reached.collectAsStateWithLifecycle()
    val busy by session.actions.busy.collectAsStateWithLifecycle()
    val currentView by rememberUpdatedState(view)
    val revealing by session.revealing.collectAsStateWithLifecycle()
    val loadingOlder = str(R.string.room_timeline_loading_older)
    val stalled by session.stalled.collectAsStateWithLifecycle()
    val say = rememberSay()
    val resolver = LocalTexts.current
    LaunchedEffect(revealing) {
        if (revealing) {
            delay(SAY_LOADING_MS)
            say(loadingOlder)
        }
    }
    // How many messages came, never whose or what; wherever the list stands.
    val roomVisible by session.visible.collectAsStateWithLifecycle()
    LaunchedEffect(memory, roomVisible, say, resolver) {
        if (!roomVisible) return@LaunchedEffect
        snapshotFlow { currentView }.collectLatest { v ->
            memory.arrivals.seen(v.snapshot ?: return@collectLatest)
            delay(memory.arrivals.waitMs(core.clock()) ?: return@collectLatest)
            say(resolver.resolve(ThreadRules.newBelow(memory.arrivals.take(core.clock()), session.thread != null)))
        }
    }

    // The rows of this list are no report about the next one (a rotation, a new timeline).
    DisposableEffect(session, listState) { onDispose { session.layoutGone() } }

    // The top reached asks for older messages.
    var touching by remember { mutableStateOf(false) }
    LaunchedEffect(session, listState) {
        snapshotFlow {
            Triple(linesNow(listState), listState.layoutInfo.viewportEndOffset, listState.isScrollInProgress || touching)
        }.collect { (lines) -> session.pageIfNeeded(lines.any { it.key == TOP_KEY }, currentView.snapshot) }
    }
    // What is on screen, reported once the list rests or goes slowly under a finger: judged in
    // each frame while it may move, by what the frame before has drawn.
    val density = LocalDensity.current.density
    val seen = remember(session, listState, density) { SeenFrames(density) }
    LaunchedEffect(session, listState, seen) {
        while (true) {
            val moving = withFrameNanos { now ->
                val drawn = currentView
                seen.next(now, lookNow(listState, touching, drawn)) { session.layout(rowsNow(listState, drawn), drawn.epoch, drawn.viewing) }
            }
            if (!moving) snapshotFlow { lookNow(listState, touching, currentView) }.first { it != seen.look }
        }
    }
    // Another `viewing` in the view drawn (or reports held back until now): what is on screen once
    // the list drew it, also when no line moved.
    val relayout by session.relayout.collectAsStateWithLifecycle()
    LaunchedEffect(session, listState, view.viewing, relayout) {
        withFrameNanos {}
        withFrameNanos {}
        seen.again { session.layout(rowsNow(listState, currentView), currentView.epoch, currentView.viewing) }
    }

    val jumps = rememberCoroutineScope()
    val input = LocalInputModeManager.current
    val focus = LocalFocusManager.current
    val before = remember { FocusGap() }
    val after = remember { FocusGap() }
    DisposableEffect(composerFocus) {
        composerFocus.toList = { before.goOn(focus, FocusDirection.Next) }
        onDispose { composerFocus.toList = {} }
    }
    // The keyboard is in the list: it goes along to the message a jump ends at.
    var inList by remember { mutableStateOf(false) }
    var landing by remember { mutableStateOf<String?>(null) }
    val landed = remember { FocusRequester() }
    // The newest message, for a screen reader that pressed the button to it.
    var called by remember { mutableStateOf<String?>(null) }
    // Back from the page of a message's text: the keyboard and a screen reader go on at the message, while it is on screen.
    val lastMedia = LocalLastMedia.current
    LaunchedEffect(lastMedia, listState) {
        val id = lastMedia.takeRow(session.key, session.thread) ?: return@LaunchedEffect
        withFrameNanos {}
        val key = currentView.indexOf(id)?.let { currentView.items.getOrNull(it) }?.key ?: return@LaunchedEffect
        if (listState.layoutInfo.visibleItemsInfo.none { it.key == key }) return@LaunchedEffect
        if (input.inputMode == InputMode.Keyboard) {
            landing = id
            withFrameNanos {}
            withFrameNanos {}
            landed.requestFocus()
        }
        called = id
    }
    // Where the session asks the list to go: the first unread (or the oldest row), the bottom.
    val request by session.scroll.collectAsStateWithLifecycle()
    LaunchedEffect(request, listState) {
        val r = request ?: return@LaunchedEffect
        // Asked before the list moves: a focused row that leaves it loses the focus.
        fun follows() = inList && input.inputMode == InputMode.Keyboard
        suspend fun land(id: String) {
            landing = id
            withFrameNanos {}
            withFrameNanos {}
            landed.requestFocus()
        }
        when (val target = r.target) {
            is ScrollTarget.Row -> {
                // Only against a view that holds the row (the page may not be drawn yet).
                val v = withTimeoutOrNull(ROW_WAIT_MS) { snapshotFlow { currentView }.first { it.indexOf(target.id) != null } }
                if (v != null) {
                    val follows = follows()
                    if (target.newViewing) {
                        // Some of what precedes the message stays in view above it.
                        jumpTo(session, listState, { currentView }) { revealRow(listState, v.indexOf(target.id) ?: -1, v) }
                    } else {
                        scrollToTop(listState, targetIndex(v, target.id))
                    }
                    if (follows) land(target.id)
                }
                session.scrolled(r, reached = v != null)
            }
            ScrollTarget.Oldest -> {
                val follows = follows()
                scrollToTop(listState, currentView.items.lastIndex)
                if (follows) currentView.oldest?.let { land(it) }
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
        val stand = remember { FocusStand() }
        // A button of the top goes with its press: first on to the oldest message under it.
        val older = {
            if (input.inputMode == InputMode.Keyboard) focus.moveFocus(FocusDirection.Down)
            session.loadOlder()
        }
        BoundedRows(Widths.Chat) { side ->
        FocusGapPlace(before)
        LazyColumn(
            state = listState,
            reverseLayout = true,
            // The rows at most the chat's width; the list itself (and a drag in its margin) takes the pane.
            contentPadding = PaddingValues(horizontal = side),
            modifier = Modifier
                .fillMaxSize()
                .onFocusChanged { inList = it.hasFocus }
                .onMoveKey(session::cancelJump)
                .timelineKeys(focus) { move ->
                    when (move) {
                        TabMove.NEXT -> if (!composerFocus.take()) after.goOn(focus, FocusDirection.Next)
                        TabMove.PREVIOUS -> before.goOn(focus, FocusDirection.Previous)
                        TabMove.NOTHING -> {}
                    }
                }
                .upForOlder({ stand.key != null && stand.key == currentView.oldestLoaded && LoadMoreRules.upAsks(currentView.snapshot, stalled) }) {
                    val top = listState.layoutInfo.visibleItemsInfo.any { it.key == TOP_KEY }
                    // The top reached asks by itself ([RoomSession.pageIfNeeded]); one that is there already did, unless its answer was lost.
                    if (!top) {
                        jumps.launch { listState.scrollBy(listState.layoutInfo.viewportSize.height.toFloat()) }
                    } else if (currentView.snapshot?.loadingBefore == false) {
                        session.loadOlder()
                    }
                }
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
            itemsIndexed(view.items, key = { _, item -> item.key }, contentType = { _, item -> item.javaClass }) { index, item ->
                // The list is laid out from the bottom, and a screen reader's tree would have the newest row first:
                // TalkBack then skips rows after one with several stops inside. The rows do not overlap, so this
                // draws nothing differently.
                val here = if (item is TimelineItem.Message && item.row.id == landing) Modifier.focusRequester(landed) else Modifier
                val key = item.key
                Box(Modifier.zIndex(TimelineRules.rowOrder(index)).onFocusChanged { stand.at(key, it.isFocused) }.then(here)) {
                    when (item) {
                        // No lambda here may capture the item: it is a new one in each snapshot, and the row would
                        // be composed again for it (RowStabilityTest).
                        is TimelineItem.Message -> MessageLine(
                            core,
                            serverId,
                            session,
                            item,
                            view.epoch,
                            formats,
                            highlighted = item.row.id == highlight,
                            reached = item.row.id == reached,
                            canReact = canReact,
                            busy = if (busy.isEmpty()) emptySet() else busy.filterTo(HashSet()) { it.id == item.row.id },
                            onUnlock = onUnlock,
                            hiddenWords = hiddenWords,
                            shown = item.row.id in shownRows,
                            onShow = memory::show,
                            calls = calls,
                            toField = composerFocus::goOn,
                            called = item.row.id == called,
                            onCalled = { called = null },
                        )
                        is TimelineItem.Day -> DaySeparator(item, formats)
                        is TimelineItem.Divider -> UnreadDivider()
                        is TimelineItem.Top -> TopLine(
                            item,
                            view.messages,
                            offerMore = LoadMoreRules.offer(view.snapshot, stalled),
                            onRetry = older,
                        )
                        is TimelineItem.ThreadHead -> ThreadHeadLine(item, onRetry = older)
                        TimelineItem.ThreadDivider -> HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                    }
                }
            }
        }
        FocusGapPlace(after)
        // Over the list, inside the chat's column: the loading line of a message being brought
        // into view (the list stays usable) and the button to the newest.
        Box(Modifier.fillMaxSize().padding(horizontal = side)) {
            if (revealing) {
                LinearProgressIndicator(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .fillMaxWidth()
                        .semantics { contentDescription = loadingOlder },
                )
            }
            if (!atBottom) {
                JumpToBottom(newBelow, session.thread != null, Modifier.align(Alignment.BottomEnd).padding(12.dp)) {
                    jumps.launch {
                        jumpToBottom(session, listState) { currentView }
                        // The button goes at the bottom: on to the newest message.
                        if (input.inputMode == InputMode.Keyboard) before.goOn(focus, FocusDirection.Next)
                        called = currentView.newest
                    }
                }
            }
        }
        }
    }
}

/**
 * A place in the order of the focus that is no stop itself: [goOn] steps to it and on from there,
 * past a list whose rows never end (each edge loads more of them).
 */
private class FocusGap {
    val requester = FocusRequester()
    var open = false

    fun goOn(focus: FocusManager, direction: FocusDirection) {
        open = true
        val there = requester.requestFocus()
        open = false
        if (there) focus.moveFocus(direction)
    }
}

@Composable
private fun FocusGapPlace(gap: FocusGap) {
    Spacer(Modifier.focusRequester(gap.requester).focusProperties { canFocus = gap.open }.focusTarget())
}

/** The user takes the list with a key as with a finger ([taken]); the key goes on. */
private fun Modifier.onMoveKey(taken: () -> Unit): Modifier = onPreviewKeyEvent { e ->
    when (e.key) {
        Key.DirectionUp, Key.DirectionDown, Key.PageUp, Key.PageDown -> taken()
        else -> {}
    }
    false
}

/**
 * The timeline's keys. Tab and Shift+Tab leave the list ([onTab]): by themselves they would go
 * from message to message into the past, and each page loaded there moves the end away. Up and
 * Down go between messages (Compose's own), Right into a message's parts and on, Left back; a
 * part that uses an arrow itself (a wide code block, a playback position) keeps it.
 */
private fun Modifier.timelineKeys(focus: FocusManager, onTab: (TabMove) -> Unit): Modifier = this
    .onPreviewKeyEvent { e ->
        if (e.key != Key.Tab) return@onPreviewKeyEvent false
        val move = FocusKeys.tab(e.type == KeyEventType.KeyDown, e.isShiftPressed, e.isCtrlPressed, e.isAltPressed, e.isMetaPressed)
            ?: return@onPreviewKeyEvent false
        onTab(move)
        true
    }
    .onKeyEvent { e ->
        if (e.isShiftPressed || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed) return@onKeyEvent false
        val direction = when (e.key) {
            Key.DirectionRight -> FocusDirection.Next
            Key.DirectionLeft -> FocusDirection.Previous
            else -> return@onKeyEvent false
        }
        if (e.type == KeyEventType.KeyDown) focus.moveFocus(direction)
        true
    }

/** The line of the list that itself has the keyboard's focus, no part of it ([key]; null: none). */
private class FocusStand {
    var key: String? = null
        private set

    fun at(line: String, focused: Boolean) {
        if (focused) key = line else if (key == line) key = null
    }
}

/** Up where nothing older is loaded yet ([asks]) asks for it ([load]) and stays; otherwise it goes on. */
private fun Modifier.upForOlder(asks: () -> Boolean, load: () -> Unit): Modifier = onKeyEvent { e ->
    if (e.key != Key.DirectionUp || e.isShiftPressed || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed || !asks()) return@onKeyEvent false
    if (e.type == KeyEventType.KeyDown) load()
    true
}

private fun lookNow(state: LazyListState, touching: Boolean, view: TimelineView): ListLook {
    val info = state.layoutInfo
    return ListLook(linesNow(state), info.viewportStartOffset, info.viewportEndOffset, state.isScrollInProgress, touching, view.pending, view.epoch, view.viewing)
}

private fun linesNow(state: LazyListState): List<LaidOut> =
    state.layoutInfo.visibleItemsInfo.map { LaidOut(it.key as? String ?: "", it.offset, it.size) }

/** The message rows of the list's last layout that count as on screen. */
private fun rowsNow(state: LazyListState, view: TimelineView): List<OnScreen> {
    val info = state.layoutInfo
    val lines = linesNow(state)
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

/**
 * Shows line [index] at the top of the list (laid out from the bottom), [gap] pixels below it
 * (of the list's height and the line's size; none by default).
 */
private suspend fun scrollToTop(state: LazyListState, index: Int, gap: (viewport: Int, size: Int) -> Int = { _, _ -> 0 }) {
    if (index < 0) return
    state.scrollToItem(index)
    val info = state.layoutInfo
    val item = info.visibleItemsInfo.firstOrNull { it.index == index } ?: return
    val room = info.viewportEndOffset - (item.offset + item.size) - gap(info.viewportEndOffset - info.viewportStartOffset, item.size)
    // Backwards (towards the newer rows below), so that the line ends at the top (or the gap under it).
    if (room > 0) state.scrollBy(-room.toFloat())
}

/**
 * Shows row [index] of [view] (the list laid out from the bottom) with its start on screen: as
 * much above it as [RevealPlace.rowTop] leaves, the unread divider right above it counted in
 * that gap. Measured on the row itself, after a first scroll brought it into the layout.
 */
private suspend fun revealRow(state: LazyListState, index: Int, view: TimelineView) {
    if (index < 0) return
    state.scrollToItem(index)
    val info = state.layoutInfo
    val item = info.visibleItemsInfo.firstOrNull { it.index == index } ?: return
    val divider = if (view.items.getOrNull(index + 1) is TimelineItem.Divider) {
        info.visibleItemsInfo.firstOrNull { it.index == index + 1 }?.size ?: 0
    } else {
        0
    }
    val viewport = info.viewportEndOffset - info.viewportStartOffset
    // Laid out from the bottom: the row's top is its far edge.
    val top = info.viewportEndOffset - (item.offset + item.size)
    val move = RevealPlace.scroll(viewport, top, item.size, divider)
    // Negative moves the row up; positive down (a row taller than the list, its top above it).
    if (move != 0) state.scrollBy(move.toFloat())
}

@Composable
private fun JumpToBottom(newBelow: Int, thread: Boolean, modifier: Modifier, onClick: () -> Unit) {
    // "New replies: N" in a thread, as the desktop's thread panel says it.
    val count = if (newBelow > 0) tr(ThreadRules.newBelow(newBelow, thread)) else null
    val label = SpokenRules.jump(str(R.string.room_timeline_jump_to_latest), count)
    SmallFloatingActionButton(onClick = onClick, modifier = modifier.semantics { contentDescription = label }) {
        if (count != null) {
            BadgedBox(badge = { Badge { Text(newBelow.toString(), modifier = Modifier.clearAndSetSemantics {}) } }) {
                Icon(AppIcons.ArrowDown, contentDescription = null)
            }
        } else {
            Icon(AppIcons.ArrowDown, contentDescription = null)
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
            LoadingRing(label = str(R.string.room_timeline_loading), size = 18.dp, strokeWidth = 2.dp)
        }
    } else {
        Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
            ErrorLine(tr(ErrorText.room(error)))
            TextButton(onClick = onRetry) { Text(str(R.string.room_panel_retry)) }
        }
    }
}

@Composable
private fun TopLine(item: TimelineItem.Top, messages: Int, offerMore: Boolean, onRetry: () -> Unit) {
    val modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)
    // A retry turns the failure into "loading" at the top of the list: kept as tall, so that
    // the rows on screen do not move (the page that comes then is added above them).
    var failedHeight by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    val retrying = item.state is TopState.Failed || item.state == TopState.Loading
    SideEffect { if (!retrying && failedHeight != 0) failedHeight = 0 }
    when (val s = item.state) {
        // A page that showed nothing older: asked again only on a tap (the facade stopped its run).
        TopState.More -> if (offerMore) {
            Box(Modifier.fillMaxWidth().padding(vertical = 4.dp), contentAlignment = Alignment.Center) {
                TextButton(onClick = onRetry) { Text(str(R.string.mobile_room_load_older)) }
            }
        } else {
            Spacer(Modifier.fillMaxWidth().heightIn(min = 24.dp))
        }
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
private fun ComposerArea(
    core: AppCore,
    serverId: String,
    encryption: Encryption,
    composer: Composer,
    session: RoomSession,
    header: RoomHeader,
    clock: () -> Long,
    composerFocus: ComposerFocus,
    onAttach: () -> Unit,
) {
    // A room the user has not joined: the join bar in place of the composer, until the header says joined.
    val joinBusy by session.joining.busy.collectAsStateWithLifecycle()
    val joinError by session.joining.error.collectAsStateWithLifecycle()
    val bar = JoinRules.bar(header, joinBusy, joinError)
    // The bar goes with the button that was pressed: the keyboard goes on in the field that comes.
    val input = LocalInputModeManager.current
    var inBar by remember(session) { mutableStateOf(false) }
    val hadBar = inBar
    LaunchedEffect(bar == null) {
        if (bar != null || !hadBar || input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        withFrameNanos {}
        composerFocus.goOn()
    }
    if (bar != null) {
        Box(Modifier.onFocusChanged { inBar = it.hasFocus }) { JoinBar(bar, session.joining) }
        return
    }
    val send = header.send
    val density = LocalDensity.current
    val window = LocalWindowLayout.current
    val windowDp = window.heightDp
    // Above the composer and its bars, in a bounded place; also where the user may not write now.
    val uploadsMax = QuoteBars.maxHeightDp(windowDp).coerceAtMost(UPLOADS_MAX_DP)
    // An encrypted room: the facade's block, with "Enter password" where the account asks for it.
    val line = (send as? SendAvailability.EncryptionRequired)?.let { EncryptionRules.composer(it.block, encryption) }
    if (line != null) {
        UploadsStrip(session, header, uploadsMax) { composerFocus.goOn() }
        EncryptionComposerLine(core, serverId, line)
        return
    }
    // Its keys load, as after each return: the field stays, and nothing goes out.
    val held = EncryptionRules.held(send)
    val state by composer.state.collectAsStateWithLifecycle()
    // Before unencrypted text goes into a room that was encrypted: the question, over what is typed.
    val question = EncryptionRules.question(send)
    if (question != null) {
        UploadsStrip(session, header, uploadsMax) { composerFocus.goOn() }
        QuestionPanel(question, state.text, session, clock)
        return
    }
    val blocked = SendText.blocked(send)
    if (blocked != null && !held) {
        UploadsStrip(session, header, uploadsMax) { composerFocus.goOn() }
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
    val focus = composerFocus.field
    DisposableEffect(composerFocus) {
        composerFocus.shown = true
        onDispose { composerFocus.shown = false }
    }
    val reader = rememberTouchExploration()
    val softKeyboard = LocalSoftwareKeyboardController.current
    val windowInfo = LocalWindowInfo.current
    // A screen reader is sent there from the menu it was begun in, not back to its message.
    var edited by remember(composer) { mutableStateOf(editing?.begun) }
    LaunchedEffect(editing?.id, editing?.begun) {
        val begun = editing != null && editing.begun != 0L && editing.begun != edited
        edited = editing?.begun
        if (editing != null) focus.requestFocus()
        if (begun) composerFocus.stop.takeReturned()
        // A field that kept the focus brings up no keyboard that was put away. Asked for at a touch
        // only, once the menu's window is gone: Android ignores it before.
        if (begun && input.inputMode == InputMode.Touch && !reader()) {
            snapshotFlow { windowInfo.isWindowFocused }.first { it }
            softKeyboard?.show()
        }
    }
    // "Reply in thread" opened this thread: the field takes the focus once.
    LaunchedEffect(session) { if (session.takeComposerFocus()) focus.requestFocus() }
    // A low window with the keyboard up: the box goes into the field's row, so that it never
    // takes the field's place.
    val alsoSend = session.thread != null && editing == null
    val alsoInline = alsoSend && ThreadRules.alsoSendInline(windowDp, keyboard = window.keyboard)
    val alsoText = tr(ThreadRules.alsoSend(header.kind))
    // The suggestions follow the field as it is on screen: its text, its cursor, its focus.
    val suggester = session.suggester
    var focused by remember { mutableStateOf(false) }
    SideEffect { suggester.field(value.text, value.selection.start, value.selection.end, focused, base) }
    DisposableEffect(suggester) { onDispose { suggester.gone() } }
    val asked by suggester.list.collectAsStateWithLifecycle()
    val suggestions = SuggestRules.shown(asked, state)
    // Back hides the list first (the keyboard, when up, takes the Back before it).
    BackHandler(enabled = suggestions != null) { suggester.dismiss() }
    val pick = { item: Suggestion ->
        if (suggestions != null && !held) {
            suggester.pick(item, suggestions)?.let { edit ->
                val cursor = edit.cursor.toInt()
                value = TextFieldValue(edit.text, TextRange(cursor))
                // The row goes with its tap; the field reads what it holds now.
                composerFocus.goOn()
            }
        }
    }
    // The row the keyboard chose: none again once the rows are others.
    val chosen = remember(suggestions?.items) { ChosenSuggestion() }
    // What the button would do, in the field and on it; the composer decides whether a press of the button drawn here counts.
    val drawn = state.button
    val sealed = EncryptionRules.sealed(header)
    val submit = {
        when {
            held -> false
            editing == null -> session.send(composer, send, drawn, sealed)
            else -> session.actions.save(drawn)
        }
    }
    // The button takes its own focus away (nothing left to send, another button): on to the field.
    var onButton by remember { mutableStateOf(false) }
    val hadButton = onButton
    // A screen reader that pressed it too, or it would stand on a disabled button; and from the bars' own buttons.
    val saving = editing?.saving == true
    var pressed by remember(composer) { mutableStateOf(false) }
    LaunchedEffect(editing == null, !held && (state.canSend || editing != null)) {
        if (hadButton || pressed) composerFocus.goOn()
        pressed = false
    }
    // What happens to what is typed, as the facade says it.
    val mark = EncryptionRules.sendingMark(header.encryption.sending, editing = editing != null, held = held)
    val hint = tr(EncryptionRules.fieldHint(header.encryption.sending, header.name, thread = session.thread != null))
    val heldLine = remember(composer) { HeldLine() }
    val keysLoad by heldLine.shown.collectAsStateWithLifecycle()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(heldLine, held, lifecycle) {
        if (held) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { heldLine.watch() }
    }
    // The field's row is served first (the only unweighted child): above it, what it leaves, the
    // uploads first (whole, as they always were), then the bars, which scroll in the rest. A tall
    // window shows them whole; a low one never squeezes the field below its line.
    Column(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.fillMaxWidth().weight(1f, fill = false)) {
            UploadsStrip(session, header, uploadsMax) { composerFocus.goOn() }
            // The suggestions' anchor (no height): under the uploads, over the bars, as before.
            SuggestPopup(suggestions, session.key.serverId, clock, chosen, enabled = !held, pick)
            Column(Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                if (alsoSend && !alsoInline) AlsoSendLine(session, alsoText)
                state.error?.let { Box(Modifier.padding(horizontal = 16.dp)) { ErrorLine(tr(it)) } }
                if (held && keysLoad) SendingLine(tr(EncryptionRules.blockText(EncryptionBlock.KEYS_LOADING)))
                if (mark != null && !mark.encrypted) SendingLine(tr(mark.text))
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
                // A bar goes with its button.
                Column(Modifier.focusGoesOn(editing?.id to state.quotes.map { it.id }) { composerFocus.goOn() }) {
                    if (editing != null) EditBar(editing.excerpt, saving = editing.saving, onCancel = { session.actions.cancelEdit(); composerFocus.goOn() })
                    if (state.quotes.isNotEmpty()) {
                        // Bounded: many quotes scroll, and the bars take only what the field and the button
                        // leave (down to nothing in a low window with the keyboard up).
                        val max = QuoteBars.maxHeightDp(windowDp).dp
                        Column(Modifier.heightIn(max = max).verticalScroll(rememberScrollState())) {
                            for (q in state.quotes) key(q.id) { QuoteBar(q) { composer.removeQuote(q.id); composerFocus.goOn() } }
                        }
                    }
                }
            }
        }
        Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(start = 8.dp, end = 4.dp, bottom = 4.dp)) {
            if (alsoInline) AlsoSendToggle(session, alsoText)
            if (AttachRules.shown(header.upload, send, editing = editing != null)) {
                Box(Modifier.padding(bottom = 4.dp)) { AttachButton(enabled = AttachRules.takesTap(header.upload, send), onClick = onAttach) }
            }
            TextField(
                value = value,
                onValueChange = {
                    // The cursor and the end of the keyboard's underline are taken also while it is saved.
                    if (!saving || it.text == value.text) value = it
                    if (!saving) {
                        pressed = false
                        composer.edit(it.text, base, it.selection.start, it.selection.end)
                    }
                },
                placeholder = { Text(hint) },
                leadingIcon = mark?.takeIf { it.encrypted }?.let { m -> { SendingLock(tr(m.text)) } },
                maxLines = 5,
                // A save under way takes the text as it went.
                readOnly = fieldReadOnly(saving),
                colors = TextFieldDefaults.colors(
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
                shape = MaterialTheme.shapes.large,
                modifier = Modifier
                    .weight(1f)
                    .focusRequester(focus)
                    .onFocusChanged { focused = it.isFocused }
                    // Before Tab's own meaning: with a row chosen it picks it.
                    .suggestKeys(suggestions, chosen, pick)
                    .ctrlEnter { submit() }
                    .tabLeaves()
                    .readerStop(composerFocus.stop)
                    .fieldHint(value.text, if (editing != null) str(R.string.room_composer_editing) else hint),
            )
            Spacer(Modifier.width(4.dp))
            Box(Modifier.onFocusChanged { onButton = it.hasFocus }) {
                if (editing == null) {
                    IconButton(onClick = { if (submit()) pressed = true }, enabled = state.canSend && !held) {
                        Icon(AppIcons.Send, contentDescription = str(R.string.room_composer_send))
                    }
                } else {
                    SaveButton(editing.saving, state.canSend && !held, onSave = { if (submit()) pressed = true })
                }
            }
        }
    }
}

/** The button of an edit; while its save runs it keeps its place and the focus ([SubmitRules]). */
@Composable
private fun SaveButton(saving: Boolean, enabled: Boolean, onSave: () -> Unit) {
    val label = str(R.string.room_composer_save)
    val busy = str(R.string.mobile_settings_saving)
    IconButton(
        onClick = { if (SubmitRules.takesTap(saving, enabled)) onSave() },
        enabled = SubmitRules.enabled(saving, enabled),
        modifier = Modifier.semantics { if (saving) stateDescription = busy },
    ) {
        if (saving) {
            CircularProgressIndicator(modifier = Modifier.clearAndSetSemantics { contentDescription = label }.size(22.dp), strokeWidth = 2.dp)
        } else {
            Icon(AppIcons.Check, contentDescription = label)
        }
    }
}

/** The line over the field: what is typed goes out unencrypted ([EncryptionRules.sendingMark]), or the room's keys load ([HeldLine]). */
@Composable
private fun SendingLine(said: String) {
    Text(
        said,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** The field's quiet lock where what is typed is sent encrypted, said by [description]. */
@Composable
private fun SendingLock(description: String) {
    Icon(AppIcons.Locked, contentDescription = description, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
}

/** A thread's "Also send to channel" box, named by [label] (a 48 dp row, the whole row toggles it). */
@Composable
private fun AlsoSendLine(session: RoomSession, label: String) {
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
        Text(label, style = MaterialTheme.typography.bodyMedium)
    }
}

/**
 * The same box beside the field (a low window with the keyboard up): a 48 dp toggle with its
 * label on one line, cut, at most about a third of the row.
 */
@Composable
private fun AlsoSendToggle(session: RoomSession, label: String) {
    val checked by session.alsoSend.checked.collectAsStateWithLifecycle()
    val third = LocalWindowLayout.current.widthDp.dp / 3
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
fun RoomTitle(core: AppCore, serverId: String, rid: String, state: RoomScreenState) {
    if (state !is RoomScreenState.Shown) return
    val row = state.row
    val session by core.session.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.key == OpenRoom(serverId, rid) }
    val header = RoomScreenRules.header(s?.timeline?.collectAsStateWithLifecycle()?.value)
    // A room opened from a target that the list lacks (a preview) has only its header.
    val kind = RowRules.kind(header?.kind ?: row?.kind ?: return)
    val name = header?.name ?: row?.name ?: return
    val presence: PresenceStatus? = if (header != null) header.dmStatus else row?.dmStatus
    val topic = header?.topic?.takeIf { it.isNotBlank() }
    // The avatar and the name are one target: the room's details.
    val detailsLabel = str(R.string.room_header_room_info)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .clickable(onClickLabel = detailsLabel, role = Role.Button) { core.openDetails(OpenRoom(serverId, rid)) }
            .semantics(mergeDescendants = true) { heading() }
            .heightIn(min = 48.dp),
    ) {
        Avatar(
            serverId,
            header?.avatarUrl ?: row?.avatarUrl,
            name,
            kind,
            36.dp,
            core.clock,
            presence = presence,
            // Without a topic the line under the name says it.
            presenceLabel = presence?.takeIf { topic != null }?.let { tr(RowRules.presenceText(it)) },
        )
        Spacer(Modifier.width(12.dp))
        Column(verticalArrangement = Arrangement.Center) {
            Text(
                name,
                maxLines = LargeFont.titleLines(LocalDensity.current.fontScale),
                overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.titleMedium,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    AppIcons.kind(kind),
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(fontDp(12.sp)),
                )
                Spacer(Modifier.width(4.dp))
                // The key of an end-to-end encrypted room (said as "Encrypted"), not where unencrypted text goes in or is asked about.
                if (header?.encryption?.marked == true) {
                    EncryptedRoomMark()
                    Spacer(Modifier.width(4.dp))
                }
                Text(
                    topic ?: presence?.let { tr(RowRules.presenceText(it)) } ?: tr(RowRules.kindText(kind)),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    // A topic is as long as its author likes.
                    maxLines = if (topic != null) 1 else LargeFont.titleLines(LocalDensity.current.fontScale),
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
        Text(info?.let { tr(it.title) } ?: "", maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })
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
