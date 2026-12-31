package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import kotlin.math.abs

/** A line of the list as laid out: its key, where it starts and how long it is (pixels). */
data class LaidOut(val key: String, val offset: Int, val size: Int)

/** A message row on screen, as reported: its id, and whether it was still being sent. */
data class OnScreen(val id: String, val pending: Boolean)

object VisibleRows {
    /**
     * The messages really on screen among the laid-out lines: at least half of a row inside the
     * viewport [start]..[end] (the list's own area, between the bars, the unread bar and the
     * composer), or, for a row taller than half the viewport, at least half the viewport.
     * Separators and the top are not messages. Lines composed ahead or kept beyond the
     * viewport count only by what lies inside it.
     */
    fun of(lines: List<LaidOut>, start: Int, end: Int, pending: (String) -> Boolean): List<OnScreen> {
        val viewport = end - start
        if (viewport <= 0) return emptyList()
        return lines.mapNotNull { line ->
            val id = TimelineItem.messageId(line.key) ?: return@mapNotNull null
            val inside = minOf(end, line.offset + line.size) - maxOf(start, line.offset)
            if (inside <= 0 || line.size <= 0) return@mapNotNull null
            val needed = minOf(line.size, viewport) / 2
            if (inside * 2 >= line.size || inside >= needed && line.size * 2 > viewport) OnScreen(id, pending(id)) else null
        }
    }
}

/**
 * Turns what the list shows into `Room.message_shown` reports ([report]): each row once per
 * appearance (again after it left the screen and came back), only while the room is visible.
 * A row reported while it was being sent is reported again once sent.
 *
 * A layout goes with the `viewing` of the snapshot it was drawn from, and so do its reports.
 * When that number is another one than the layout's before, everything reported before is
 * forgotten and the rows on screen are reported: the facade's one rule for all that makes
 * earlier reports worthless (the room shown again, a reconnect, a new first unread message, the
 * first page in place of saved rows, a new timeline). An app-made jump ([pause], then
 * [restart]) starts a new viewing too: the session hides and shows the room, and the layout of
 * the next snapshot reports where the jump landed.
 *
 * The facade takes all between two rows of one viewing for seen. So where a movement has passed a
 * message that nobody saw ([ReportGap]), a new viewing begins first too ([renew]), and the rows
 * are reported from the next snapshot. In a room that waits for nothing too: the server can say
 * later that a message between two reported rows is unread.
 *
 * Only the list itself calls [layout], and only with rows that are settled on screen
 * ([SettledRule]). [layoutGone] when that list leaves the composition, so that the one that
 * replaces it (a rotation) reports its rows. Not thread-safe: the session calls it under its
 * lock.
 */
class ShownReporter(private val renew: () -> Unit = {}, private val report: (id: String, viewing: ULong) -> Unit) {
    private var visible = false
    private var paused = false
    private var viewing: ULong? = null
    private val reported = HashSet<OnScreen>()

    /** The viewing that ended here: what is still laid out from it counts nothing. */
    private var over: ULong? = null

    /**
     * What was reported since the app last ended a viewing, each with the turn in which it was so
     * last. Kept when the number changes: the facade may have kept its own then or dropped it.
     */
    private val seen = HashMap<String, ReportGap.Told>()

    /** Grows with each number since the app last ended a viewing. */
    private var turn = 0

    /**
     * The rows on screen now, drawn from a snapshot of [viewing]. [loaded]: the messages of the
     * timeline, oldest first; null where nothing is judged by what lies between two rows (a
     * thread) or the layout is an older one's.
     */
    fun layout(rows: List<OnScreen>, viewing: ULong, loaded: List<MessageRow>? = null) {
        if (!visible || paused || viewing == over) return
        if (viewing != this.viewing) {
            this.viewing = viewing
            turn++
            reported.clear()
        }
        reported.retainAll(rows.toSet())
        if (rows.all { it in reported }) return
        if (loaded != null) {
            val shown = rows.mapTo(HashSet()) { it.id }
            if (ReportGap.starts(seen, shown, turn, loaded)) {
                ended()
                renew()
                return
            }
            for (row in loaded) if (row.id in shown) seen[row.id] = ReportGap.Told(row.tsMs, turn)
        }
        for (row in rows) {
            if (reported.add(row)) report(row.id, viewing)
        }
    }

