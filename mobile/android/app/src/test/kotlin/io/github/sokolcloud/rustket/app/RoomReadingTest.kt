package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.RoomKind
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What counts as on screen and is reported; paging; staying in place; the unread bar; the jump. */
class RoomReadingTest {
    private val utc = ZoneId.of("UTC")

    private fun line(key: String, offset: Int, size: Int = 100) = LaidOut(key, offset, size)

    @Test
    fun onlyRowsReallyInsideTheViewportCount() {
        val lines = listOf(
            line("m:a", -60), // 40 of 100 inside: not shown
            line("m:b", -50), // half inside: shown
            line("d:2026-12-02", 50, 30), // a separator is no message
            line("m:c", 80),
            line("m:d", 950, 100), // 50 of 100 inside the 1000 px viewport
            line("m:e", 980, 100), // 20 inside
            line("m:f", 1000, 100), // composed ahead, outside
            line("top", 1100, 40),
        )
        val shown = VisibleRows.of(lines, 0, 1000) { it == "c" }
        assertEquals(listOf(OnScreen("b", false), OnScreen("c", true), OnScreen("d", false)), shown)
        // A row taller than the list counts once half the list shows it.
        assertEquals(listOf("tall"), VisibleRows.of(listOf(line("m:tall", -2000, 3000)), 0, 1000) { false }.map { it.id })
        assertTrue(VisibleRows.of(listOf(line("m:tall", -2000, 2400)), 0, 1000) { false }.isEmpty())
        // No room for the list (the keyboard took it): nothing.
        assertTrue(VisibleRows.of(lines, 0, 0) { false }.isEmpty())
    }

    @Test
    fun eachRowIsReportedOncePerAppearanceAndOnlyWhileVisible() {
        val reports = mutableListOf<String>()
        val r = ShownReporter { reports += it }
        val a = OnScreen("a", false)
        val b = OnScreen("b", false)
        val c = OnScreen("c", false)
        // Hidden (the app in the background, another screen over the room): nothing.
        r.layout(listOf(a, b))
        assertEquals(emptyList<String>(), reports)
        // Visible: nothing by itself (that layout may be stale); the next layout is reported.
        r.shown(true)
        assertEquals(emptyList<String>(), reports)
        r.layout(listOf(a, b))
        assertEquals(listOf("a", "b"), reports)
        // The same layout again, or a row added: only the new one.
        r.layout(listOf(a, b))
        r.layout(listOf(a, b, c))
        assertEquals(listOf("a", "b", "c"), reports)
        // a leaves the screen and comes back: reported again.
        r.layout(listOf(b, c))
        r.layout(listOf(a, b, c))
        assertEquals(listOf("a", "b", "c", "a"), reports)
        assertTrue(r.reportedSinceShown("c"))
        // Hidden again, then visible: the rows laid out then count again.
        r.shown(false)
        r.layout(listOf(b))
        assertFalse(r.reportedSinceShown("c"))
        assertEquals(4, reports.size)
        r.shown(true)
        r.layout(listOf(b))
        assertEquals(listOf("a", "b", "c", "a", "b"), reports)
        // A pending row is reported again once sent.
        r.layout(listOf(b, OnScreen("p", true)))
        r.layout(listOf(b, OnScreen("p", false)))
        assertEquals(listOf("p", "p"), reports.drop(5))
        // A new epoch: nothing reported again by itself, nothing reported before counts.
        r.newEpoch()
        assertEquals(7, reports.size)
        assertFalse(r.reportedSinceShown("b"))
        r.layout(listOf(b))
        assertEquals(listOf("b"), reports.drop(7))
        // The list that reported left (a rotation): its rows are reported again by the next one.
        r.layoutGone()
        r.layout(listOf(b))
        assertEquals(listOf("b", "b"), reports.drop(7))
        // A jump: nothing while it moves, then only where it landed, as a new viewing.
        r.pause()
        r.layout(listOf(c))
        assertEquals(9, reports.size)
        r.restart(listOf(OnScreen("z", false)))
        assertEquals(listOf("z"), reports.drop(9))
        assertFalse(r.reportedSinceShown("b"))
        assertTrue(r.reportedSinceShown("z"))
        r.pause()
        r.restart(null)
        r.layout(listOf(c))
        assertEquals(listOf("z", "c"), reports.drop(9))
    }

