package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageSearch as FfiMessageSearch
import io.github.sokolcloud.rustket.ffi.MessageSearchObserver
import io.github.sokolcloud.rustket.ffi.MessageSearchSnapshot
import io.github.sokolcloud.rustket.ffi.SearchClosedReason
import io.github.sokolcloud.rustket.ffi.SearchGroup
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPhase
import io.github.sokolcloud.rustket.ffi.SearchStop
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** The calls the app makes on a search of every room: the facade's `MessageSearch` ([FfiAllRoomsHandle]), a fake in tests. */
interface AllRoomsHandle {
    suspend fun setQuery(text: String): ULong

    fun snapshot(): MessageSearchSnapshot

    fun roomHits(rid: String, serial: ULong): List<SearchHit>

    /** Ends the search (no callback starts afterwards) and releases the object. */
    fun detach()
}

/** The facade's `MessageSearch`, imported as `FfiMessageSearch`: the app's own `MessageSearch` is a room's search (app/MessageSearch.kt). */
class FfiAllRoomsHandle(private val search: FfiMessageSearch) : AllRoomsHandle {
    override suspend fun setQuery(text: String): ULong = search.setQuery(text)

    override fun snapshot(): MessageSearchSnapshot = search.snapshot()

    override fun roomHits(rid: String, serial: ULong): List<SearchHit> = search.roomHits(rid, serial)

    override fun detach() {
        search.detach()
        search.close()
    }
}

/** One line of the search's list; [key] is stable across snapshots (the room's id, a hit's id inside it). */
sealed interface AllItem {
    val key: String

    /** A room's header: its picture, name and kind; a tap opens the room at its newest hit. */
    class Group(val group: SearchGroup) : AllItem {
        override val key: String get() = "g:" + group.rid

        override fun toString(): String = "Group(hits=${group.hits.size}, count=${group.count}, cut=${group.cut})"
    }

    /** A hit of room [rid] (named [roomName]); a tap shows the message where it lives. */
    class Hit(val rid: String, val hit: SearchHit, val roomName: String = "") : AllItem {
        override val key: String get() = "h:$rid:${hit.messageId}"

        override fun toString(): String = "Hit"
    }

    /** "Show all [count]" ([expanded] false) or "Show less" of room [rid], named [roomName]. */
    data class Toggle(val rid: String, val count: UInt, val expanded: Boolean, val roomName: String) : AllItem {
        override val key: String get() = "t:$rid"

        override fun toString(): String = "Toggle(count=$count, expanded=$expanded)"
    }

    /** "More in this room": the server's answer was cut; opens the room's own search with the same text. */
    data class More(val rid: String, val roomName: String) : AllItem {
        override val key: String get() = "m:$rid"

        override fun toString(): String = "More"
    }

    /** "and [count] more rooms" after the last group. */
    data class MoreRooms(val count: UInt) : AllItem {
        override val key: String get() = "more-rooms"
    }
}

/** Why the search shows no results of its own: its sentence in the status line. */
sealed interface SearchAllProblem {
    /** The search could not be opened (signed out, an offline start): Retry opens it again. */
    data class OpenFailed(val why: LocalizedText) : SearchAllProblem

    /**
     * `set_query` answered `NotConnected`: [again] the text is asked again by itself once the
     * account is next online (once: a refusal of that retry waits for the user).
     */
    data class Offline(val again: Boolean) : SearchAllProblem

    /** The text is longer than the facade takes: nothing asked. */
    data object TooLong : SearchAllProblem

    /** Another refusal of `set_query`: its sentence, with "Search again". */
    data class Failed(val why: LocalizedText) : SearchAllProblem
}

/**
 * The lines on screen: [items] (the lazy column's, built once per accepted snapshot or expanded
 * group) of the text [query] (trimmed; "More in this room" searches the room for it), asked as
 * [serial]; [stale] while a newer query has nothing of its own to show yet (it has no group and
 * has not ended): they stay, dimmed. Compared by identity: nothing walks the lines to find that
 * they did not change.
 */
class SearchAllLines(val items: List<AllItem>, val query: String, val serial: ULong?, val stale: Boolean) {
    // Neither the query nor a hit is ever written out.
    override fun toString(): String = "SearchAllLines(items=${items.size}, serial=$serial, stale=$stale)"

    companion object {
        val NONE = SearchAllLines(emptyList(), "", null, false)
    }
}

/**
 * What the search screen shows: the field's [text]; [shown] the newest snapshot taken (its
 * status, progress and counters are said; of the newest query asked, or an older one while
 * [asking]); [lines] the lines on screen; [asking] a newer text waits for its first snapshot (the
 * old lines stay, dimmed); [expanded] the rooms whose hits are all listed; [progress] the counts
 * the status sentence announces (refreshed at most every [SearchAllRules.PROGRESS_EVERY_MS] while
 * the same search runs); [connection] the account's connection while it is not online; [ended]
 * the facade ended the search shown before it finished (`on_closed(Replaced)`). [shown] and
 * [lines] are compared by identity (a snapshot is up to megabytes).
 */
