package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.RoomFlows
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Room
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.time.ZoneId
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The calls the app makes on an open room: the facade's `Room` ([FfiRoomHandle]), a fake in tests. */
interface RoomHandle {
    fun setVisible(visible: Boolean)

    fun messageShown(id: String)

    suspend fun loadOlder(): Boolean

    suspend fun sendText(text: String): String

    suspend fun retrySend(id: String)

    fun discard(id: String)

    suspend fun markRead(includeThreads: Boolean)

    /** Ends the handle: no callback starts afterwards; releases the object. */
    fun detach()
}

class FfiRoomHandle(private val room: Room) : RoomHandle {
    override fun setVisible(visible: Boolean) = room.setVisible(visible)

    override fun messageShown(id: String) = room.messageShown(id)

    override suspend fun loadOlder(): Boolean = room.loadOlder()

    override suspend fun sendText(text: String): String = room.sendText(text)

    override suspend fun retrySend(id: String) = room.retrySend(id)

    override fun discard(id: String) = room.discard(id)

    override suspend fun markRead(includeThreads: Boolean) = room.markRead(includeThreads)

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
    /** The row of message [id] at the top (the divider above it when it has one). */
    data class Row(val id: String) : ScrollTarget

    /** The oldest loaded line at the top. */
    data object Oldest : ScrollTarget

    /** The newest message (the user's own, just sent). */
    data object Bottom : ScrollTarget
}

/** A request to scroll ([seq] tells two requests for one target apart). */
data class ScrollRequest(val target: ScrollTarget, val seq: Long)

