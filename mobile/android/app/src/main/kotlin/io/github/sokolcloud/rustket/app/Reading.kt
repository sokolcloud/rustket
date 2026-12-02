package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot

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
 * Only layouts made while the room is visible count: becoming visible ([shown]) reports
 * nothing by itself (the rows of a layout from before, such as the one before the app went to
 * the background, may no longer be what is on screen), and the screen lays out again then. A
 * new timeline ([newEpoch]) forgets what was reported. An app-made jump ([pause], then
 * [restart] with the rows where it landed) starts a new viewing: the rows passed over were
 * never on screen, and the rows before the jump must not bracket them.
 *
 * Only the list itself calls [layout], and only with rows that are settled on screen
 * ([ReportGate]). [layoutGone] when that list leaves the composition, so that its rows are
 * never reported for a list that replaced it (a rotation). Not thread-safe: the session calls
 * it under its lock.
 */
class ShownReporter(private val report: (String) -> Unit) {
    private var visible = false
    private var paused = false
    private val reported = HashSet<OnScreen>()
    private val sinceShown = HashSet<String>()

    /** The rows on screen now. */
    fun layout(rows: List<OnScreen>) {
        if (!visible || paused) return
        reported.retainAll(rows.toSet())
        for (row in rows) {
            if (reported.add(row)) {
                sinceShown += row.id
                report(row.id)
            }
        }
    }

    /** The room became visible ([visible] true) or hidden: a new viewing. */
    fun shown(visible: Boolean) {
        if (this.visible == visible) return
        this.visible = visible
        reported.clear()
        sinceShown.clear()
    }

    /** The list that reported left the composition. */
    fun layoutGone() {
        reported.clear()
    }

    /** The timeline was replaced: nothing reported before counts. */
    fun newEpoch() {
        reported.clear()
        sinceShown.clear()
    }

    /** An app-made jump starts: layouts are not reported until [restart]. */
    fun pause() {
        paused = true
    }

    /** The jump ended with [rows] on screen (null: unknown, the next layout tells). */
    fun restart(rows: List<OnScreen>?) {
        paused = false
        reported.clear()
        sinceShown.clear()
        rows?.let(::layout)
    }

    /** Whether row [id] was reported since the room last became visible. */
    fun reportedSinceShown(id: String): Boolean = id in sinceShown
}

/** When the list's layout counts as on screen: settled, or following a finger (not in a fling or a jump). */
object ReportGate {
    fun settled(scrolling: Boolean, touching: Boolean): Boolean = !scrolling || touching
}

/** "Mark read" was asked while the room's row was [indicator], its last activity [lastActivityMs]. */
data class Dismissal(val indicator: Indicator, val lastActivityMs: Long?) {
    /**
     * Whether the bar stays hidden for [row]: it is still unread and nothing new came since (a
     * room unread only by its threads stays unread after the mark). A row read since, or a new
     * message, ends it.
     */
    fun holds(row: RoomRow): Boolean {
        if (!row.indicator.marked) return false
        return if (lastActivityMs != null) row.lastActivityMs == lastActivityMs else row.indicator == indicator
    }

    companion object {
        fun of(row: RoomRow) = Dismissal(row.indicator, row.lastActivityMs)
    }
}

/**
 * The first unread message as the app goes by it: [id] (null: none loaded), and whether it may
 * be older than the loaded rows ([mayBeOlder]: the guide's row (b)).
 */
data class FirstUnread(val id: String?, val mayBeOlder: Boolean) {
    companion object {
        /** The facade's divider. */
        fun of(snapshot: TimelineSnapshot): FirstUnread =
            FirstUnread(snapshot.unreadDividerId, snapshot.hasMoreBefore && JumpRules.firstUnreadMayBeOlder(snapshot))

        /**
         * The facade's divider, unless a "mark read" of ours left it behind ([mark]): while the
         * room stays visible the facade keeps the divider on the row it named before the mark,
         * which is read now; the first unread is then the first message from someone else
         * after the newest row of the mark, and it cannot be older than the loaded rows.
         */
        fun of(snapshot: TimelineSnapshot, mark: MarkPoint?): FirstUnread =
            if (mark != null && mark.holds(snapshot)) FirstUnread(mark.firstAfter(snapshot), false) else of(snapshot)
    }
}

/**
 * A "mark read" of ours: the divider then ([divider], null when there was none) and the newest
 * row then ([newest]), in timeline [epoch]. It [holds] while the facade's divider is still that
 * one in that timeline (the facade moves it only when the room becomes visible again).
 */
data class MarkPoint(val epoch: ULong, val divider: String?, val newest: String?) {
    fun holds(snapshot: TimelineSnapshot): Boolean = snapshot.epoch == epoch && snapshot.unreadDividerId == divider

    /** The first message from someone else after [newest] (null: none loaded, or that row is gone). */
    fun firstAfter(snapshot: TimelineSnapshot): String? {
        val rows = snapshot.rows
        val from = if (newest == null) 0 else rows.indexOfFirst { it.id == newest }.takeIf { it >= 0 }?.plus(1) ?: return null
        for (i in from until rows.size) {
            val row = rows[i]
            if (!row.author.isMe && row.delivery == Delivery.Sent) return row.id
        }
        return null
    }

