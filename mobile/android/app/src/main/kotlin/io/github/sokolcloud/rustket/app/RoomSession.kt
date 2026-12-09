package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.RoomFlows
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Room
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendOptions
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.WhoReacted
import java.time.ZoneId
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The calls the app makes on an open room: the facade's `Room` ([FfiRoomHandle]), a fake in tests. */
interface RoomHandle {
    fun setVisible(visible: Boolean)

    fun messageShown(id: String)

    suspend fun loadOlder(): Boolean

    /**
     * Sends [text] quoting the messages [quoting] (ids of sent rows of this room); the new row's id.
     * [alsoToRoom]: a thread's reply is shown in the room too (ignored on a room).
     */
    suspend fun send(text: String, quoting: List<String>, alsoToRoom: Boolean = false): String

    suspend fun retrySend(id: String)

    fun discard(id: String)

    suspend fun markRead(includeThreads: Boolean)

    /** The room's draft as the core keeps it (empty: none). */
    suspend fun draft(): String

    /** Sets the room's draft in the core (empty clears it); the room list's mark follows. */
    fun setDraft(text: String)

    /** What the user may do with message [id] now, in menu order (`message_actions`). */
    suspend fun messageActions(id: String): List<MessageAction>

    /** Sets ([on]) or removes the user's reaction [reaction] on message [id]. */
    suspend fun react(id: String, reaction: String, on: Boolean)

    suspend fun whoReacted(id: String): WhoReacted

    suspend fun messageLink(id: String): String

    /** The text the edit field of message [id] starts with. */
    suspend fun editSource(id: String): String

    suspend fun edit(id: String, text: String)

    suspend fun deleteMessage(id: String)

    /** Follows ([follow] true) or unfollows the thread of message [id] (a parent's or a reply's id, or a thread's own). */
    suspend fun followThread(id: String, follow: Boolean)

    /** Opens the room's thread list of [filter] and [text] (`Room.thread_list`). */
    suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle

    /** Ends the handle: no callback starts afterwards; releases the object. */
    fun detach()
}

class FfiRoomHandle(private val room: Room) : RoomHandle {
    override fun setVisible(visible: Boolean) = room.setVisible(visible)

    override fun messageShown(id: String) = room.messageShown(id)

    override suspend fun loadOlder(): Boolean = room.loadOlder()

    override suspend fun send(text: String, quoting: List<String>, alsoToRoom: Boolean): String =
        room.send(text, SendOptions(quoting = quoting, alsoToRoom = alsoToRoom))

    override suspend fun retrySend(id: String) = room.retrySend(id)

    override fun discard(id: String) = room.discard(id)

    override suspend fun markRead(includeThreads: Boolean) = room.markRead(includeThreads)

    override suspend fun draft(): String = room.draft()

    override fun setDraft(text: String) = room.setDraft(text)

    override suspend fun messageActions(id: String): List<MessageAction> = room.messageActions(id)

    override suspend fun react(id: String, reaction: String, on: Boolean) = room.react(id, reaction, on)

    override suspend fun whoReacted(id: String): WhoReacted = room.whoReacted(id)

    override suspend fun messageLink(id: String): String = room.messageLink(id)

    override suspend fun editSource(id: String): String = room.editSource(id)

    override suspend fun edit(id: String, text: String) = room.edit(id, text)

    override suspend fun deleteMessage(id: String) = room.deleteMessage(id)

    override suspend fun followThread(id: String, follow: Boolean) = room.followThread(id, follow)

    override suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle =
        FfiThreadListHandle(room.threadList(filter, text, observer))

    override fun detach() {
        room.detach()
        room.close()
    }
}

/** Where an open room is. */
sealed interface RoomPhase {
    /** Waiting for the handle (or for the room list that says the room exists). */
    data object Opening : RoomPhase

    data object Open : RoomPhase

    /** The facade ended the room (`on_closed`), or it could not be opened: the screen leaves. */
    data class Closed(val why: LocalizedText) : RoomPhase
}

/** Where the list is asked to go. */
sealed interface ScrollTarget {
    /**
     * The row of message [id] at the top (the divider above it when it has one). [newViewing]:
     * a jump elsewhere in the room (a quote's message), so that the rows seen before it never
     * bracket the rows passed over ([RoomSession.beginJump]).
     */
    data class Row(val id: String, val newViewing: Boolean = false) : ScrollTarget

    /** The oldest loaded line at the top. */
    data object Oldest : ScrollTarget

    /** The newest message (the user's own, just sent). */
    data object Bottom : ScrollTarget
}