    /** The room became visible ([visible] true) or hidden. */
    fun shown(visible: Boolean) {
        this.visible = visible
        ended()
    }

    /** The viewing ended: the room was hidden, or a new one begins. */
    private fun ended() {
        over = viewing
        seen.clear()
        turn = 0
        reported.clear()
    }

    /** The list that reported left the composition. */
    fun layoutGone() {
        reported.clear()
    }

    /** An app-made jump starts: layouts are not reported until [restart]. */
    fun pause() {
        paused = true
    }

    /** The jump ended: the next layout is reported in full. [renewed]: the room was hidden and shown for it. */
    fun restart(renewed: Boolean = false) {
        paused = false
        if (renewed) ended() else reported.clear()
    }
}

/**
 * Whether what the list shows counts as seen, frame by frame: it stands still with no finger on
 * it, or it has gone slowly under the finger for some time. A fling does neither; a quick flick is
 * over before, and a slow one is too quick. The iPhone's rule and numbers (`mobile/rules/seen.json`;
 * how they were measured: mobile/ios/README.md), its points being dp here ([density]: pixels of one).
 */
class SettledRule(private val density: Float) {
    private var lastNs = 0L
    private var lastLines: List<LaidOut>? = null
    private var lastFinger = false
    private var stood = 0

    /** How long each frame of the last [STRETCH_NS] took in which the finger held the list, and its way (dp). */
    private val steps = ArrayDeque<Pair<Long, Float>>()
    private var held = 0L

    /**
     * To be told of every frame while the list may move: when it was, its [lines] as laid out,
     * whether a [finger] is on the list and whether the list is [scrolling].
     */
    fun next(timeNs: Long, lines: List<LaidOut>, finger: Boolean, scrolling: Boolean): Boolean {
        val before = lastLines
        val time = timeNs - lastNs
        val held = finger && lastFinger
        val free = !finger && !lastFinger
        lastLines = lines
        lastNs = timeNs
        lastFinger = finger
        if (before == null) return false
        val way = way(before, lines)
        stood = if (way == 0 && free && !scrolling) stood + 1 else 0
        if (!held || way == null || !slow(time, way / density)) {
            steps.clear()
            this.held = 0
            return stood >= STILL
        }
        // Nobody knows how the list went during a frame that came late.
        this.held += minOf(time, STRETCH_NS)
        return this.held >= NEEDED_NS
    }

    /** How far the lines went (pixels), by one that both frames hold: a page above or a new message is no movement. Null: none is left. */
    private fun way(before: List<LaidOut>, now: List<LaidOut>): Int? {
        if (before.isEmpty() && now.isEmpty()) return 0
        val places = before.associate { it.key to it.offset }
        for (line in now) places[line.key]?.let { return abs(line.offset - it) }
        return null
    }

    private fun slow(time: Long, way: Float): Boolean {
        steps.addLast(time to way)
        var rest = STRETCH_NS
        var all = 0f
        var used = 0
        for ((t, w) in steps.asReversed()) {
            if (rest <= 0) break
            all += if (t > rest) w * rest / t else w
            rest -= t
            used++
        }
        while (steps.size > used) steps.removeFirst()
        return all <= SLOW * STRETCH_NS / 1e9f
    }

    private companion object {
        /** Frames without a movement that make a rest: between a drag and its fling the list says for a moment that it does not scroll. */
        const val STILL = 2

        /** Dp a second under a finger. */
        const val SLOW = 800f

        /** So long the list goes slowly with the finger before what it shows counts. */
        const val NEEDED_NS = 150_000_000L

        /** The speed is that of the last thirtieth of a second: a finger may move the list in every other frame only. */
        const val STRETCH_NS = 33_333_333L
    }
}

/** How the list stands in one frame, and the view it was drawn from. */
data class ListLook(
    val lines: List<LaidOut>,
    val start: Int,
    val end: Int,
    val scrolling: Boolean,
    val touching: Boolean,
    val pending: Set<String>,
    val epoch: ULong,
    val viewing: ULong,
)