/**
 * One room on screen: its `Room` handle, held from [start] until [close] (one handle per
 * room screen, across rotations: the session lives in [AppCore], not in the composition), its
 * timeline as a [TimelineView], its visibility and what it reports as shown.
 *
 * Visibility: the room is visible (`set_visible(true)`) only while the screen says it is on
 * screen ([screen]: [RoomPresence]) and the handle is open; it goes hidden at once otherwise.
 * Each time it becomes visible [viewing] grows and the screen lays out again: only rows laid
 * out then are reported. Reports go only through a visible handle ([ShownReporter]); an
 * app-made jump ([beginJump], [endJump]) starts a new viewing. [screen], [layout],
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
) {
    private val flows = RoomFlows()
    private val lock = Any()
    private var handle: RoomHandle? = null
    private var closed = false
    private var wanted = false
    private var applied = false
    private var epoch: ULong? = null
    private var onScreen: Set<String> = emptySet()
    private var markedAt: MarkPoint? = null
    private var drawnDivider: String? = null
    private var list: ListMemory? = null
    private val reporter = ShownReporter { id -> handle?.messageShown(id) }
    private val trigger = PagingTrigger()
    private val phaseFlow = MutableStateFlow<RoomPhase>(RoomPhase.Opening)
    private val viewFlow = MutableStateFlow(TimelineView.EMPTY)
    private val scrollFlow = MutableStateFlow<ScrollRequest?>(null)
    private val retryingFlow = MutableStateFlow<Set<String>>(emptySet())
    private val dismissedFlow = MutableStateFlow<Dismissal?>(null)
    private val firstUnreadFlow = MutableStateFlow(FirstUnread(null, false))
    private val dividerSeenFlow = MutableStateFlow(false)
    private val dividerBelowFlow = MutableStateFlow(false)
    private val visibleFlow = MutableStateFlow(false)
    private val viewingFlow = MutableStateFlow(0L)
    private val highlightFlow = MutableStateFlow<String?>(null)
    private var jump: Job? = null
    private var highlightJob: Job? = null
    private var seq = 0L

    val phase: StateFlow<RoomPhase> = phaseFlow.asStateFlow()

    /** The latest timeline; null until the room is open. */
    val timeline: StateFlow<TimelineSnapshot?> get() = flows.timeline

    /** The list as drawn, computed off the main thread. */
    val view: StateFlow<TimelineView> = viewFlow.asStateFlow()

    /** Where the list is asked to go; consumed by the screen ([scrolled]). */
    val scroll: StateFlow<ScrollRequest?> = scrollFlow.asStateFlow()

    /** Failed messages whose retry has not answered yet (their button is off). */
    val retrying: StateFlow<Set<String>> = retryingFlow.asStateFlow()

    /** "Mark read" asked: the bar hides while it [Dismissal.holds]. */
    val dismissed: StateFlow<Dismissal?> = dismissedFlow.asStateFlow()

    /** The first unread as the bar goes by it: the facade's divider, or the first message after a mark of ours ([FirstUnread.of]). */
    val firstUnread: StateFlow<FirstUnread> = firstUnreadFlow.asStateFlow()

    /** Whether the first unread's row ([firstUnread]) was reported since the room last became visible. */
    val dividerSeen: StateFlow<Boolean> = dividerSeenFlow.asStateFlow()

    /** Whether the first unread's row is below every row on screen (the button to the bottom counts it). */
    val dividerBelow: StateFlow<Boolean> = dividerBelowFlow.asStateFlow()

    /** Whether the room is visible to the facade now. */
    val visible: StateFlow<Boolean> = visibleFlow.asStateFlow()

    /** Grows each time the room becomes visible: the screen reports what is on screen then. */
    val viewing: StateFlow<Long> = viewingFlow.asStateFlow()

    /** The row a jump went to, marked for a moment (as the desktop marks it). */
    val highlight: StateFlow<String?> = highlightFlow.asStateFlow()

    /** Opens the handle; [ready] waits until the room can be opened (its account's list knows it). */
    fun start(ready: suspend () -> Boolean) {
        scope.launch {
            if (!ready()) return@launch
            // The open runs to its end even when the room is left meanwhile: a handle it brings
            // is then detached at once rather than left behind.
            appScope.launch { openHandle() }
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
                    noteFirstUnread(snapshot)
                    drawnDivider
                }
                viewFlow.value = TimelineView.of(snapshot, zone(), divider = divider)
            }
        }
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
        if (keep) phaseFlow.value = RoomPhase.Open else h.detach()
    }

    private fun openFailure(kind: ErrorKind, e: FfiException): LocalizedText = when (kind) {
        ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
        ErrorKind.NotSignedIn -> text("mobile.room.closed_signed_out")
        else -> text("mobile.room.open_failed", "error" to ErrorText.of(e))
    }

    private fun closedText(reason: RoomClosedReason): LocalizedText = when (reason) {
        RoomClosedReason.GONE -> text("mobile.room.closed_gone")
        RoomClosedReason.SIGNED_OUT -> text("mobile.room.closed_signed_out")
    }

    /** Under [lock]: tells the facade when the wanted visibility differs from what it was told. */
    private fun applyVisible() {
        val target = wanted && handle != null && !closed
        if (target == applied) return
        applied = target
        handle?.setVisible(target)
        reporter.shown(target)
        visibleFlow.value = target
        dividerSeenFlow.value = false
        if (target) viewingFlow.value += 1
    }

    /** Under [lock]: the first unread of [snapshot] (the latest by default), whether it was seen and whether it is below. */
    private fun noteFirstUnread(snapshot: TimelineSnapshot? = flows.timeline.value) {
        if (snapshot == null) {
            dividerBelowFlow.value = false
            return
        }
        // A mark of ours holds only while the facade's divider is the one it left behind.
        if (markedAt?.holds(snapshot) == false) markedAt = null
        val first = FirstUnread.of(snapshot, markedAt)
        dividerSeenFlow.value = first.id?.let(reporter::reportedSinceShown) ?: false
        dividerBelowFlow.value = UnreadBarRules.dividerBelow(snapshot, onScreen, first.id)
        firstUnreadFlow.value = first
    }

    /** The room screen is on screen (on top, resumed, focused, uncovered) or not. Main thread. */
    fun screen(onScreen: Boolean) = synchronized(lock) {
        wanted = onScreen
        applyVisible()
    }

    /** The message rows settled on screen now, laid out from the view of [epoch]. Main thread. */
    fun layout(rows: List<OnScreen>, epoch: ULong) = synchronized(lock) {
        // A list still drawn from the timeline before a new one is no report about the new one.
        if (closed || epoch != this.epoch) return@synchronized
        onScreen = rows.mapTo(HashSet()) { it.id }
        reporter.layout(rows)
        noteFirstUnread()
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
    fun beginJump() = synchronized(lock) { reporter.pause() }

    /**
     * The jump of [beginJump] ended with [rows] on screen (null when it did not end on a
     * layout): a new viewing starts with them, for the facade too (hidden and shown again:
     * the range of what was seen restarts, as when the room becomes visible again).
     */
    fun endJump(rows: List<OnScreen>?, epoch: ULong) = synchronized(lock) {
        if (closed) return@synchronized
        if (applied) {
            handle?.setVisible(false)
            handle?.setVisible(true)
            dividerSeenFlow.value = false
        }
        val fresh = rows?.takeIf { epoch == this.epoch }
        onScreen = fresh?.mapTo(HashSet()) { it.id } ?: emptySet()
        reporter.restart(fresh)
        noteFirstUnread()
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

    /** Sends what [composer] holds, if the room allows it ([send]). */
    fun send(composer: Composer, send: SendAvailability) {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        val text = composer.begin(send) ?: return
        appScope.launch {
            try {
                h.sendText(text)
                composer.sent()
                // The own message, also when the list was scrolled up (as the desktop).
                synchronized(lock) { if (!closed) scrollFlow.value = ScrollRequest(ScrollTarget.Bottom, ++seq) }
            } catch (e: CancellationException) {
                // Not known to be refused: only that it was not sent.
                composer.refused(text("room_timeline.not_sent"))
                throw e
            } catch (e: FfiException) {
                log("send refused: ${e.javaClass.simpleName}")
                composer.refused(SendText.failure(e))
            } catch (e: Exception) {
                // The handle was released meanwhile (the room left or closed) or the call failed
                // otherwise: the text goes back into the field.
                log("send failed: ${e.javaClass.simpleName}")
                composer.refused(text("room_timeline.not_sent"))
            }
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
                if (RetryRules.stillFailed(flows.timeline.value, id)) post(SendText.failure(e))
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
     * "Mark read" of the unread bar ([row]: the room's row as it is now). Without threads, as
     * the desktop's bar: the phone cannot show them, and nothing not on screen is marked read.
     * What came before the mark is read: until the facade moves its divider, the first unread
     * is the first message from someone else after it ([MarkPoint]).
     */
    fun markRead(row: RoomRow?) {
        val (h, mark) = synchronized(lock) {
            val h = handle.takeUnless { closed } ?: return
            val mark = flows.timeline.value?.let(MarkPoint::of)
            markedAt = mark
            noteFirstUnread()
            h to mark
        }
        dismissedFlow.value = row?.let(Dismissal::of)
        scope.launch {
            try {
                h.markRead(false)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("mark read failed: ${e.javaClass.simpleName}")
                synchronized(lock) {
                    if (markedAt === mark) {
                        markedAt = null
                        noteFirstUnread()
                    }
                }
                dismissedFlow.value = null
                // A released handle (the room left meanwhile) has nothing to say.
                if (e is FfiException) post(ErrorText.of(e))
            }
        }
    }

    /** The room's row changed: a mark asked before no longer hides the bar once the row says something new. */
    fun rowChanged(row: RoomRow?) = dismissedFlow.update { d -> d?.takeIf { row != null && it.holds(row) } }

    /**
     * "Jump to the first unread": loads older pages while the first unread may be older than
     * them (the guide's row (b)), each time waiting for the page to arrive, then asks the list
     * to show the divider's row (or the oldest row when there is no divider). One jump at a
     * time; [cancelJump] (the user scrolls) ends it.
     */
    fun jumpToFirstUnread() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        if (jump?.isActive == true) return
        jump = scope.launch {
            var pages = 0
            while (true) {
                val snapshot = flows.timeline.first { it != null && !it.loadingBefore } ?: return@launch
                when (val step = JumpRules.next(snapshot, synchronized(lock) { FirstUnread.of(snapshot, markedAt) })) {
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

    /** The user scrolls: a jump still paging stops. */
    fun cancelJump() {
        jump?.cancel()
    }

    private fun request(target: ScrollTarget) = synchronized(lock) {
        if (!closed) scrollFlow.value = ScrollRequest(target, ++seq)
    }

    /** The screen scrolled where [request] asked (or gave up); a jump to a row marks it for a moment. */
    fun scrolled(request: ScrollRequest, reached: Boolean = true) {
        if (!scrollFlow.compareAndSet(request, null)) return
        val target = request.target as? ScrollTarget.Row ?: return
        if (!reached) return
        highlightJob?.cancel()
        highlightFlow.value = target.id
        highlightJob = scope.launch {
            delay(HIGHLIGHT_MS)
            highlightFlow.compareAndSet(target.id, null)
        }
    }

    /** Ends the handle (once) and the session's work. */
    fun close() {
        val h = synchronized(lock) {
            if (closed) return
            closed = true
            applied = false
            visibleFlow.value = false
            handle.also { handle = null }
        }
        h?.detach()
        scope.cancel()
    }

    private companion object {
        const val PAGE_WAIT_MS = 10_000L
        const val BUSY_WAIT_MS = 2_000L
        const val HIGHLIGHT_MS = 2_000L
    }
}

/** Whether a failed row still is. */
object RetryRules {
    fun stillFailed(snapshot: TimelineSnapshot?, id: String): Boolean =
        snapshot?.rows?.firstOrNull { it.id == id }?.delivery is Delivery.Failed
}