/** A request to scroll ([seq] tells two requests for one target apart). */
data class ScrollRequest(val target: ScrollTarget, val seq: Long)

/**
 * The room's account as a room session watches it: connected (`Connection.Online`) and its
 * sync idle (`SyncStatus.Idle`).
 */
data class AccountLink(val online: Boolean, val syncIdle: Boolean = true)

/**
 * When the rows on screen are reported again for a new viewing of the facade's. The facade
 * starts it at a reconnect's resync, in the same turn as the sync it starts, and publishes a
 * thread's snapshot only when its content changed: so the rows are reported again as soon as
 * the sync is idle again while the account is online ([reportNow]); and, as before, at the next
 * snapshot after the account came back online ([reconnected]).
 */
object ReconnectRules {
    /** The account came back online after it was not. */
    fun reconnected(before: AccountLink?, now: AccountLink): Boolean = before != null && now.online && !before.online

    /** The sync came back to idle after it was not, while online: report the rows on screen now. */
    fun reportNow(before: AccountLink?, now: AccountLink): Boolean =
        before != null && now.online && now.syncIdle && !before.syncIdle
}

/**
 * One room on screen: its `Room` handle, held from [start] until [close] (one handle per
 * room screen, across rotations: the session lives in [AppCore], not in the composition), its
 * timeline as a [TimelineView], its visibility and what it reports as shown.
 *
 * Visibility: the room is visible (`set_visible(true)`) only while the screen says it is on
 * screen ([screen]: [RoomPresence]) and the handle is open; it goes hidden at once otherwise.
 * Each time it becomes visible [viewing] grows and the screen lays out again: only rows laid
 * out then are reported. Reports go only through a visible handle ([ShownReporter]); an
 * app-made jump ([beginJump], [endJump]) starts a new viewing, and after a reconnect the rows
 * on screen are reported again. A thread's session reports as a room's (the parent included):
 * the facade marks the thread read by itself once its newest reply was reported; the app never
 * calls `mark_read` on a thread. [screen], [layout],
 * [layoutGone], [pageIfNeeded] and the jump calls come from the main thread; the facade's
 * synchronous calls (`set_visible`, `message_shown`, `discard`) only queue a command and never
 * wait, and they are made under [lock], which [close] takes before it releases the handle.
 * Everything else runs on [scope] (the session's, ended by [close]) or, for a send, on
 * [appScope], so that leaving the room never cancels a send's answer.
 */