/** The list's frames: what it shows is reported only once it has settled ([SettledRule]). */
class SeenFrames(density: Float) {
    private val rule = SettledRule(density)

    /** The last frame, if it was settled: what it showed needs no second report. */
    var look: ListLook? = null
        private set

    /** The frame at [timeNs] shows [now]; [report] is called when that counts and is new. Whether the next frame has to be judged too. */
    fun next(timeNs: Long, now: ListLook, report: () -> Unit): Boolean {
        val told = look
        val settled = rule.next(timeNs, now.lines, now.touching, now.scrolling)
        look = now.takeIf { settled }
        if (settled && now != told) report()
        return !settled || now.scrolling || now.touching
    }

    /** Reports once more what a list that has settled shows. */
    fun again(report: () -> Unit) {
        if (look != null) report()
    }
}

/**
 * Whether reporting rows could cover a message that was not on screen, as the iPhone's
 * `ReportGap` (`mobile/rules/seen.json`). With another number of the viewing the facade can have
 * dropped what it was told or kept it, so it counts from some number on that nobody here knows.
 */
object ReportGap {
    /** A message that was reported: its time, and in which turn (a number of the viewing) last. */
    data class Told(val atMs: Long, val turn: Int)

    /**
     * Whether a message of [loaded] (oldest first) lies between two others that were both
     * reported later than it, once [shown] is reported in [turn]. [reported]: all that was, also
     * what is gone by now.
     */
    fun starts(reported: Map<String, Told>, shown: Set<String>, turn: Int, loaded: List<MessageRow>): Boolean {
        if (reported.isEmpty() || shown.isEmpty()) return false
        // Never reported: 0.
        val turns = IntArray(loaded.size) { i -> loaded[i].id.let { if (it in shown) turn else reported[it]?.turn ?: 0 } }
        val present = loaded.mapTo(HashSet()) { it.id }
        val gone = reported.filterKeys { it !in present }.values.sortedBy { it.atMs }
        if (gone.size == reported.size) return true
        // What is gone stood somewhere among those of its time.
        val above = IntArray(loaded.size)
        var highest = 0
        var next = 0
        for (i in loaded.indices) {
            while (next < gone.size && gone[next].atMs <= loaded[i].tsMs) highest = maxOf(highest, gone[next++].turn)
            above[i] = highest
            highest = maxOf(highest, turns[i])
        }
        highest = 0
        next = gone.lastIndex
        for (i in loaded.indices.reversed()) {
            while (next >= 0 && gone[next].atMs >= loaded[i].tsMs) highest = maxOf(highest, gone[next--].turn)
            if (turns[i] < minOf(above[i], highest)) return true
            highest = maxOf(highest, turns[i])
        }
        return false
    }
}

object DividerRules {
    /**
     * The row the unread divider is drawn above: the facade's ([TimelineSnapshot.unreadDividerId]);
     * when it names none, the row it was drawn above before ([previous]) in the same timeline
     * ([sameEpoch]). The desktop keeps the divider while the room is open; the facade drops it
     * when the room becomes visible again with nothing new, which the app does for each jump
     * to the bottom ([RoomSession.endJump]) and which a menu or the notification shade over the
     * room does too. Drawing only: what counts as read goes by the facade's divider.
     */
    fun drawn(snapshot: TimelineSnapshot, previous: String?, sameEpoch: Boolean): String? =
        snapshot.unreadDividerId ?: previous.takeIf { sameEpoch }
}

/** The bar at the top of an unread room. */
data class UnreadBar(
    /** "N unread messages", or null: "Unread messages". */
    val count: Long?,
    /** Offers "jump to the first unread". */
    val canJump: Boolean,
) {
    val title: LocalizedText
        get() = count?.let { text("room_timeline.unread_count", "count" to it) } ?: text("room_timeline.unread")

    /** The one line it shows: a count is worth saying; without one, where a tap goes. */
    val words: LocalizedText
        get() = if (canJump && count == null) JUMP else title

    /** What a tap on [words] does, where they do not say it themselves. */
    val jumpLabel: LocalizedText?
        get() = JUMP.takeIf { canJump && words != it }

    private companion object {
        val JUMP = text("room_timeline.jump_first_unread")
    }
}