data class SearchAllState(
    val text: String = "",
    val shown: MessageSearchSnapshot? = null,
    val lines: SearchAllLines = SearchAllLines.NONE,
    val asking: Boolean = false,
    val expanded: Set<String> = emptySet(),
    val problem: SearchAllProblem? = null,
    val opening: Boolean = false,
    val progress: Pair<UInt, UInt>? = null,
    val connection: LocalizedText? = null,
    val ended: Boolean = false,
) {
    val items: List<AllItem> get() = lines.items

    /** The text the lines on screen were asked with. */
    val query: String get() = lines.query

    val stale: Boolean get() = lines.stale

    override fun equals(other: Any?): Boolean =
        this === other || other is SearchAllState && shown === other.shown && lines === other.lines && text == other.text &&
            asking == other.asking && expanded == other.expanded && problem == other.problem && opening == other.opening &&
            progress == other.progress && connection == other.connection && ended == other.ended

    override fun hashCode(): Int {
        var h = text.hashCode()
        h = 31 * h + System.identityHashCode(shown)
        h = 31 * h + System.identityHashCode(lines)
        h = 31 * h + listOf(asking, expanded, problem, opening, progress, connection, ended).hashCode()
        return h
    }

    // Neither the text nor a room's or a hit's text is ever written out.
    override fun toString(): String =
        "SearchAllState(text=${text.length}, serial=${shown?.serial}, phase=${shown?.phase?.javaClass?.simpleName}, " +
            "lines=$lines, asking=$asking, expanded=${expanded.size}, problem=${problem?.javaClass?.simpleName}, " +
            "opening=$opening, progress=$progress, offline=${connection != null}, ended=$ended)"
}

/** What the status line under the field offers besides its sentences. */
enum class StatusAction {
    NONE,

    /** The search could not be opened: Retry. */
    RETRY,

    /** "Search again": the same text asked anew (the user's own doing). */
    SEARCH_AGAIN,
}

/**
 * The status line: [searching] a thin progress indicator ([fraction] of the rooms asked, null:
 * not known yet); [lines] the sentences on screen, current; [spoken] what a screen reader is told
 * of the first (announced politely, and read when it takes the focus): null, the first line itself;
 * while one search runs, its numbers as they were last announced ([SearchAllState.progress]);
 * [action] its button.
 */
data class SearchAllStatus(
    val searching: Boolean = false,
    val fraction: Float? = null,
    val lines: List<LocalizedText> = emptyList(),
    val action: StatusAction = StatusAction.NONE,
    val spoken: LocalizedText? = null,
)

/** What the body shows besides the status line. */
enum class SearchAllBody {
    /** Nothing typed: what can be searched for. */
    HINT,

    /** The search ended without a hit. */
    NOTHING,

    /** The groups. */
    LIST,

    /** Nothing more than the status line (the first results awaited, a problem). */
    NONE,
}

object SearchAllRules {
    /** The pause in typing after which the text is asked. */
    const val PAUSE_MS = 500L

    /** The facade's longest text (characters); the field takes no more. */
    const val MAX_TEXT = FindRules.MAX_TEXT

    /** A group lists this many hits until "Show all". */
    const val GROUP_HITS = 5u

    /** While one search runs, "Searched N of M rooms" changes (and is announced) at most this often. */
    const val PROGRESS_EVERY_MS = 5_000L

    /** Whether [text] (trimmed) can be asked: not blank, within [MAX_TEXT]. */
    fun askable(text: String): Boolean = FindRules.askable(text.trim())

    /**
     * The lines of [snapshot]: each group's header, its hits (all [full] has of an [expanded]
     * room, else its five), "Show all N" / "Show less" when it has more than five, "More in this
     * room" when it is cut; "and N more rooms" after the last. In the facade's order; a line whose
     * key is taken already (a room or a hit the facade repeated) is left out, so that the lazy
     * column's keys are unique.
     */
    fun items(snapshot: MessageSearchSnapshot, expanded: Set<String>, full: Map<String, List<SearchHit>>): List<AllItem> {
        val out = ArrayList<AllItem>(snapshot.groups.size * 7 + 1)
        val keys = HashSet<String>()
        fun add(item: AllItem) {
            if (keys.add(item.key)) out += item
        }
        for (g in snapshot.groups) {
            val header = AllItem.Group(g)
            if (!keys.add(header.key)) continue
            out += header
            val open = g.rid in expanded
            val hits = if (open) full[g.rid]?.takeIf { it.isNotEmpty() } ?: g.hits else g.hits
            for (h in hits) add(AllItem.Hit(g.rid, h, g.name))
            if (g.count > GROUP_HITS) add(AllItem.Toggle(g.rid, g.count, open, g.name))
            if (g.cut) add(AllItem.More(g.rid, g.name))
        }
        if (snapshot.groupsMore > 0u) add(AllItem.MoreRooms(snapshot.groupsMore))
        return out
    }

    fun body(s: SearchAllState): SearchAllBody {
        if (s.text.isBlank()) return SearchAllBody.HINT
        if (s.items.isNotEmpty()) return SearchAllBody.LIST
        val shown = s.shown ?: return SearchAllBody.NONE
        val ended = shown.phase is SearchPhase.Done || shown.phase is SearchPhase.Stopped
        return if (ended && !s.asking && s.problem == null && shown.groups.isEmpty()) SearchAllBody.NOTHING else SearchAllBody.NONE
    }

    /**
     * Whether the lines on screen are dimmed: a newer text waits for its first snapshot, or has
     * nothing of its own to show yet ([SearchAllLines.stale]), or was refused (the lines are not
     * the field's text's).
     */
    fun dimmed(s: SearchAllState): Boolean = s.items.isNotEmpty() && (s.asking || s.stale || s.problem != null)