    companion object {
        fun of(snapshot: TimelineSnapshot): MarkPoint =
            MarkPoint(snapshot.epoch, snapshot.unreadDividerId, snapshot.rows.lastOrNull()?.id)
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
}

object UnreadBarRules {
    /**
     * The bar while the room is [visible] and its row in the room list ([row]) is unread
     * (`Indicator.marked`), unless the divider's row was reported since the room became visible
     * ([dividerReported]), the divider's row is below the rows on screen ([dividerBelow]: the
     * button to the bottom counts it, as the desktop shows no bar for unread rows below the
     * view), or the user asked to mark it read and nothing came since ([dismissed]). The guide's
     * rule (docs/mobile.md, Rooms): the app cannot see whether the room waits, so it follows the
     * room list.
     *
     * The number is said only where the server counts every message: a direct conversation
     * (Rocket.Chat's default `Unread_Count_DM`); in a channel or group the count is the mentions
     * alone, so the bar says "Unread messages" there.
     *
     * [first]: the first unread as the session goes by it (the facade's divider, or the first
     * message after a mark of ours, [FirstUnread.of]); [dividerReported] and [dividerBelow]
     * are about that row.
     */
    fun bar(
        row: RoomRow?,
        snapshot: TimelineSnapshot?,
        visible: Boolean,
        dividerReported: Boolean,
        dismissed: Dismissal?,
        dividerBelow: Boolean = false,
        first: FirstUnread? = null,
    ): UnreadBar? {
        if (!visible || row == null || snapshot == null) return null
        val indicator = row.indicator
        if (!indicator.marked || dividerReported || dividerBelow || dismissed?.holds(row) == true) return null
        val counted = row.kind == RoomKind.Direct || row.kind == RoomKind.GroupDirect || row.kind == RoomKind.Omnichannel
        val count = indicator.count.toLong().takeIf { counted && it > 0 }
        val unread = first ?: FirstUnread.of(snapshot)
        return UnreadBar(count, canJump = unread.id != null || unread.mayBeOlder)
    }

    /** Whether the row [divider] (the facade's divider by default) is newer than every row on screen ([onScreen], message ids). */
    fun dividerBelow(
        snapshot: TimelineSnapshot?,
        onScreen: Collection<String>,
        divider: String? = snapshot?.unreadDividerId,
    ): Boolean {
        if (snapshot == null || divider == null) return false
        if (onScreen.isEmpty()) return false
        var at = -1
        var newest = -1
        snapshot.rows.forEachIndexed { i, row ->
            if (row.id == divider) at = i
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

object JumpRules {
    /**
     * Whether the first unread may be older than the loaded rows (the guide's row (b)): no row
     * from someone else precedes the divider, or there is no divider while the room is unread.
     */
    fun firstUnreadMayBeOlder(snapshot: TimelineSnapshot): Boolean {
        val divider = snapshot.unreadDividerId ?: return true
        for (row in snapshot.rows) {
            if (row.id == divider) return true
            if (!row.author.isMe) return false
        }
        return true
    }

    /** The next step towards [first] (the facade's divider by default). */
    fun next(snapshot: TimelineSnapshot, first: FirstUnread = FirstUnread.of(snapshot)): JumpStep {
        val divider = first.id
        val loaded = divider != null && snapshot.rows.any { it.id == divider }
        return when {
            first.mayBeOlder -> JumpStep.LoadOlder
            loaded -> JumpStep.ScrollTo(divider)
            else -> JumpStep.Oldest
        }
    }

    /** Whether [after] is no longer the timeline [before] was (a page arrived, the start or a new timeline). */
    fun moved(before: TimelineSnapshot, after: TimelineSnapshot): Boolean =
        before.epoch != after.epoch ||
            before.rows.firstOrNull()?.id != after.rows.firstOrNull()?.id ||
            before.hasMoreBefore != after.hasMoreBefore ||
            before.unreadDividerId != after.unreadDividerId

    /** At most this many pages are loaded for one jump. */
    const val MAX_PAGES = 40
}

/**
 * Asks for older messages when the top of the list is reached: once per reach (the oldest
 * loaded row tells one reach from the next), not while a page loads, not after a failure (the
 * retry button asks again), not when the start is loaded.
 */
class PagingTrigger {
    private var last: String? = null

    /** [topVisible]: the top line (above the oldest message) is on screen. */
    fun shouldLoad(snapshot: TimelineSnapshot, topVisible: Boolean): Boolean {
        if (!topVisible || !snapshot.hasMoreBefore || snapshot.loadingBefore || snapshot.historyError != null) return false
        val key = "${snapshot.epoch}:${snapshot.rows.firstOrNull()?.id}"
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
    private var key: String? = null
    private var offset = 0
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
 * the newest one the user had at the bottom.
 */
class BelowCounter {
    private var seen: String? = null

    /** The list is at the bottom of [view]: everything there is seen. */
    fun atBottom(view: TimelineView) {
        seen = view.snapshot?.rows?.lastOrNull()?.id
    }

    fun reset() {
        seen = null
    }

    /** How many messages from others arrived below what was seen. */
    fun below(view: TimelineView): Int {
        val rows = view.snapshot?.rows ?: return 0
        val mark = seen ?: return 0
        val at = rows.indexOfLast { it.id == mark }
        if (at < 0) return 0
        return (at + 1 until rows.size).count { !rows[it].author.isMe && rows[it].delivery == Delivery.Sent }
    }
}