object UnreadBarRules {
    /**
     * The bar while the room is [visible] and waits to be marked read
     * ([TimelineSnapshot.reading]), as the desktop shows its bar: under `OlderMessages` (row (b));
     * under `FirstUnread` (row (c)) while the first unread row is not on screen ([firstShown]: its
     * report makes the facade say `NotWaiting` a round trip later) and not below the rows on
     * screen ([firstBelow]: the button to the bottom counts it, as the desktop shows no bar for
     * unread rows below the view). As on the desktop, no bar while the room's first page is still
     * loading (`loading_before` and not `first_page_loaded`, the desktop's `loading_before &&
     * !loaded`): the facade says `OlderMessages` until that page is in, also for a room whose
     * unread rows will all be on screen, and a live message or the user's own send during the
     * load gives the room rows before it is loaded. The desktop has no catch-up
     * state (its bar stays as the rows say) and shows none while a state is unexplained; these
     * waits are short as a rule (a catch-up ends once the reconnect's resync is in; a message's
     * subscription change comes before the message), so under `CatchingUp` and `AskingServer` a
     * bar that is not on screen yet shows only once the wait lasted ([TimelineView.waitedLong]),
     * so that each incoming message does not flash it; a bar already on screen stays.
     *
     * The number is said only where the server counts every message: a direct conversation
     * (Rocket.Chat's default `Unread_Count_DM`), from the room list's [row]; in a channel or
     * group the count is the mentions alone, so the bar has none there ([UnreadBar.words]). It offers
     * "jump to the first unread" when the facade names that row or while it may be older than
     * the loaded rows.
     */
    fun bar(
        row: RoomRow?,
        snapshot: TimelineSnapshot?,
        visible: Boolean,
        firstBelow: Boolean = false,
        firstShown: Boolean = false,
        waitedLong: Boolean = false,
    ): UnreadBar? {
        // Saved rows (docs/mobile.md, "Offline cache"): nothing is read from them, no bar.
        if (!visible || snapshot == null || snapshot.loadingBefore && !snapshot.firstPageLoaded || snapshot.savedRows) return null
        if (!shows(snapshot.reading, firstBelow, firstShown, waitedLong)) return null
        val counted = row != null &&
            (row.kind == RoomKind.Direct || row.kind == RoomKind.GroupDirect || row.kind == RoomKind.Omnichannel)
        val count = row?.indicator?.count?.toLong()?.takeIf { counted && it > 0 }
        return UnreadBar(count, canJump = snapshot.firstUnreadId != null || snapshot.reading == RoomReading.OLDER_MESSAGES)
    }

    /** Whether a visible room's bar shows in [reading] ([bar], which gives the other values' meaning). */
    fun shows(reading: RoomReading, firstBelow: Boolean, firstShown: Boolean, waitedLong: Boolean): Boolean {
        val firstOff = !firstBelow && !firstShown
        return when (reading) {
            RoomReading.NOT_WAITING -> false
            RoomReading.OLDER_MESSAGES -> true
            RoomReading.FIRST_UNREAD -> firstOff
            RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER -> waitedLong && firstOff
        }
    }

    /** Whether the room's wait is one the bar shows only once it lasted ([bar]). */
    fun shortWait(reading: RoomReading?): Boolean =
        reading == RoomReading.CATCHING_UP || reading == RoomReading.ASKING_SERVER

    /** How long the short wait [reading] lasts before a bar not on screen shows it ([shortWait]). */
    fun waitMs(reading: RoomReading): Long =
        if (reading == RoomReading.ASKING_SERVER) ASKING_WAIT_MS else SHORT_WAIT_MS

    /** How long a catch-up lasts before a bar not on screen shows it. */
    const val SHORT_WAIT_MS = 1_000L

    /**
     * How long a room asking the server lasts before a bar not on screen shows it: past the
     * facade's three seconds before it asks, so that a message deleted before it arrived (the
     * answer then marks the room) shows no bar over a room with nothing to read.
     */
    const val ASKING_WAIT_MS = 4_000L