class RoomSession(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val appScope: CoroutineScope,
    private val open: suspend (RoomObserver) -> RoomHandle,
    private val zone: () -> ZoneId,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    /** What is typed in this room; the core's draft follows it (the room list's mark). */
    val composer: Composer = Composer(),
    /** How long typing pauses before the core's draft follows the field. */
    private val draftPauseMs: Long = DRAFT_PAUSE_MS,
    /** The signed-in user's name, whose mentions stand out. */
    private val me: () -> String? = { null },
    /** A thread's first move ([ThreadFocus]); a room's is [ThreadFocus.None]. */
    focus: ThreadFocus = ThreadFocus.None,
    /** Opens thread [tmid] of this room by its message [id] (a room's session only). */
    private val onOpenThread: (id: String, tmid: String, focus: ThreadFocus) -> Unit = { _, _, _ -> },
    /** A monotonic clock in milliseconds (the app's [AppCore.clock]): the menu's arming. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Set on a thread's session: [open] opens the thread, and leaving cancels an open still under way. */
    val thread: OpenThread? = null,
    /**
     * The room's account, connected and syncing, as it changes: after a reconnect the facade
     * starts a new viewing, so the rows on screen are reported again ([ReconnectRules]).
     */
    private val online: Flow<AccountLink> = emptyFlow(),
) {
    private val flows = RoomFlows()
    private val lock = Any()
    private var handle: RoomHandle? = null
    private var closed = false
    private var wanted = false
    private var applied = false
    private var epoch: ULong? = null
    private var onScreen: Set<String> = emptySet()
    private var drawnDivider: String? = null
    private var list: ListMemory? = null
    private val reporter = ShownReporter { id -> handle?.messageShown(id) }
    private val trigger = PagingTrigger()
    private val phaseFlow = MutableStateFlow<RoomPhase>(RoomPhase.Opening)
    private val viewFlow = MutableStateFlow(TimelineView.EMPTY)
    private val scrollFlow = MutableStateFlow<ScrollRequest?>(null)
    private val retryingFlow = MutableStateFlow<Set<String>>(emptySet())
    /** The reading state of the latest timeline ([noteReading]); null before the first. */
    private var reading: RoomReading? = null
    /**
     * Whether the room's short wait (catching up, asking the server) lasted
     * ([UnreadBarRules.waitMs]), or began while the bar was on screen: the bar shows it. Goes
     * into the view ([TimelineView.waitedLong]) with the view of the state it belongs to.
     */
    private var waitedLong = false
    private var waitJob: Job? = null
    /** The core's draft as last set from here (or read); null until either. */
    private var draftCore: String? = null
    private val visibleFlow = MutableStateFlow(false)
    private val viewingFlow = MutableStateFlow(0L)
    private val highlightFlow = MutableStateFlow<String?>(null)
    private var jump: Job? = null
    private var highlightJob: Job? = null
    private var seq = 0L
    /**
     * The reply a thread opened at ([ThreadFocus.Row]) while the list has not gone to it: no row
     * is reported meanwhile (the reporter is paused from the start), so that the newest replies
     * laid out first never count as seen ([focusReply]).
     */
    private var focusRow: String? = (focus as? ThreadFocus.Row)?.id
    private var focusRequest: ScrollRequest? = null
    private var focusJob: Job? = null
    private var focusComposer = focus == ThreadFocus.Composer
    /** A reconnect was seen: the rows on screen are reported again after the next snapshot. */
    private var reconnected = false

    init {
        if (focusRow != null) reporter.pause()
    }

    /** A thread's "Also send to channel" box. */
    val alsoSend = AlsoSendBox()

    /** What the user does with a message: the menu, reactions, who reacted, edit, delete, the link. */
    val actions = MessageActions(
        scope = scope,
        appScope = appScope,
        handle = { synchronized(lock) { handle.takeUnless { closed } } },
        composer = composer,
        post = { t -> if (!synchronized(lock) { closed }) post(t) },
        log = log,
        send = { flows.timeline.value?.header?.send },
        clock = clock,
    )

    /** Each row's model by id with the revision and user name it was built for; only the view builder uses it. */
    private val models = HashMap<String, Triple<ULong, String?, MessageModel>>()

    val phase: StateFlow<RoomPhase> = phaseFlow.asStateFlow()

    /** The latest timeline; null until the room is open. */
    val timeline: StateFlow<TimelineSnapshot?> get() = flows.timeline

    /**
     * The list as drawn, computed off the main thread, with the unread bar's inputs judged
     * against it ([TimelineView.bar]): one value, so that no frame mixes two states.
     */
    val view: StateFlow<TimelineView> = viewFlow.asStateFlow()

    /** Where the list is asked to go; consumed by the screen ([scrolled]). */
    val scroll: StateFlow<ScrollRequest?> = scrollFlow.asStateFlow()

    /** Failed messages whose retry has not answered yet (their button is off). */
    val retrying: StateFlow<Set<String>> = retryingFlow.asStateFlow()

    /** Whether the room is visible to the facade now. */
    val visible: StateFlow<Boolean> = visibleFlow.asStateFlow()

    /**
     * Grows each time the room becomes visible, and when the rows on screen are to be reported
     * again (a reconnect, a reply's focus that ended without a jump): the screen reports what is
     * on screen then.
     */
    val viewing: StateFlow<Long> = viewingFlow.asStateFlow()

    /** The row a jump went to, marked for a moment (as the desktop marks it). */
    val highlight: StateFlow<String?> = highlightFlow.asStateFlow()

    /** Opens the handle; [ready] waits until the room can be opened (its account's list knows it). */
    fun start(ready: suspend () -> Boolean) {
        scope.launch {
            if (!ready()) return@launch
            // A room's open runs to its end even when the room is left meanwhile: a handle it
            // brings is then detached at once rather than left behind. A thread's open (up to a
            // minute) ends with the session: Kotlin's cancellation leaves nothing open.
            if (thread != null) openHandle() else appScope.launch { openHandle() }
        }
        scope.launch {
            flows.closedReason.filterNotNull().first().let { reason ->
                phaseFlow.value = RoomPhase.Closed(closedText(reason))
            }
        }
        scope.launch {
            flows.timeline.filterNotNull().conflate().collect { snapshot ->
                val divider = synchronized(lock) {
                    val same = epoch == snapshot.epoch
                    if (epoch != null && !same) {
                        // A new timeline: nothing reported for the old one counts, nothing is
                        // reported again until the new list is laid out.
                        reporter.newEpoch()
                        onScreen = emptySet()
                    }
                    epoch = snapshot.epoch
                    drawnDivider = DividerRules.drawn(snapshot, drawnDivider, same)
                    // Judged on the view on screen, before the new one replaces it.
                    noteReading(snapshot.reading, barShown = viewFlow.value.bar(null, applied) != null)
                    drawnDivider
                }
                val built = TimelineView.of(snapshot, zone(), divider = divider, model = model(snapshot))
                // The bar's inputs as they are now, for the new view: what is on screen and
                // the wait go to the screen in the same value as the state they were judged by.
                synchronized(lock) {
                    viewFlow.value = withBar(built, waitedLong)
                    if (thread != null) alsoSend.observe(snapshot.thread?.alsoSendDefault)
                    if (reconnected) {
                        reconnected = false
                        reportAgain()
                    }
                }
            }
        }
        scope.launch {
            var before: AccountLink? = null
            online.distinctUntilChanged().collect { now ->
                synchronized(lock) {
                    // Back online after it was not: the facade's viewing starts over.
                    if (ReconnectRules.reconnected(before, now)) reconnected = true
                    // Its sync is over: the new viewing has begun, and nothing may change in a thread.
                    if (ReconnectRules.reportNow(before, now)) reportAgain()
                }
                before = now
            }
        }
    }

    /**
     * Under [lock]: the rows on screen are reported again, as for a new viewing of the facade's
     * (a reconnect), once the screen lays out the view now drawn ([viewing] grows).
     */
    private fun reportAgain() {
        if (!applied || closed) return
        reporter.layoutGone()
        viewingFlow.value += 1
    }

    /**
     * The model of each row of [snapshot] ([MessageModels]), built again only for rows whose
     * revision (or the user's name) changed; rows no longer there are forgotten. Off the main
     * thread, on the view builder's coroutine.
     */
    private fun model(snapshot: TimelineSnapshot): (MessageRow) -> MessageModel {
        val name = me()
        val ids = snapshot.rows.mapTo(HashSet(snapshot.rows.size + 1)) { it.id }
        snapshot.thread?.parent?.let { ids += it.id }
        models.keys.retainAll(ids)
        return { row ->
            val kept = models[row.id]
            if (kept != null && kept.first == row.revision && kept.second == name) {
                kept.third
            } else {
                MessageModels.of(row, name).also { models[row.id] = Triple(row.revision, name, it) }
            }
        }
    }

    /**
     * Under [lock]: the room's reading state is [next] ([barShown]: the bar was on screen before
     * it). A short wait counts as lasted at once when the bar was on screen (a bar that shows
     * stays while its reason changes, such as a catch-up at every reconnect); otherwise only
     * after [UnreadBarRules.waitMs] in it. The view on screen keeps its own value until the
     * view of [next] replaces it, so that the end of a wait never takes a bar away early.
     */
    private fun noteReading(next: RoomReading, barShown: Boolean) {
        if (next == reading) return
        reading = next
        waitJob?.cancel()
        waitJob = null
        val short = UnreadBarRules.shortWait(next)
        waitedLong = short && barShown
        if (short && !barShown) {
            waitJob = scope.launch {
                delay(UnreadBarRules.waitMs(next))
                synchronized(lock) {
                    if (reading == next) {
                        waitedLong = true
                        viewFlow.value = withBar(viewFlow.value, true)
                    }
                }
            }
        }
    }

    /**
     * Under [lock]: [view] with the bar's inputs judged against its own snapshot and the rows
     * on screen now, and [waited] ([TimelineView.waitedLong]); [view] itself when nothing
     * changes.
     */
    private fun withBar(view: TimelineView, waited: Boolean): TimelineView {
        val below = UnreadBarRules.firstBelow(view.snapshot, onScreen)
        val shown = UnreadBarRules.firstShown(view.snapshot, onScreen)
        if (below == view.firstBelow && shown == view.firstShown && waited == view.waitedLong) return view
        return view.copy(firstBelow = below, firstShown = shown, waitedLong = waited)
    }

    private suspend fun openHandle() {
        if (synchronized(lock) { closed }) return
        val h = try {
            open(flows)
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("room open failed: ${e.javaClass.simpleName}")
            phaseFlow.value = RoomPhase.Closed(openFailure(ErrorText.info(e).kind, e))
            return
        }
        val keep = synchronized(lock) {
            if (closed) {
                false
            } else {
                handle = h
                applyVisible()
                true
            }
        }
        if (keep) {
            phaseFlow.value = RoomPhase.Open
            followDraft(h)
            focusRow?.let { focusReply(h, it) }
        } else {
            h.detach()
        }
    }

    /**
     * The core's draft of the room comes into an empty field (typed on another screen of this
     * process, or set by a restore), then the core's draft follows the field: the room list
     * shows its mark. Each change recomputes the room list, so the field's text goes to the core
     * when typing pauses ([draftPauseMs]), when the room is hidden (left, another screen over
     * it, the app in the background: [screen]) and when the session ends ([close]); an emptied
     * field (a send, cleared by hand) at once.
     */
    private fun followDraft(h: RoomHandle) {
        scope.launch {
            val kept = try {
                h.draft()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("draft not read: ${e.javaClass.simpleName}")
                ""
            }
            if (kept.isNotEmpty()) composer.restore(kept)
            synchronized(lock) { if (draftCore == null) draftCore = kept }
            // The draft, never a message's text being edited (it waits aside then).
            composer.state.map { it.draftText }.distinctUntilChanged().collectLatest { text ->
                if (text.isNotEmpty()) delay(draftPauseMs)
                // Only the text this waited for: a newer one is on its way here with its own pause.
                synchronized(lock) { if (composer.state.value.draftText == text) flushDraft() }
            }
        }
    }

    /**
     * Under [lock]: the field's text goes to the core's draft now, if it differs. Before the
     * core's draft was read an empty field sends nothing (it would clear a draft it never saw);
     * a field with text wins over it anyway.
     */
    private fun flushDraft() {
        val core = draftCore
        val text = composer.state.value.draftText
        if (closed || text == core || core == null && text.isEmpty()) return
        draftCore = text
        handle?.setDraft(text)
    }

    private fun openFailure(kind: ErrorKind, e: FfiException): LocalizedText = when {
        kind == ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
        kind == ErrorKind.NotSignedIn -> text("mobile.room.closed_signed_out")
        // A thread's refusal is its own sentence ("This message no longer exists.").
        thread != null -> ErrorText.room(e)
        else -> text("mobile.room.open_failed", "error" to ErrorText.room(e))
    }

    private fun closedText(reason: RoomClosedReason): LocalizedText = when (reason) {
        RoomClosedReason.GONE -> text("mobile.room.closed_gone")
        RoomClosedReason.SIGNED_OUT -> text("mobile.room.closed_signed_out")
        RoomClosedReason.THREAD_GONE -> ThreadRules.gone()
    }

    /** Under [lock]: tells the facade when the wanted visibility differs from what it was told. */
    private fun applyVisible() {
        val target = wanted && handle != null && !closed
        if (target == applied) return
        applied = target
        handle?.setVisible(target)
        reporter.shown(target)
        visibleFlow.value = target
        if (target) viewingFlow.value += 1
    }

    /**
     * Under [lock]: the view on screen with where its first unread row is against the rows on
     * screen now; its [TimelineView.waitedLong] stays (only the view of a new state changes it).
     */
    private fun noteFirstBelow() {
        viewFlow.value = withBar(viewFlow.value, viewFlow.value.waitedLong)
    }

    /** The room screen is on screen (on top, resumed, focused, uncovered) or not. Main thread. */
    fun screen(onScreen: Boolean) = synchronized(lock) {
        wanted = onScreen
        if (!onScreen) flushDraft()
        applyVisible()
    }

    /** The message rows settled on screen now, laid out from the view of [epoch]. Main thread. */
    fun layout(rows: List<OnScreen>, epoch: ULong) = synchronized(lock) {
        // A list still drawn from the timeline before a new one is no report about the new one.
        if (closed || epoch != this.epoch) return@synchronized
        onScreen = rows.mapTo(HashSet()) { it.id }
        reporter.layout(rows)
        noteFirstBelow()
    }

    /**
     * What the list of timeline [epoch] keeps between compositions (a rotation, another screen
     * over the room): plain data that goes with the session; a new timeline starts afresh.
     * Main thread.
     */
    fun listMemory(epoch: ULong): ListMemory = list?.takeIf { it.epoch == epoch } ?: ListMemory(epoch).also { list = it }

    /** The list that reported left the composition (a rotation, leaving the screen, a new timeline). */
    fun layoutGone() = synchronized(lock) {
        reporter.layoutGone()
        onScreen = emptySet()
    }

    /**
     * An app-made jump is about to move the list (to the bottom): until [endJump], what the
     * list lays out is not reported, and the rows passed over are never counted as seen.
     */
    fun beginJump() = synchronized(lock) {
        reporter.pause()
    }

    /**
     * The jump of [beginJump] ended with [rows] on screen (null when it did not end on a
     * layout): a new viewing starts with them, for the facade too (hidden and shown again:
     * the range of what was seen restarts, as when the room becomes visible again).
     */
    fun endJump(rows: List<OnScreen>?, epoch: ULong) = synchronized(lock) {
        if (closed) return@synchronized
        // A jump ends a reply's focus: the list went to it, or the user went elsewhere.
        endFocus(restart = false)
        if (applied) {
            handle?.setVisible(false)
            handle?.setVisible(true)
        }
        val fresh = rows?.takeIf { epoch == this.epoch }
        onScreen = fresh?.mapTo(HashSet()) { it.id } ?: emptySet()
        reporter.restart(fresh)
        noteFirstBelow()
    }

    /**
     * The top of the list is on screen ([topVisible]) in the view drawn from [drawn]: asks for
     * older messages once per reach. Judged against what is drawn: a page that arrived but is
     * not drawn yet asks nothing more.
     */
    fun pageIfNeeded(topVisible: Boolean, drawn: TimelineSnapshot?) {
        val snapshot = drawn ?: return
        if (synchronized(lock) { closed || handle == null }) return
        if (trigger.shouldLoad(snapshot, topVisible)) loadOlder()
    }

    /** "Retry" under a failed page; also the trigger's call. */
    fun loadOlder() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        scope.launch {
            try {
                h.loadOlder()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The timeline shows a failure (`history_error`); a released handle has nothing to show.
                log("load older failed: ${e.javaClass.simpleName}")
            }
        }
    }

    /**
     * Sends what [composer] holds (its text and quotes), if the room allows it ([send]). A quote
     * of a message above the loaded pages (kept across leaving the room or a restart) first
     * loads older pages until it is a row ([loadQuoted]): the facade quotes only those.
     */
    fun send(composer: Composer, send: SendAvailability) {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        val out = composer.begin(send) ?: return
        val alsoToRoom = thread != null && alsoSend.checked.value
        appScope.launch {
            try {
                try {
                    loadQuoted(h, out.quoting)
                } finally {
                    composer.lookingUp(false)
                }
                h.send(out.text, out.quoting, alsoToRoom)
                composer.sent()
                if (thread != null) alsoSend.sent(flows.timeline.value?.thread?.alsoSendDefault)
                // The own message, also when the list was scrolled up (as the desktop).
                request(ScrollTarget.Bottom)
            } catch (e: CancellationException) {
                // Not known to be refused: only that it was not sent.
                composer.refused(text("room_timeline.not_sent"))
                throw e
            } catch (e: FfiException) {
                log("send refused: ${e.javaClass.simpleName}")
                val now = flows.timeline.value
                composer.refused(
                    SendText.failure(
                        e,
                        now?.header?.send,
                        quoting = out.quoting.isNotEmpty(),
                        quoteNotLoaded = QuoteRules.notLoaded(now, out.quoting),
                    ),
                )
            } catch (e: Exception) {
                // The handle was released meanwhile (the room left or closed) or the call failed
                // otherwise: the text goes back into the field.
                log("send failed: ${e.javaClass.simpleName}")
                composer.refused(text("room_timeline.not_sent"))
            }
        }
    }

    /**
     * Loads older pages while a quoted message of [ids] may be above them ([QuoteRules.needsOlder]),
     * at most [JumpRules.MAX_PAGES], each time waiting for the page; stops at a failure, the
     * start of the room or the room left (the facade then says what it quotes).
     */
    private suspend fun loadQuoted(h: RoomHandle, ids: List<String>) {
        if (ids.isEmpty()) return
        var pages = 0
        while (true) {
            if (synchronized(lock) { closed }) return
            // A page under way (the list reached its top) first comes in.
            val snapshot = withTimeoutOrNull(PAGE_WAIT_MS) {
                flows.timeline.first { it == null || !it.loadingBefore }
            } ?: return
            if (!QuoteRules.needsOlder(snapshot, ids) || ++pages > JumpRules.MAX_PAGES) return
            // The composer says that the send waits for the pages (cleared by the caller).
            composer.lookingUp(true)
            val loaded = try {
                h.loadOlder()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("quote: load older failed: ${e.javaClass.simpleName}")
                return
            }
            // No page came: the facade says what it quotes as things are.
            withTimeoutOrNull(if (loaded) PAGE_WAIT_MS else BUSY_WAIT_MS) {
                flows.timeline.first { it != null && JumpRules.moved(snapshot, it) }
            } ?: return
        }
    }

    /** "Retry" of a failed message; one retry per message at a time. */
    fun retrySend(id: String) {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        var taken = false
        retryingFlow.update { if (id in it) it else it + id.also { taken = true } }
        if (!taken) return
        appScope.launch {
            try {
                h.retrySend(id)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("retry refused: ${e.javaClass.simpleName}")
                // A row that went out meanwhile (no longer failed) has nothing to say.
                if (RetryRules.stillFailed(flows.timeline.value, id)) post(SendText.failure(e, flows.timeline.value?.header?.send))
            } catch (e: Exception) {
                log("retry failed: ${e.javaClass.simpleName}")
            } finally {
                retryingFlow.update { it - id }
            }
        }
    }

    /** "Discard" of a failed message. */
    fun discard(id: String) = synchronized(lock) {
        if (!closed) handle?.discard(id)
    }

    /**
     * "Mark read" of the unread bar. Without threads, as the desktop's bar: the phone cannot
     * show them, and nothing not on screen is marked read. The facade then waits for nothing
     * until the room's last seen time changes, and says so (`reading`): the bar goes.
     */
    fun markRead() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        scope.launch {
            try {
                h.markRead(false)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("mark read failed: ${e.javaClass.simpleName}")
                // A released handle (the room left meanwhile) has nothing to say.
                if (e is FfiException) post(ErrorText.room(e))
            }
        }
    }

    /**
     * "Jump to the first unread": loads older pages while the first unread may be older than
     * them (`OlderMessages`, the guide's row (b)), each time waiting for the page to arrive,
     * then asks the list to show the facade's first unread row (or the oldest row when it names
     * none). One jump at a time; [cancelJump] (the user scrolls) ends it.
     */
    fun jumpToFirstUnread() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        if (jump?.isActive == true) return
        jump = scope.launch {
            var pages = 0
            while (true) {
                // No page in flight, and the first page in (or failed: the jump then shows what there is).
                val snapshot = flows.timeline.first {
                    it != null && !it.loadingBefore && (it.firstPageLoaded || it.historyError != null)
                } ?: return@launch
                when (val step = JumpRules.next(snapshot)) {
                    is JumpStep.ScrollTo -> {
                        request(ScrollTarget.Row(step.id))
                        return@launch
                    }
                    JumpStep.Oldest -> {
                        request(ScrollTarget.Oldest)
                        return@launch
                    }
                    JumpStep.LoadOlder -> {
                        if (++pages > JumpRules.MAX_PAGES) return@launch
                        val loaded = try {
                            h.loadOlder()
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            log("jump: load older failed: ${e.javaClass.simpleName}")
                            return@launch
                        }
                        // The page's timeline may reach the observer after the call returned;
                        // `false`: a page was loading already, or the start was reached.
                        val changed = withTimeoutOrNull(if (loaded) PAGE_WAIT_MS else BUSY_WAIT_MS) {
                            flows.timeline.first { it != null && JumpRules.moved(snapshot, it) }
                        }
                        if (changed == null && !loaded) return@launch
                    }
                }
            }
        }
    }

    /**
     * A tap on a quote of message [id]: the list goes to its row when it is a row of the
     * timeline on screen ([QuoteRules]), as a new viewing, and marks it; otherwise nothing.
     */
    fun goToQuoted(id: String) {
        if (QuoteRules.target(id, viewFlow.value) == null) return
        request(ScrollTarget.Row(id, newViewing = true))
    }

    /** The user scrolls: a jump still paging stops. */
    fun cancelJump() {
        jump?.cancel()
    }

    private fun request(target: ScrollTarget) = synchronized(lock) {
        if (closed) return@synchronized
        // A request of its own replaces the focused reply's: that focus ends here.
        if (focusRequest != null) endFocus(restart = true)
        scrollFlow.value = ScrollRequest(target, ++seq)
    }

    /** The screen scrolled where [request] asked (or gave up); a jump to a row marks it for a moment. */
    fun scrolled(request: ScrollRequest, reached: Boolean = true) {
        if (!scrollFlow.compareAndSet(request, null)) return
        // The list could not go to the focused reply: it shows the newest replies, reported now.
        if (!reached) synchronized(lock) { if (request == focusRequest) endFocus(restart = true) }
        val target = request.target as? ScrollTarget.Row ?: return
        if (!reached) return
        highlightJob?.cancel()
        highlightFlow.value = target.id
        highlightJob = scope.launch {
            delay(HIGHLIGHT_MS)
            highlightFlow.compareAndSet(target.id, null)
        }
    }

    /** Opens thread [tmid] of this room by its message [id] ("Reply in thread", a summary, "Replied in a thread", the button). */
    fun openThread(id: String, tmid: String, focus: ThreadFocus) = onOpenThread(id, tmid, focus)

    /**
     * What opens the room's thread lists, once the room's handle is open (a room's session
     * only); throws `UnknownRoom` when it will not be (the room could not be opened, or left).
     */
    suspend fun listOpener(): ThreadListOpener {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: throw FfiException.UnknownRoom()
        return ThreadListOpener { filter, text, observer -> h.threadList(filter, text, observer) }
    }

    /** The thread's bell (a thread's session only): follows ([on]) or unfollows it, by its own id. */
    fun followThread(on: Boolean) {
        val tmid = flows.timeline.value?.thread?.tmid ?: thread?.tmid ?: return
        actions.follow(tmid, tmid, on)
    }

    /** "Reply in thread" opened this thread: true once, when the composer should take the focus. */
    fun takeComposerFocus(): Boolean = synchronized(lock) { focusComposer.also { focusComposer = false } }

    /**
     * A thread opened at reply [id] ([ThreadFocus.Row]): once the first page is in, older pages
     * are loaded while the reply is not among the rows and the thread has older replies, each
     * time waiting for the page; then the list is asked to go to it as a new viewing (its
     * [endJump] ends the focus). A failed page (a rate limit included), the start of the thread
     * without the reply, [JumpRules.MAX_PAGES] pages or the user taking the list ([cancelJump])
     * end the focus where the list is, at the newest replies: rows are reported from then on.
     */
    private fun focusReply(h: RoomHandle, id: String) {
        val job = scope.launch {
            var found = false
            try {
                found = pageTo(h, id)
            } finally {
                if (!found) synchronized(lock) { endFocus(restart = true) }
            }
        }
        synchronized(lock) {
            if (focusRow == null) {
                job.cancel()
                return
            }
            focusJob = job
            // The user taking the list ([cancelJump]) ends it.
            jump = job
        }
    }

    /** Pages until reply [id] is a row and asks the list to go there; false when it ends without. */
    private suspend fun pageTo(h: RoomHandle, id: String): Boolean {
        var pages = 0
        while (true) {
            val snapshot = flows.timeline.first {
                it != null && !it.loadingBefore && (it.firstPageLoaded || it.historyError != null)
            } ?: return false
            if (snapshot.rows.any { it.id == id }) {
                return synchronized(lock) {
                    if (closed || focusRow != id) return@synchronized false
                    val r = ScrollRequest(ScrollTarget.Row(id, newViewing = true), ++seq)
                    focusRequest = r
                    scrollFlow.value = r
                    true
                }
            }
            if (snapshot.historyError != null || !snapshot.hasMoreBefore || ++pages > JumpRules.MAX_PAGES) return false
            val loaded = try {
                h.loadOlder()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("focus: load older failed: ${e.javaClass.simpleName}")
                return false
            }
            val changed = withTimeoutOrNull(if (loaded) PAGE_WAIT_MS else BUSY_WAIT_MS) {
                flows.timeline.first { it != null && JumpRules.moved(snapshot, it) }
            }
            if (changed == null && !loaded) return false
        }
    }

    /**
     * Under [lock]: a reply's focus ends; [restart]: without a jump of the list (the reply not
     * found, or the list could not go to it), so the rows on screen are reported from now on.
     */
    private fun endFocus(restart: Boolean) {
        if (focusRow == null) return
        focusRow = null
        focusRequest = null
        focusJob?.cancel()
        focusJob = null
        if (!restart || closed) return
        reporter.restart(null)
        // The screen lays out again and reports what is on screen.
        if (applied) viewingFlow.value += 1
    }

    /** Whether a reply's focus still holds the reports back (for tests). */
    internal val focusing: Boolean get() = synchronized(lock) { focusRow != null }

    /** Ends the handle (once) and the session's work. */
    fun close() {
        val h = synchronized(lock) {
            if (closed) return
            // The room is left: an unchanged edit goes with it, a changed one waits in the room's
            // composer (left by a link or a notification, nobody was asked); what was typed goes
            // to the core now.
            if (!EditRules.keptOnLeave(composer.state.value)) composer.cancelEdit()
            flushDraft()
            closed = true
            applied = false
            visibleFlow.value = false
            handle.also { handle = null }
        }
        actions.close()
        h?.detach()
        scope.cancel()
    }

    private companion object {
        const val PAGE_WAIT_MS = 10_000L
        const val BUSY_WAIT_MS = 2_000L
        const val HIGHLIGHT_MS = 2_000L
        const val DRAFT_PAUSE_MS = 500L
    }
}

/** Whether a failed row still is. */
object RetryRules {
    fun stillFailed(snapshot: TimelineSnapshot?, id: String): Boolean =
        snapshot?.rows?.firstOrNull { it.id == id }?.delivery is Delivery.Failed
}