    /**
     * How the lines are drawn: paler while newer ones are awaited, still readable; not when the
     * search has a problem (nothing newer comes: the status says of which search they are).
     */
    fun listAlpha(s: SearchAllState): Float = if (dimmed(s) && s.problem == null) 0.75f else 1f

    /**
     * Whether "Show all" / "Show less" take a tap: only on the live search's lines (not dimmed, of
     * a handle that has not ended). Otherwise they are disabled rows ("More in this room" and the
     * hits stay enabled: they work on any lines).
     */
    fun toggles(s: SearchAllState): Boolean = !dimmed(s) && !s.ended && s.lines.serial != null

    /** The status line; over lines that are not the field's text's ([dimmed]) it says so. */
    fun status(s: SearchAllState): SearchAllStatus {
        val status = statusOf(s)
        return if (dimmed(s)) status.copy(lines = status.lines + text("mobile.search_all.previous")) else status
    }

    private fun statusOf(s: SearchAllState): SearchAllStatus {
        when (val p = s.problem) {
            is SearchAllProblem.OpenFailed -> return SearchAllStatus(lines = listOf(p.why), action = StatusAction.RETRY)
            is SearchAllProblem.Offline -> return SearchAllStatus(
                lines = listOf(text(if (p.again) "mobile.search_all.offline" else "mobile.search_all.offline_manual")),
                action = StatusAction.SEARCH_AGAIN,
            )
            SearchAllProblem.TooLong -> return SearchAllStatus(lines = listOf(text("mobile.search_all.too_long")))
            is SearchAllProblem.Failed -> return SearchAllStatus(lines = listOf(p.why), action = StatusAction.SEARCH_AGAIN)
            null -> Unit
        }
        if (s.opening || s.asking) return SearchAllStatus(searching = true, lines = listOf(text("mobile.search_all.searching")))
        val snap = s.shown ?: return SearchAllStatus()
        return when (val phase = snap.phase) {
            SearchPhase.Idle -> SearchAllStatus()
            SearchPhase.Searching, SearchPhase.Waiting -> {
                // The facade ended it before it finished (`Replaced`): what it found, the rooms it left, "Search again".
                if (s.ended) return SearchAllStatus(lines = ended(snap, null, stopped = true), action = StatusAction.SEARCH_AGAIN)
                fun sentence(done: UInt, total: UInt) = when {
                    phase == SearchPhase.Waiting -> text("mobile.search_all.waiting")
                    total > 0u -> text("search.progress", "done" to done.toLong(), "total" to total.toLong())
                    else -> text("mobile.search_all.searching")
                }
                // On screen the current numbers; announced, the ones last said.
                val first = sentence(snap.roomsDone, snap.roomsTotal)
                val (said, of) = s.progress ?: (snap.roomsDone to snap.roomsTotal)
                val spoken = sentence(said, of).takeIf { it != first }
                SearchAllStatus(searching = true, fraction = fraction(snap), lines = listOfNotNull(first, s.connection), spoken = spoken)
            }
            SearchPhase.Done -> SearchAllStatus(lines = ended(snap, null))
            is SearchPhase.Stopped -> SearchAllStatus(
                lines = ended(snap, phase.why),
                action = if (phase.why == SearchStop.NOT_CONNECTED) StatusAction.SEARCH_AGAIN else StatusAction.NONE,
            )
        }
    }

    /** The part of the rooms asked, null while their number is not known. */
    fun fraction(snap: MessageSearchSnapshot): Float? =
        if (snap.roomsTotal == 0u) null else (snap.roomsDone.toFloat() / snap.roomsTotal.toFloat()).coerceIn(0f, 1f)

    /**
     * The sentences of an ended search: the found count (when something was found: "Nothing
     * found" says the rest), the stop's reason, then the counters that are not zero ([stopped]:
     * it ended before every room was asked).
     */
    fun ended(snap: MessageSearchSnapshot, why: SearchStop?, stopped: Boolean = why != null): List<LocalizedText> {
        val lines = ArrayList<LocalizedText>()
        if (snap.hitsTotal > 0u) lines += text("mobile.search_all.found", "count" to snap.hitsTotal.toLong())
        why?.let { lines += stopText(it) }
        if (snap.roomsFailed > 0u) lines += text("mobile.search_all.failed", "count" to snap.roomsFailed.toLong())
        if (stopped && snap.roomsTotal > snap.roomsDone) {
            lines += text("mobile.search_all.not_searched", "count" to (snap.roomsTotal - snap.roomsDone).toLong())
        }
        if (snap.roomsEncrypted > 0u) lines += text("mobile.search_all.encrypted", "count" to snap.roomsEncrypted.toLong())
        if (snap.roomsSkipped > 0u) lines += text("mobile.search_all.skipped", "count" to snap.roomsSkipped.toLong())
        return lines
    }

    fun stopText(why: SearchStop): LocalizedText = when (why) {
        SearchStop.REJECTED -> text("mobile.search.invalid")
        SearchStop.TOO_LARGE -> text("mobile.search_all.too_large")
        SearchStop.TOO_MANY -> text("mobile.search_all.too_many")
        SearchStop.NOT_CONNECTED -> text("mobile.search_all.interrupted")
    }