    @Test
    fun onlyASettledListOrOneUnderAFingerReports() {
        assertTrue(ReportGate.settled(scrolling = false, touching = false))
        assertTrue(ReportGate.settled(scrolling = true, touching = true))
        assertFalse("a fling or a jump", ReportGate.settled(scrolling = true, touching = false))
    }

    @Test
    fun theRoomIsOnScreenOnlyResumedFocusedAndUncovered() {
        val said = mutableListOf<Boolean>()
        val p = RoomPresence({ said += it }, covered = false)
        p.resumed(true)
        // Not focused yet (the window comes up): not on screen.
        assertEquals(listOf(false), said)
        p.focused(true)
        assertEquals(true, said.last())
        // The notification shade, a menu, another window in front: hidden; back: shown.
        p.focused(false)
        assertEquals(false, said.last())
        p.focused(true)
        assertEquals(true, said.last())
        // A dialog of the app.
        p.covered(true)
        assertEquals(false, said.last())
        p.covered(false)
        assertEquals(true, said.last())
        // Paused (background, screen off, another activity).
        p.resumed(false)
        assertEquals(false, said.last())
        p.resumed(true)
        assertEquals(true, said.last())
        // The screen left.
        p.gone()
        assertEquals(false, said.last())
        p.focused(false)
        p.focused(true)
        assertEquals(false, said.last())
    }

    @Test
    fun aLinkOpensOnlyItsAddressForTheFacadesSchemesAndSaysWhenNothingCan() {
        val started = mutableListOf<String>()
        val told = mutableListOf<io.github.sokolcloud.rustket.ffi.LocalizedText>()
        var can = true
        val o = LinkOpener({ started += it; can }, { told += it })
        o.open("https://example.com/a")
        o.open("javascript:alert(1)")
        o.open("intent://x")
        o.open("file:///etc/passwd")
        assertEquals(listOf("https://example.com/a"), started)
        assertTrue(told.isEmpty())
        can = false
        o.open("mailto:a@example.com")
        assertEquals(listOf(text("mobile.room.no_app_for_link")), told)
        assertResolvable(told.single())
    }

    @Test
    fun olderMessagesAreAskedForOncePerReachOfTheTop() {
        val t = PagingTrigger()
        val page = timeline(message("a", 1), message("b", 2), more = true)
        assertFalse("top not on screen", t.shouldLoad(page, topVisible = false))
        assertTrue(t.shouldLoad(page, topVisible = true))
        // Still at the top with the same rows: not again, whatever the layout does.
        assertFalse(t.shouldLoad(page, topVisible = true))
        assertFalse(t.shouldLoad(page.copy(loadingBefore = true), topVisible = true))
        // The page arrived and the top is still on screen (a short page): the next one.
        val older = timeline(message("0", 0), message("a", 1), message("b", 2), more = true)
        assertTrue(t.shouldLoad(older, topVisible = true))
        // A failure: only "retry" asks again; the start: nothing.
        val failed = timeline(message("-1", -1), message("0", 0), more = true, error = ErrorInfo(ErrorKind.Network, null))
        assertFalse(t.shouldLoad(failed, topVisible = true))
        assertFalse(t.shouldLoad(timeline(message("x", 0)), topVisible = true))
        // A new epoch with the same oldest row is another reach.
        assertTrue(t.shouldLoad(older.copy(epoch = 2u), topVisible = true))
    }