    /** Whether the first unread row ([TimelineSnapshot.firstUnreadId]) is among the rows on screen ([onScreen], message ids). */
    fun firstShown(snapshot: TimelineSnapshot?, onScreen: Collection<String>): Boolean =
        snapshot?.firstUnreadId?.let { it in onScreen } ?: false

    /** Whether the first unread row ([TimelineSnapshot.firstUnreadId]) is newer than every row on screen ([onScreen], message ids). */
    fun firstBelow(snapshot: TimelineSnapshot?, onScreen: Collection<String>): Boolean {
        val first = snapshot?.firstUnreadId ?: return false
        if (onScreen.isEmpty()) return false
        var at = -1
        var newest = -1
        snapshot.rows.forEachIndexed { i, row ->
            if (row.id == first) at = i
            if (row.id in onScreen) newest = i
        }
        return at >= 0 && newest >= 0 && at > newest
    }
}

/** A step towards the first unread message ("jump to the first unread", the guide's row (b)). */
sealed interface JumpStep {
    /** Its row is loaded: scroll there. */
    data class ScrollTo(val id: String) : JumpStep

    /** It may be older than the loaded rows: load the next older page. */
    data object LoadOlder : JumpStep

    /** Nothing older to load and no divider: show the oldest loaded row. */
    data object Oldest : JumpStep
}

/**
 * The ids of the two oldest rows the server has, for telling one page from the next. A row that
 * waits here (failed, on its way) may be older than the loaded pages and stay on top of them, and
 * so may the first of the two, which a retry found on the server: a page then comes between them.
 */
val TimelineSnapshot.oldestSentIds: List<String>
    get() = rows.asSequence().filter { it.delivery == Delivery.Sent }.map { it.id }.take(2).toList()

object JumpRules {
    /**
     * The next step towards the first unread row as the facade names it
     * ([TimelineSnapshot.firstUnreadId]): load older pages while it may be older than them
     * (`OlderMessages`, the guide's row (b)), then scroll to it; the oldest row when it names
     * none.
     */
    fun next(snapshot: TimelineSnapshot): JumpStep {
        val first = snapshot.firstUnreadId
        return when {
            snapshot.reading == RoomReading.OLDER_MESSAGES && snapshot.hasMoreBefore -> JumpStep.LoadOlder
            first != null && snapshot.rows.any { it.id == first } -> JumpStep.ScrollTo(first)
            else -> JumpStep.Oldest
        }
    }

    /** Whether [after] is no longer the timeline [before] was (a page arrived, the start or a new timeline). */
    fun moved(before: TimelineSnapshot, after: TimelineSnapshot): Boolean =
        before.epoch != after.epoch ||
            before.oldestSentIds != after.oldestSentIds ||
            before.hasMoreBefore != after.hasMoreBefore ||
            before.reading != after.reading ||
            before.firstUnreadId != after.firstUnreadId

    /** At most this many pages are loaded for one jump. */
    const val MAX_PAGES = 40
}

/**
 * Asks for older messages when the top of the list is reached: once per reach (the oldest
 * loaded rows tell one reach from the next), not while a page loads, not after a failure (the
 * retry button asks again), not when the start is loaded.
 */
class PagingTrigger {
    private var last: String? = null

    /** [topVisible]: the top line (above the oldest message) is on screen. */
    fun shouldLoad(snapshot: TimelineSnapshot, topVisible: Boolean): Boolean {
        if (!topVisible || !snapshot.hasMoreBefore || snapshot.loadingBefore || snapshot.historyError != null) return false
        val key = LoadMoreRules.place(snapshot)
        if (key == last) return false
        last = key
        return true
    }
}

/**
 * Where the list stays when a new view replaces the one on screen. The list is laid out from
 * the bottom, so Compose keeps the bottom-most visible row by key: older rows added above and
 * new rows added below never move what the user looks at. Only a list that was at the bottom
 * follows the new messages, and a new epoch starts again at the bottom.
 */
object FollowRules {
    /** The list shows its newest row in full ([firstIndex] and [firstOffset] of the bottom line). */
    fun atBottom(firstIndex: Int, firstOffset: Int): Boolean = firstIndex == 0 && firstOffset <= 2