    /**
     * Whether the status sentence takes [snap]'s counts now: a new search or phase, the first
     * known number of rooms ([said]: the counts it says), or [PROGRESS_EVERY_MS] since they last
     * changed ([saidAtMs]); otherwise they wait.
     */
    fun progressDue(before: MessageSearchSnapshot?, snap: MessageSearchSnapshot, said: Pair<UInt, UInt>?, saidAtMs: Long?, nowMs: Long): Boolean =
        before == null || before.serial != snap.serial || before.phase != snap.phase || said == null || saidAtMs == null ||
            said.second == 0u && snap.roomsTotal > 0u || nowMs - saidAtMs >= PROGRESS_EVERY_MS
}

/** Where the list stood: its first visible line ([index], scrolled by [offset]), that line's [key], the [serial] of its lines. */
data class SearchAllPlace(val index: Int = 0, val offset: Int = 0, val key: String? = null, val serial: ULong? = null) {
    val atTop: Boolean get() = index == 0 && offset == 0
}

/**
 * Where the list stands when its lines change. The lazy list by itself keeps its first visible
 * line by key across a change of its items (a group inserted above does not move what is read);
 * these rules say where the app overrides that: (index, offset) to stand at, null to leave it to
 * the list.
 */
object SearchAllPlaces {
    /**
     * The lines changed from [before] to [after] while the list stood at [place] (its index and
     * offset before the change); [folded] the room whose group the user just folded ("Show less"):
     * - another query's lines: their top;
     * - at the very top (index 0, offset 0): the top, so that a group arriving first is seen;
     * - a fold whose header was above the screen: that header first;
     * - otherwise null (the first visible line keeps its place by key).
     */
    fun afterChange(before: SearchAllLines, after: SearchAllLines, place: SearchAllPlace, folded: String?): Pair<Int, Int>? {
        if (before === after) return null
        if (after.items.isEmpty()) return null
        // Lines of an ended handle lose their serial ([SearchAll]); they are the same lines.
        if (before.serial != after.serial && after.serial != null) return 0 to 0
        // At the very top a request only when the first line changed (it would cut a fling for nothing).
        if (place.atTop) return (0 to 0).takeIf { before.items.firstOrNull()?.key != after.items.firstOrNull()?.key }
        if (folded != null) {
            val header = "g:$folded"
            val was = before.items.indexOfFirst { it.key == header }
            val now = after.items.indexOfFirst { it.key == header }
            if (was in 0 until place.index && now >= 0) return now to 0
        }
        return null
    }

    /**
     * Where a list made anew stands (a rotation, Back from a room) when it was at [saved] and now
     * shows [lines]: the top for another query's lines or when it was at the very top; else the
     * line it showed first, found by its key (a running search may have put groups above it
     * meanwhile), at its offset; when that line is gone, the index it had.
     */
    fun start(saved: SearchAllPlace?, lines: SearchAllLines): Pair<Int, Int> {
        if (saved == null || saved.serial != lines.serial || saved.atTop || lines.items.isEmpty()) return 0 to 0
        val at = saved.key?.let { k -> lines.items.indexOfFirst { it.key == k } } ?: -1
        if (at >= 0) return at to saved.offset
        return saved.index.coerceIn(0, lines.items.size - 1) to saved.offset
    }
}

/**
 * The search of every room of account [serverId] (`Account.open_message_search`), owned by its
 * destination ([AppCore.searchAll]): it lives while the screen is on the navigation (a rotation,
 * a room opened from a hit over it) and [close] ends it. The facade's handle is opened when the
 * screen is first [shown], again after the facade replaced or ended it once the screen is shown;
 * a failed open says why with Retry. A change of the field asks `set_query` after [pauseMs]
 * without a change ([pause]), at once on the keyboard's action ([submit]); a blank field clears
 * the screen at once (and ends the running search). One `set_query` at a time, in order; only a
 * snapshot of the serial the newest call answered is shown (its first one read with `snapshot()`
 * once the call answers: one the observer brought earlier was dropped); the old lines stay,
 * dimmed, until the new query has a group to show or has ended ([SearchAllLines.stale]).
 * Snapshots come on the facade's callback thread and replace the state (the newest wins, nothing
 * queues). [start]: a text the screen opens with (the room list's search, a restore after a
 * process death), asked once when the handle is first there. Nothing else starts a search: not a
 * rotation, not Back from a room, not a return from the background (a search the suspension
 * stopped offers "Search again"); `NotConnected` is asked again once, at once when the account
 * reads online, else when it next is. The text and the hits are never logged.
 */