    @Test
    fun theFirstUnreadMayBeOlderUntilARowFromSomeoneElsePrecedesTheDivider() {
        // Row (b): no divider while unread, or only the user's own rows before the divider.
        assertTrue(JumpRules.firstUnreadMayBeOlder(timeline(message("a", 1), more = true)))
        assertTrue(JumpRules.firstUnreadMayBeOlder(timeline(message("mine", 1, me = true), message("u", 2), divider = "u", more = true)))
        assertFalse(JumpRules.firstUnreadMayBeOlder(timeline(message("other", 1), message("u", 2), divider = "u", more = true)))
        assertEquals(JumpStep.LoadOlder, JumpRules.next(timeline(message("mine", 1, me = true), message("u", 2), divider = "u", more = true)))
        assertEquals(JumpStep.ScrollTo("u"), JumpRules.next(timeline(message("other", 1), message("u", 2), divider = "u", more = true)))
        assertEquals(JumpStep.ScrollTo("u"), JumpRules.next(timeline(message("mine", 1, me = true), message("u", 2), divider = "u")))
        assertEquals(JumpStep.LoadOlder, JumpRules.next(timeline(message("a", 1), more = true)))
        assertEquals(JumpStep.Oldest, JumpRules.next(timeline(message("a", 1))))
        // A page arrived (a new oldest row), the start, or a new timeline: moved; the same rows: not.
        val before = timeline(message("a", 1), more = true)
        assertFalse(JumpRules.moved(before, before.copy(loadingBefore = true)))
        assertTrue(JumpRules.moved(before, timeline(message("0", 0), message("a", 1), more = true)))
        assertTrue(JumpRules.moved(before, timeline(message("a", 1))))
        assertTrue(JumpRules.moved(before, before.copy(epoch = 2u)))
    }

    @Test
    fun theListFollowsTheBottomOnlyWhenItWasThere() {
        assertTrue(FollowRules.atBottom(0, 0))
        assertTrue(FollowRules.atBottom(0, 2))
        assertFalse(FollowRules.atBottom(0, 40))
        assertFalse(FollowRules.atBottom(3, 0))
        val one = TimelineView.of(timeline(message("a", 1)), utc)
        val two = TimelineView.of(timeline(message("a", 1), message("b", 2)), utc)
        // Pinned at the bottom: a new message is followed.
        assertTrue(FollowRules.scrollToBottom(one, two, wasAtBottom = true))
        // Scrolled up: the list does not move.
        assertFalse(FollowRules.scrollToBottom(one, two, wasAtBottom = false))
        // Older rows prepended (the newest stays): nothing to do, also at the bottom.
        val older = TimelineView.of(timeline(message("0", 0), message("a", 1)), utc)
        assertFalse(FollowRules.scrollToBottom(one, older, wasAtBottom = true))
        // A new epoch drops the position; the first view starts at the bottom.
        assertTrue(FollowRules.scrollToBottom(one, TimelineView.of(timeline(message("a", 1), epoch = 2u), utc), wasAtBottom = false))
        assertTrue(FollowRules.scrollToBottom(TimelineView.EMPTY, one, wasAtBottom = false))
    }

    @Test
    fun theListFollowsAcrossARotation() {
        val f = ListFollow()
        val one = TimelineView.of(timeline(message("a", 1)), utc)
        val two = TimelineView.of(timeline(message("a", 1), message("b", 2)), utc)
        f.next(one, atBottom = true)
        f.atBottom(one)
        // The same view drawn again (a recomposition): nothing to do.
        assertFalse(f.next(one, atBottom = true))
        // The message came while the old composition was gone (a rotation): the new one still
        // compares with the view drawn before and follows.
        assertTrue(f.next(two, atBottom = true))
        // Scrolled up: the count below survives as well.
        val three = TimelineView.of(timeline(message("a", 1), message("b", 2), message("c", 3)), utc)
        assertFalse(f.next(three, atBottom = false))
        assertEquals(2, f.below(three))
    }

    @Test
    fun theButtonToTheBottomCountsWhatArrivedBelowFromOthers() {
        val c = BelowCounter()
        val first = TimelineView.of(timeline(message("a", 1)), utc)
        c.atBottom(first)
        val later = TimelineView.of(
            timeline(message("a", 1), message("b", 2), message("mine", 3, me = true), message("c", 4), message("s", 5, delivery = Delivery.Sending)),
            utc,
        )
        assertEquals(2, c.below(later))
        c.atBottom(later)
        assertEquals(0, c.below(later))
        c.reset()
        assertEquals(0, c.below(later))
    }

    private val unread = Indicator(0u, null, dot = false, highlighted = true, marked = true)