    /** Whether to scroll to the bottom when [new] replaces [old] ([wasAtBottom] before it). */
    fun scrollToBottom(old: TimelineView, new: TimelineView, wasAtBottom: Boolean): Boolean {
        if (old.snapshot == null || old.epoch != new.epoch) return true
        val oldNewest = old.items.firstOrNull()?.key
        val newNewest = new.items.firstOrNull()?.key
        return wasAtBottom && oldNewest != newNewest
    }
}

/**
 * What the list remembers between two views, kept with the room's session (not with the
 * composition), so that a rotation compares a new view against the one drawn before it: the
 * last view drawn and what was seen at the bottom.
 */
class ListFollow {
    private var drawn: TimelineView? = null
    private val below = BelowCounter()

    /** [view] is composed; [atBottom]: the list showed its newest row in full until now. Whether to go to the bottom. */
    fun next(view: TimelineView, atBottom: Boolean): Boolean {
        val old = drawn
        if (old === view) return false
        drawn = view
        return FollowRules.scrollToBottom(old ?: TimelineView.EMPTY, view, atBottom)
    }

    /** The list is at the bottom of [view]: everything there is seen. */
    fun atBottom(view: TimelineView) = below.atBottom(view)

    /** How many messages from others arrived below what was seen. */
    fun below(view: TimelineView): Int = below.below(view)
}

/**
 * What the room's list keeps between two compositions of one timeline ([epoch]: a rotation,
 * another screen over the room): where it was (the key of its bottom line and how far that
 * line was scrolled, or at the bottom) and what it follows. Plain data held by the session: no
 * Compose object and nothing that holds an activity, so it goes with the session. Main thread.
 */
class ListMemory(val epoch: ULong) {
    val follow = ListFollow()

    /** The messages that arrived and were not said to a screen reader yet. */
    val arrivals = ArrivalsSaid()
    private var key: String? = null
    private var offset = 0
    private val shownFlow = kotlinx.coroutines.flow.MutableStateFlow<Set<String>>(emptySet())

    /** The collapsed rows (ignored or blocked authors, by message id) the user showed: forgotten with the timeline. */
    val shown: kotlinx.coroutines.flow.StateFlow<Set<String>> = shownFlow

    /** A tap on the collapsed line of row [id]: it is shown, as on the desktop, until the timeline is new. */
    fun show(id: String) {
        shownFlow.value = shownFlow.value + id
    }
    private var atBottom = true

    /** The list shows line [key] (list index [index]) at the bottom, scrolled by [offset] (pixels). */
    fun place(key: String?, index: Int, offset: Int) {
        this.key = key
        this.offset = offset
        atBottom = key == null || FollowRules.atBottom(index, offset)
    }

    /** The list index and offset to start from in [view]: the bottom, or the line kept. */
    fun start(view: TimelineView): Pair<Int, Int> {
        if (atBottom) return 0 to 0
        val index = key?.let(view::indexOfKey) ?: return 0 to 0
        return index to offset
    }
}

/**
 * The "new messages below" count of the button to the bottom: messages from others newer than
 * the newest one the user had at the bottom. In a thread without replies that is its first message.
 */
class BelowCounter {
    private var seen: String? = null

    /** The list is at the bottom of [view]: everything there is seen. */
    fun atBottom(view: TimelineView) {
        val s = view.snapshot
        // Replies that are still to load are not new ones.
        val none = s != null && s.firstPageLoaded && !s.hasMoreBefore
        seen = s?.rows?.lastOrNull()?.id ?: if (none) s.thread?.parent?.id else null
    }

    fun reset() {
        seen = null
    }

    /** How many messages from others arrived below what was seen. */
    fun below(view: TimelineView): Int {
        val s = view.snapshot ?: return 0
        val rows = s.rows
        val mark = seen ?: return 0
        val at = rows.indexOfLast { it.id == mark }
        // The first message stands above every reply.
        if (at < 0 && s.thread?.parent?.id != mark) return 0
        return (at + 1 until rows.size).count { !rows[it].author.isMe && rows[it].delivery == Delivery.Sent }
    }
}