class SearchAll(
    val serverId: String,
    private val scope: CoroutineScope,
    private val open: suspend (MessageSearchObserver) -> AllRoomsHandle,
    private val log: (String) -> Unit,
    start: String = "",
    private val pauseMs: Long = SearchAllRules.PAUSE_MS,
    private val pause: suspend (Long) -> Unit = { delay(it) },
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private val lock = Any()
    private var closed = false
    private var handle: AllRoomsHandle? = null

    /** Counts the handles: an observer of an older one is not heard. */
    private var handleGen = 0L
    private var openJob: Job? = null

    /** Each new text the user asks for; a call or a pause of an older one does nothing. */
    private var gen = 0L

    /** A text to ask once a handle is there (null: none). */
    private var want: String? = null
    private var typing: Job? = null

    /** The serial whose snapshots are shown; null while a newer call has not answered. */
    private var serial: ULong? = null

    /** The text [serial] was asked with. */
    private var serialText = ""

    /** `NotConnected` answered while the account was not online: asked again once when it next is. */
    private var retryOnline = false
    private var online = false

    /** The ask ([gen]) that already opened a new handle after `UnknownRoom`: a second such answer is a failure. */
    private var reopenedFor = -1L

    /** Handles the facade ended (`on_closed`), until they are detached: by a task of their own, else by [close]. */
    private val dead = ArrayList<AllRoomsHandle>()

    /** Whether a `NotConnected` of the next call arms [retryOnline]: set by the user's own doing, used up by the one retry. */
    private var armed = true

    /** The hits of the expanded rooms for the shown serial, with the count they were asked at. */
    private val full = HashMap<String, List<SearchHit>>()
    private val fullCount = HashMap<String, UInt>()
    private val fetching = HashMap<String, UInt>()
    private var progressAt: Long? = null
    private var progressJob: Job? = null
    private val calls = Mutex()
    private val focus = AtomicBoolean(start.isBlank())
    private val stateFlow = MutableStateFlow(SearchAllState(text = TextLimits.cut(start, SearchAllRules.MAX_TEXT)))
    private val leftFlow = MutableStateFlow(false)

    val state: StateFlow<SearchAllState> = stateFlow.asStateFlow()

    /** The account signed out (or signed in again): the screen is left. */
    val left: StateFlow<Boolean> = leftFlow.asStateFlow()

    /** Where the list was ([SearchAllPlaces.start]); the screen sets it and reads it back (a rotation, the return from a room). */
    @Volatile
    var place: SearchAllPlace? = null

    init {
        if (SearchAllRules.askable(start)) want = stateFlow.value.text.trim()
    }

    /** Whether the field takes the focus: once, when the screen opens without a text. */
    fun takeFocus(): Boolean = focus.getAndSet(false)

    /** The screen is on display: the handle is opened when there is none (the first time, or after the facade ended it). */
    fun shown(): Unit = synchronized(lock) {
        if (closed || handle != null || openJob != null) return
        // A failed open waits for Retry.
        if (stateFlow.value.problem is SearchAllProblem.OpenFailed) return
        openHandle()
    }

    /** Retry after a failed open. */
    fun retryOpen(): Unit = synchronized(lock) {
        if (closed || handle != null || openJob != null) return
        openHandle()
    }

    /** The field holds [input] (cut to the facade's longest text). */
    fun type(input: String): Unit = synchronized(lock) {
        if (closed) return
        val typed = TextLimits.cut(input, SearchAllRules.MAX_TEXT)
        val s = stateFlow.value
        if (typed == s.text) return
        stateFlow.value = s.copy(text = typed)
        if (typed.trim() == s.text.trim()) return
        armed = true
        typing?.cancel()
        typing = null
        if (typed.isBlank()) {
            clearNow()
            return
        }
        val mine = newQuery()
        typing = scope.launch {
            pause(pauseMs)
            val self = coroutineContext[Job]
            synchronized(lock) {
                // A newer keystroke, the keyboard's action or the end replaced this pause meanwhile.
                if (mine != gen || closed || typing !== self) return@launch
                typing = null
                ask()
            }
        }
    }

    /** The keyboard's search action: the text asked now (a search of the same text asked or running is left alone). */
    fun submit(): Unit = synchronized(lock) {
        if (closed) return
        val pausing = typing != null
        typing?.cancel()
        typing = null
        val s = stateFlow.value
        if (s.text.isBlank()) return
        armed = true
        // Running only while its handle and serial are alive (a search the facade ended is not).
        val running = handle != null && serial != null && s.shown?.phase.let { it == SearchPhase.Searching || it == SearchPhase.Waiting }
        if (!pausing && s.problem == null && (s.asking || running)) return
        if (!pausing) newQuery()
        ask()
    }

    /** "Search again": the text asked anew. */
    fun searchAgain(): Unit = synchronized(lock) {
        if (closed || stateFlow.value.text.isBlank()) return
        armed = true
        typing?.cancel()
        typing = null
        newQuery()
        ask()
    }

    /** The account's connection: [isOnline] signed in and online; [line] what to say while it is not. */
    fun connection(isOnline: Boolean, line: LocalizedText?): Unit = synchronized(lock) {
        if (closed) return
        val wasOnline = online
        online = isOnline
        if (stateFlow.value.connection != line) stateFlow.value = stateFlow.value.copy(connection = line)
        if (isOnline && !wasOnline && retryOnline) {
            retryOnline = false
            if (stateFlow.value.problem is SearchAllProblem.Offline) {
                // The one retry: a second refusal waits for the user.
                armed = false
                newQuery()
                ask()
            }
        }
    }

    /**
     * "Show all N" of room [rid]: its hits listed in place, from `room_hits` with the shown serial.
     * Lines that are not the live search's (stale, a newer text asked, the handle ended) ask
     * nothing: the row does nothing.
     */
    fun expand(rid: String): Unit = synchronized(lock) {
        val s = stateFlow.value
        val shown = s.shown ?: return
        if (closed || rid in s.expanded || !live(s)) return
        val group = shown.groups.firstOrNull { it.rid == rid } ?: return
        publish(s.copy(expanded = s.expanded + rid))
        fetch(rid, shown.serial, group.count)
    }

    /** "Show less": the room's five again; false when nothing changed (lines not the live search's, as [expand]). */
    fun fold(rid: String): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (closed || rid !in s.expanded || !live(s)) return false
        full.remove(rid)
        fullCount.remove(rid)
        publish(s.copy(expanded = s.expanded - rid))
        true
    }

    /** Under [lock]: whether the lines on screen are those of the live search (its handle, its serial, not stale). */
    private fun live(s: SearchAllState): Boolean {
        val now = serial ?: return false
        return handle != null && !s.stale && s.lines.serial == now && s.shown?.serial == now
    }

    /** Ends the search: the handle is detached, nothing more is shown or asked. */
    fun close() {
        val (h, d) = synchronized(lock) {
            if (closed) return
            closed = true
            typing?.cancel()
            openJob?.cancel()
            progressJob?.cancel()
            serial = null
            // A handle the facade ended is detached here when its own task could not run (the scope ends now).
            (handle to dead.toList()).also {
                handle = null
                dead.clear()
            }
        }
        h?.detach()
        d.forEach { it.detach() }
        scope.cancel()
    }

    /** Under [lock]: a new text is wanted; the old results stay, dimmed, and take no more snapshots. */
    private fun newQuery(): Long {
        gen++
        serial = null
        retryOnline = false
        val s = stateFlow.value
        stateFlow.value = s.copy(asking = true, ended = false, problem = s.problem.takeIf { it is SearchAllProblem.OpenFailed })
        return gen
    }

    /** Under [lock]: the field is blank: nothing shown at once, and the running search ends (`set_query("")` asks nothing). */
    private fun clearNow() {
        val mine = newQuery()
        resetResults()
        progressAt = null
        progressJob?.cancel()
        progressJob = null
        stateFlow.value = stateFlow.value.copy(shown = null, lines = SearchAllLines.NONE, asking = false, expanded = emptySet(), progress = null)
        val h = handle
        want = null
        if (h != null) scope.launch { call(h, "", mine) }
    }

    /** Under [lock]: asks the field's text, once a handle is there. */
    private fun ask() {
        val t = stateFlow.value.text.trim()
        if (t.isEmpty()) return
        if (!SearchAllRules.askable(t)) {
            stateFlow.value = stateFlow.value.copy(asking = false, problem = SearchAllProblem.TooLong)
            return
        }
        val h = handle
        if (h == null) {
            want = t
            if (openJob == null && stateFlow.value.problem !is SearchAllProblem.OpenFailed) openHandle()
            return
        }
        want = null
        val mine = gen
        scope.launch { call(h, t, mine) }
    }

    /** One `set_query` at a time, in order; one of a text no longer wanted is not made. */
    private suspend fun call(h: AllRoomsHandle, t: String, mine: Long) {
        calls.withLock {
            if (synchronized(lock) { mine != gen || closed || handle !== h }) return
            val answer = try {
                Result.success(h.setQuery(t))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // A refusal, or anything else (a UniFFI internal error, an object already destroyed).
                Result.failure(e)
            }
            answer.fold(
                onSuccess = { s ->
                    synchronized(lock) {
                        if (mine != gen || closed || handle !== h) return
                        serial = s
                        serialText = t
                    }
                    // The snapshot that shows it is published: an observer call that came before the
                    // serial was known was dropped.
                    val snap = try {
                        h.snapshot()
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        log("search all: snapshot failed: ${e.javaClass.simpleName}")
                        failed(h, mine, text("mobile.error.internal"))
                        return
                    }
                    accept(h, snap)
                },
                onFailure = { e -> refused(h, mine, e as Exception) },
            )
        }
    }

    /** A call of ask [mine] on [h] failed: [why] with "Search again" (a later snapshot of its serial still shows). */
    private fun failed(h: AllRoomsHandle, mine: Long, why: LocalizedText): Unit = synchronized(lock) {
        if (mine != gen || closed || handle !== h) return
        stateFlow.value = stateFlow.value.copy(asking = false, problem = SearchAllProblem.Failed(why))
    }

    private fun refused(h: AllRoomsHandle, mine: Long, e: Exception) {
        // Only the class: never the text.
        log("search all: set_query refused: ${e.javaClass.simpleName}")
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind }
        val dead = synchronized(lock) {
            if (mine != gen || closed || handle !== h) return
            val s = stateFlow.value
            // A second `UnknownRoom` for the same ask is a failure: one reopen per ask.
            when (if (kind == ErrorKind.UnknownRoom && reopenedFor == mine) null else kind) {
                ErrorKind.NotConnected -> {
                    // Asked again once by itself: at once when the account reads online now, else
                    // when it next is; a refusal of that retry waits for the user.
                    val again = armed
                    stateFlow.value = s.copy(asking = false, problem = SearchAllProblem.Offline(again))
                    retryOnline = again && !online
                    if (again && online) {
                        armed = false
                        newQuery()
                        ask()
                    }
                    null
                }
                ErrorKind.InvalidArgument -> {
                    stateFlow.value = s.copy(asking = false, problem = SearchAllProblem.TooLong)
                    null
                }
                ErrorKind.UnknownRoom -> {
                    // The facade ended this search: a new one is opened and the text asked there, once for this ask.
                    reopenedFor = mine
                    handle = null
                    endLines()
                    want = s.text.trim().takeIf { it.isNotEmpty() }
                    openHandle()
                    h
                }
                else -> {
                    val why = if (e is FfiException) ErrorText.room(e) else text("mobile.error.internal")
                    stateFlow.value = s.copy(asking = false, problem = SearchAllProblem.Failed(why))
                    null
                }
            }
        }
        dead?.detach()
    }

    /** Under [lock]: opens a handle; the text waiting ([want]) is asked once it is there. */
    private fun openHandle() {
        val mineHandle = ++handleGen
        stateFlow.value = stateFlow.value.copy(opening = true, problem = stateFlow.value.problem.takeIf { it !is SearchAllProblem.OpenFailed })
        openJob = scope.launch {
            // Run to its end: a handle it brings is either taken or detached, never left open.
            withContext(NonCancellable) {
                val h = try {
                    open(Observer(mineHandle))
                } catch (e: Exception) {
                    // A refusal, or anything else (a UniFFI internal error): Retry either way.
                    log("search all: open failed: ${e.javaClass.simpleName}")
                    val why = if (e is FfiException) ErrorText.of(e) else text("mobile.error.internal")
                    synchronized(lock) {
                        if (handleGen == mineHandle && !closed) {
                            openJob = null
                            stateFlow.value = stateFlow.value.copy(opening = false, asking = false, problem = SearchAllProblem.OpenFailed(why))
                        }
                    }
                    return@withContext
                }
                if (!adopt(h, mineHandle)) h.detach()
            }
        }
    }

    /** [h] opened as handle [mineHandle]: taken unless the search ended or another open replaced it; the waiting text is asked. */
    private fun adopt(h: AllRoomsHandle, mineHandle: Long): Boolean = synchronized(lock) {
        if (closed || handleGen != mineHandle) return false
        openJob = null
        handle = h
        stateFlow.value = stateFlow.value.copy(opening = false)
        val t = want ?: return true
        want = null
        // Only the text on screen as it is now (it may have changed while the handle opened).
        if (t == stateFlow.value.text.trim()) {
            if (!stateFlow.value.asking) newQuery()
            ask()
        }
        true
    }

    /** A snapshot of handle [h] (the observer's, or read after a call answered): shown when it is of the wanted serial. */
    private fun accept(h: AllRoomsHandle?, snap: MessageSearchSnapshot, observerGen: Long? = null) {
        synchronized(lock) {
            if (closed) return
            if (observerGen != null && observerGen != handleGen) return
            if (h != null && handle !== h) return
            if (serial == null || snap.serial != serial) return
            val s = stateFlow.value
            val before = s.shown
            // The read after `set_query` answered never replaces a snapshot of its serial: the
            // observer brought that one (the ask is no longer waiting), and it ends with the newest.
            // (A new handle's serials start again at 1: the serial alone does not tell.)
            if (h != null && !s.asking && before?.serial == snap.serial) return
            if (before == null || before.serial != snap.serial) {
                // A new serial: its progress is said from the start.
                progressAt = null
                progressJob?.cancel()
                progressJob = null
            }
            val running = snap.phase == SearchPhase.Searching || snap.phase == SearchPhase.Waiting
            // The old lines stay, dimmed, until the new query has a group to show or has ended.
            val keepOld = s.lines.serial != snap.serial && s.items.isNotEmpty() && running && snap.groups.isEmpty()
            var expanded = s.expanded
            if (!keepOld && s.lines.serial != snap.serial) {
                // The new query's lines: its groups start folded.
                resetResults()
                expanded = emptySet()
            }
            val now = clock()
            val progress = when {
                snap.phase != SearchPhase.Searching && snap.phase != SearchPhase.Waiting -> {
                    progressAt = null
                    null
                }
                SearchAllRules.progressDue(before, snap, s.progress, progressAt, now) -> {
                    progressAt = now
                    snap.roomsDone to snap.roomsTotal
                }
                else -> {
                    flushProgressLater(snap.serial, now)
                    s.progress
                }
            }
            if (keepOld) {
                val stale = if (s.stale) s.lines else SearchAllLines(s.items, s.query, s.lines.serial, stale = true)
                stateFlow.value = s.copy(shown = snap, lines = stale, asking = false, problem = null, ended = false, progress = progress)
                return
            }
            publish(s.copy(shown = snap, asking = false, problem = null, ended = false, expanded = expanded, progress = progress))
            // An expanded room is asked again only when its count changed (or its last answer was empty).
            for (rid in expanded) {
                val g = snap.groups.firstOrNull { it.rid == rid } ?: continue
                if (fullCount[rid] != g.count && fetching[rid] != g.count) fetch(rid, snap.serial, g.count)
            }
        }
    }

    /** Under [lock]: the counts the status says follow the shown snapshot once their wait is over. */
    private fun flushProgressLater(serialNow: ULong, now: Long) {
        if (progressJob?.isActive == true) return
        val at = progressAt ?: return
        val wait = (at + SearchAllRules.PROGRESS_EVERY_MS - now).coerceAtLeast(0)
        progressJob = scope.launch {
            pause(wait)
            synchronized(lock) {
                val s = stateFlow.value
                val snap = s.shown ?: return@launch
                if (closed || snap.serial != serialNow || serial != serialNow) return@launch
                if (snap.phase != SearchPhase.Searching && snap.phase != SearchPhase.Waiting) return@launch
                progressAt = clock()
                stateFlow.value = s.copy(progress = snap.roomsDone to snap.roomsTotal)
            }
        }
    }

    /** Under [lock]: `room_hits` of [rid] for [atSerial] (asked at its [count]), shown when it is still wanted. */
    private fun fetch(rid: String, atSerial: ULong, count: UInt) {
        val h = handle ?: return
        fetching[rid] = count
        scope.launch {
            val hits = try {
                h.roomHits(rid, atSerial)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("search all: room hits failed: ${e.javaClass.simpleName}")
                emptyList()
            }
            synchronized(lock) {
                if (fetching[rid] == count) fetching.remove(rid)
                val s = stateFlow.value
                // Of a handle that ended: a new handle's serials start again at 1.
                if (closed || handle !== h || s.shown?.serial != atSerial || rid !in s.expanded) return@launch
                // Empty: a newer snapshot is on its way; the room is asked again with it.
                if (hits.isEmpty()) return@launch
                full[rid] = hits
                fullCount[rid] = count
                publish(s)
            }
        }
    }

    /** Under [lock]: [s] with its lines built again (once per snapshot or expanded group, never per frame). */
    private fun publish(s: SearchAllState) {
        val snap = s.shown
        if (snap == null) {
            stateFlow.value = s.copy(lines = SearchAllLines.NONE)
            return
        }
        // Lines of the serial on screen keep their text; a new serial's are of the text it was asked with.
        val query = if (s.lines.serial == snap.serial) s.lines.query else serialText
        stateFlow.value = s.copy(lines = SearchAllLines(SearchAllRules.items(snap, s.expanded, full), query, snap.serial, stale = false))
    }

    /** Under [lock]: the hits of the expanded rooms are forgotten. */
    private fun resetResults() {
        full.clear()
        fullCount.clear()
        fetching.clear()
    }

    private fun closedBy(observerGen: Long, reason: SearchClosedReason) {
        val ended = synchronized(lock) {
            if (closed || observerGen != handleGen) return
            val h = handle
            handle = null
            serial = null
            h?.let { dead += it }
            endLines()
            when (reason) {
                SearchClosedReason.SIGNED_OUT -> leftFlow.value = true
                // Another search took this one's place: its lines stay as they are, said as ended
                // ("Search again"); a new handle is opened when the screen is next shown (or the user asks).
                SearchClosedReason.REPLACED -> {
                    val s = stateFlow.value
                    val running = s.shown?.phase.let { it == SearchPhase.Searching || it == SearchPhase.Waiting }
                    progressJob?.cancel()
                    stateFlow.value = s.copy(asking = false, ended = running)
                }
            }
            h
        }
        // Detached off the facade's callback; when the scope ends before this task runs, [close] detaches it.
        if (ended != null) scope.launch { takeDead().forEach { it.detach() } }
    }

    /**
     * Under [lock]: the handle ended, so the lines on screen lose their serial (a new handle numbers
     * its serials from 1 again: none of them may be taken for its lines); their items and their
     * text stay. The saved place of these lines follows.
     */
    private fun endLines() {
        val s = stateFlow.value
        val was = s.lines.serial ?: return
        stateFlow.value = s.copy(lines = SearchAllLines(s.items, s.query, null, s.stale))
        place?.let { if (it.serial == was) place = it.copy(serial = null) }
    }

    private fun takeDead(): List<AllRoomsHandle> = synchronized(lock) { dead.toList().also { dead.clear() } }

    /** The observer of handle [gen]; nothing it is told escapes as an exception into the facade. */
    private inner class Observer(private val gen: Long) : MessageSearchObserver {
        override fun onSearch(snapshot: MessageSearchSnapshot) {
            try {
                accept(null, snapshot, gen)
            } catch (e: Throwable) {
                log("search all: snapshot not taken: ${e.javaClass.simpleName}")
            }
        }

        override fun onClosed(reason: SearchClosedReason) {
            try {
                closedBy(gen, reason)
            } catch (e: Throwable) {
                log("search all: close not taken: ${e.javaClass.simpleName}")
            }
        }
    }
}

/**
 * The search of every room on the navigation ([NavState.searchAll]), owned by [AppCore]: one model
 * per destination, made by [make] with the text it starts with ([startWith]: the room list's
 * search, a restore), kept while the destination stays (a rotation, a room opened over it) and
 * closed once when it goes ([switch] with another value).
 */
class SearchAllHolder(private val make: (serverId: String, start: String) -> SearchAll?) {
    private val flow = MutableStateFlow<SearchAll?>(null)
    @Volatile private var start: Pair<String, String>? = null

    val model: StateFlow<SearchAll?> = flow.asStateFlow()

    /** The next search of [serverId] opens with [text] in its field, asked once its handle is there. */
    fun startWith(serverId: String, text: String) {
        start = serverId to text
    }

    /** The destination is now [serverId]'s (null: none): the old model ends, a new one is made. */
    @Synchronized
    fun switch(serverId: String?) {
        val old = flow.value
        if (old != null && old.serverId == serverId) return
        // Ended before it is seen to be gone: nothing typed meanwhile starts a search.
        old?.close()
        flow.value = null
        if (serverId == null) return
        val text = start?.takeIf { it.first == serverId }?.second.orEmpty()
        start = null
        flow.value = make(serverId, text)
    }
}