    @Test
    fun theUnreadBarFollowsTheRoomListWhileTheRoomIsVisible() {
        val snapshot = timeline(message("o", 1), message("u", 2), divider = "u")
        val channel = row("R", indicator = unread)
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, snapshot, true, false, null))
        // Not visible, read, the divider's row seen, or "mark read" asked while the row is unchanged: no bar.
        assertNull(UnreadBarRules.bar(channel, snapshot, false, false, null))
        assertNull(UnreadBarRules.bar(row("R"), snapshot, true, false, null))
        assertNull(UnreadBarRules.bar(channel, snapshot, true, true, null))
        val dismissed = Dismissal.of(channel)
        assertNull(UnreadBarRules.bar(channel, snapshot, true, false, dismissed))
        // A thread left unread after the mark changes the look, not the last activity: still hidden.
        assertNull(UnreadBarRules.bar(channel.copy(indicator = unread.copy(variant = BadgeVariant.THREAD)), snapshot, true, false, dismissed))
        // Something new after the mark (a plain message looks the same in a channel): the bar is back.
        val more = unread.copy(count = 1u, variant = BadgeVariant.MENTION)
        assertTrue(UnreadBarRules.bar(row("R", indicator = more).copy(lastActivityMs = 2_000L), snapshot, true, false, dismissed) != null)
        assertTrue(UnreadBarRules.bar(channel.copy(lastActivityMs = 2_000L), snapshot, true, false, dismissed) != null)
        // Read since, then unread again with the same look and time: the mark no longer holds.
        assertFalse(dismissed.holds(row("R")))
        // Without a last activity the look decides.
        val noTime = Dismissal(unread, null)
        assertTrue(noTime.holds(channel.copy(lastActivityMs = null)))
        assertFalse(noTime.holds(row("R", indicator = more)))
        // The divider's row below every row on screen: the button to the bottom counts it, no bar.
        assertNull(UnreadBarRules.bar(channel, snapshot, true, false, null, dividerBelow = true))
        assertTrue(UnreadBarRules.dividerBelow(snapshot, setOf("o")))
        assertFalse(UnreadBarRules.dividerBelow(snapshot, setOf("o", "u")))
        assertFalse(UnreadBarRules.dividerBelow(snapshot, emptySet()))
        assertFalse(UnreadBarRules.dividerBelow(timeline(message("o", 1)), setOf("o")))
        // A channel's count is its mentions: no number; a direct conversation counts every message.
        assertEquals(null, UnreadBarRules.bar(row("R", indicator = more), snapshot, true, false, null)?.count)
        val dm = row("D", kind = RoomKind.Direct, indicator = unread.copy(count = 3u, variant = BadgeVariant.UNREAD))
        assertEquals(3L, UnreadBarRules.bar(dm, snapshot, true, false, null)?.count)
        assertEquals(text("room_timeline.unread_count", "count" to 3L), UnreadBar(3, true).title)
        assertEquals(text("room_timeline.unread"), UnreadBar(null, true).title)
        assertResolvable(UnreadBar(3, true).title)
        assertResolvable(UnreadBar(null, true).title)
        // No divider and nothing older: only "mark read".
        assertEquals(UnreadBar(null, canJump = false), UnreadBarRules.bar(channel, timeline(message("a", 1)), true, false, null))
        // No divider but older history: the first unread may be there.
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, timeline(message("a", 1), more = true), true, false, null))
    }

    @Test
    fun afterAMarkOfOursTheFirstUnreadIsWhatCameAfterIt() {
        // Marked with the divider on "u" and "n0" the newest row; the facade keeps the divider on "u".
        val atMark = timeline(message("o", 1, me = true), message("u", 2), message("n0", 3), divider = "u", more = true)
        val mark = MarkPoint.of(atMark)
        assertEquals(MarkPoint(1u, "u", "n0"), mark)
        assertEquals(FirstUnread(null, false), FirstUnread.of(atMark, mark))
        val later = timeline(
            message("o", 1, me = true), message("u", 2), message("n0", 3), message("mine", 4, me = true),
            message("s", 5, delivery = Delivery.Sending), message("n1", 6), message("n2", 7),
            divider = "u",
            more = true,
        )
        // Not the old divider's row (read), not older pages: the first message from someone else after the mark.
        assertEquals(FirstUnread("n1", false), FirstUnread.of(later, mark))
        assertEquals(JumpStep.ScrollTo("n1"), JumpRules.next(later, FirstUnread.of(later, mark)))
        // Without the mark: the facade's divider, which may be older still.
        assertEquals(FirstUnread("u", true), FirstUnread.of(later, null))
        assertEquals(JumpStep.LoadOlder, JumpRules.next(later))
        // The bar: no jump while nothing came after the mark; the new row below the screen: no bar.
        val channel = row("R", indicator = unread)
        assertEquals(UnreadBar(null, canJump = false), UnreadBarRules.bar(channel, atMark, true, false, null, false, FirstUnread.of(atMark, mark)))
        assertTrue(UnreadBarRules.dividerBelow(later, setOf("u", "n0"), "n1"))
        assertFalse(UnreadBarRules.dividerBelow(later, setOf("n0", "n1"), "n1"))
        // The facade moved its divider (shown again) or a new timeline: the mark no longer holds.
        assertEquals(FirstUnread("n1", false), FirstUnread.of(later.copy(unreadDividerId = "n1"), mark))
        assertFalse(mark.holds(later.copy(unreadDividerId = "n1")))
        assertFalse(mark.holds(later.copy(epoch = 2u)))
        // A mark with no divider holds while there is none; the row of the mark gone: nothing to jump to.
        val none = MarkPoint.of(timeline(message("a", 1), more = true))
        assertEquals(FirstUnread("b", false), FirstUnread.of(timeline(message("a", 1), message("b", 2), more = true), none))
        assertEquals(FirstUnread(null, false), FirstUnread.of(timeline(message("b", 2), more = true), none))
    }

    @Test
    fun theDividerStaysWhereItWasWhileTheFacadeNamesNone() {
        val read = timeline(message("a", 1), message("u", 2), divider = "u")
        // Shown again with nothing new (a jump to the bottom, a menu): the facade drops it, the drawing keeps it.
        assertEquals("u", DividerRules.drawn(read.copy(unreadDividerId = null), "u", sameEpoch = true))
        assertEquals("u", DividerRules.drawn(read, null, sameEpoch = true))
        // A new divider replaces it; a new timeline forgets it.
        assertEquals("n", DividerRules.drawn(read.copy(unreadDividerId = "n"), "u", sameEpoch = true))
        assertNull(DividerRules.drawn(read.copy(unreadDividerId = null), "u", sameEpoch = false))
        val view = TimelineView.of(read.copy(unreadDividerId = null), utc, divider = "u")
        assertEquals(TimelineItem.Divider("u"), view.items[1])
    }

    @Test
    fun theListKeepsItsPlaceAsPlainData() {
        val view = TimelineView.of(timeline(message("a", 1), message("b", 2), message("c", 3)), utc)
        val m = ListMemory(1u)
        // Fresh, or at the bottom: starts at the bottom (a message that came meanwhile is followed).
        assertEquals(0 to 0, m.start(view))
        m.place(TimelineItem.messageKey("c"), 0, 1)
        assertEquals(0 to 0, m.start(view))
        // Scrolled up: the same line where it was, found by its key in the view of now.
        m.place(TimelineItem.messageKey("b"), 1, 37)
        assertEquals(1 to 37, m.start(view))
        val newer = TimelineView.of(timeline(message("a", 1), message("b", 2), message("c", 3), message("d", 4)), utc)
        assertEquals(2 to 37, m.start(newer))
        // The line gone: the bottom.
        assertEquals(0 to 0, m.start(TimelineView.of(timeline(message("a", 1)), utc)))
        // Nothing that could hold a screen: no Compose or Android object among the fields kept
        // by the session for the list (the list's state lives only in its composition).
        for (type in listOf(RoomSession::class.java, ListMemory::class.java, ListFollow::class.java, BelowCounter::class.java)) {
            for (field in type.declaredFields) {
                val name = field.type.name
                assertFalse("${type.simpleName}.${field.name}: $name", name.startsWith("androidx.") || name.startsWith("android."))
            }
        }
    }
}
