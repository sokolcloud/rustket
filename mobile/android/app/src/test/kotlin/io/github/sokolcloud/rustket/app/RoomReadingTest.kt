package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import java.io.File
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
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
        val r = ShownReporter { id, viewing -> reports += "$id@$viewing" }
        val a = OnScreen("a", false)
        val b = OnScreen("b", false)
        val c = OnScreen("c", false)
        fun new(): List<String> = reports.toList().also { reports.clear() }
        // Hidden (the app in the background, another screen over the room): nothing.
        r.layout(listOf(a, b), 1u)
        assertEquals(emptyList<String>(), new())
        // Visible: nothing by itself; the next layout is reported.
        r.shown(true)
        assertEquals(emptyList<String>(), new())
        r.layout(listOf(a, b), 1u)
        assertEquals(listOf("a@1", "b@1"), new())
        // The same layout again, or a row added: only the new one.
        r.layout(listOf(a, b), 1u)
        r.layout(listOf(a, b, c), 1u)
        assertEquals(listOf("c@1"), new())
        // a leaves the screen and comes back: reported again.
        r.layout(listOf(b, c), 1u)
        r.layout(listOf(a, b, c), 1u)
        assertEquals(listOf("a@1"), new())
        // A pending row is reported again once sent.
        r.layout(listOf(b, OnScreen("p", true)), 1u)
        r.layout(listOf(b, OnScreen("p", false)), 1u)
        assertEquals(listOf("p@1", "p@1"), new())
        // The list that reported left (a rotation): its rows are reported again by the next one.
        r.layoutGone()
        r.layout(listOf(b), 1u)
        assertEquals(listOf("b@1"), new())
    }

    @Test
    fun anotherViewingForgetsWhatWasReported() {
        val reports = mutableListOf<String>()
        val r = ShownReporter { id, viewing -> reports += "$id@$viewing" }
        val a = OnScreen("a", false)
        val b = OnScreen("b", false)
        fun new(): List<String> = reports.toList().also { reports.clear() }
        r.shown(true)
        r.layout(listOf(a, b), 4u)
        assertEquals(listOf("a@4", "b@4"), new())
        // The same rows laid out from a snapshot of another viewing: all of them again, once.
        r.layout(listOf(a, b), 7u)
        r.layout(listOf(a, b), 7u)
        assertEquals(listOf("a@7", "b@7"), new())
        // Hidden and shown: nothing by itself; the facade's next viewing asks for the rows.
        r.shown(false)
        r.layout(listOf(a), 7u)
        r.shown(true)
        assertEquals(emptyList<String>(), new())
        r.layout(listOf(b), 8u)
        assertEquals(listOf("b@8"), new())
        // A jump: nothing while it moves, also of a new viewing; then where it landed.
        r.pause()
        r.layout(listOf(a), 9u)
        assertEquals(emptyList<String>(), new())
        r.restart()
        assertEquals(emptyList<String>(), new())
        r.layout(listOf(a), 9u)
        assertEquals(listOf("a@9"), new())
    }

    /** The list asks for the reports of another viewing itself: no line moves for it. */
    @Test
    fun theListLaysOutAgainForAnotherViewing() {
        val screen = File("src/main/kotlin/io/github/sokolcloud/rustket/ui/RoomScreen.kt").readText()
        assertTrue(screen.contains("LaunchedEffect(session, listState, view.viewing, relayout) {"))
        // Each layout names the viewing of the view it was drawn from.
        assertEquals(2, Regex("""session\.layout\((.*)\b(drawn|currentView)\.epoch, \2\.viewing\)""").findAll(screen).count())
        assertEquals(2, Regex("""session\.layout\(""").findAll(screen).count())
        // And only what a list shows that has settled ([SeenFrames], SeenTest).
        assertEquals(2, Regex("""seen\.(next|again)(\(.*\))? \{ session\.layout\(""").findAll(screen).count())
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

    /** A message that failed days ago stands above the loaded pages: each page is a reach of its own. */
    @Test
    fun aFailedRowAboveThePagesDoesNotStopThePaging() {
        val failed = message("f", -9, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        val one = timeline(failed, message("b", 2), more = true)
        val two = timeline(failed, message("a", 1), message("b", 2), more = true)
        val t = PagingTrigger()
        assertTrue(t.shouldLoad(one, topVisible = true))
        assertFalse(t.shouldLoad(one, topVisible = true))
        assertTrue(t.shouldLoad(two, topVisible = true))
        assertNull("a page came", LoadMoreRules.stalled(one, two))
        assertNotNull("nothing came", LoadMoreRules.stalled(one, one))
        assertTrue(JumpRules.moved(one, two))
        assertFalse(JumpRules.moved(one, one))
    }

    /** A retry found that an old message had arrived: sent, it still stands far above the loaded pages. */
    @Test
    fun aFoundRowAboveThePagesDoesNotStopThePaging() {
        val found = message("f", -9)
        val pages = listOf(
            timeline(found, message("c", 3), more = true),
            timeline(found, message("b", 2), message("c", 3), more = true),
            timeline(found, message("a", 1), message("b", 2), message("c", 3), more = true),
        )
        val t = PagingTrigger()
        for (page in pages) {
            assertTrue(t.shouldLoad(page, topVisible = true))
            assertFalse(t.shouldLoad(page, topVisible = true))
            assertNotNull("nothing came", LoadMoreRules.stalled(page, page))
            assertFalse(JumpRules.moved(page, page))
        }
        for ((one, two) in pages.zipWithNext()) {
            assertNull("a page came", LoadMoreRules.stalled(one, two))
            assertTrue(JumpRules.moved(one, two))
        }
    }

    @Test
    fun theJumpGoesWhereTheFacadeSaysTheFirstUnreadIs() {
        // Older pages while the facade says the first unread may be older (row (b)).
        val older = timeline(message("a", 1), more = true, reading = RoomReading.OLDER_MESSAGES)
        assertEquals(JumpStep.LoadOlder, JumpRules.next(older))
        // Its row, not the divider's: after a mark and a new message the divider names a read row.
        val waiting = timeline(
            message("o", 1), message("u", 2), message("n1", 3),
            divider = "u",
            more = true,
            reading = RoomReading.FIRST_UNREAD,
            firstUnread = "n1",
        )
        assertEquals(JumpStep.ScrollTo("n1"), JumpRules.next(waiting))
        // Named but not loaded (cannot be), or none named: the oldest row.
        assertEquals(JumpStep.Oldest, JumpRules.next(waiting.copy(firstUnreadId = "gone")))
        assertEquals(JumpStep.Oldest, JumpRules.next(timeline(message("a", 1))))
        // The start reached while the facade still says older: the oldest row, no endless paging.
        assertEquals(JumpStep.Oldest, JumpRules.next(older.copy(hasMoreBefore = false)))
        // A page arrived (a new oldest row), the start, a new timeline or a new reading state: moved; the same rows: not.
        val before = timeline(message("a", 1), more = true, reading = RoomReading.OLDER_MESSAGES)
        assertFalse(JumpRules.moved(before, before.copy(loadingBefore = true)))
        assertTrue(JumpRules.moved(before, timeline(message("0", 0), message("a", 1), more = true)))
        assertTrue(JumpRules.moved(before, timeline(message("a", 1))))
        assertTrue(JumpRules.moved(before, before.copy(epoch = 2u)))
        assertTrue(JumpRules.moved(before, before.copy(reading = RoomReading.FIRST_UNREAD, firstUnreadId = "a")))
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

    /** Catches: no number over a thread whose first message was all there was to see. */
    @Test
    fun theFirstRepliesOfAThreadAreCountedToo() {
        fun view(vararg replies: MessageRow, more: Boolean = false, loaded: Boolean = true) =
            TimelineView.of(timeline(*replies, thread = info(message("p", 1)), more = more, loaded = loaded), utc)
        val c = BelowCounter()
        c.atBottom(view())
        assertEquals(0, c.below(view()))
        assertEquals(2, c.below(view(message("a", 2), message("mine", 3, me = true), message("b", 4))))
        c.atBottom(view(message("a", 2)))
        assertEquals(1, c.below(view(message("a", 2), message("b", 4))))
        // Replies that were still to load are not new.
        for (early in listOf(view(loaded = false), view(more = true))) {
            c.atBottom(early)
            assertEquals(0, c.below(view(message("a", 2))))
        }
    }

    private fun info(parent: MessageRow) = ThreadInfo("p", parent, null, text("room_panel.thread"), 0u, null, null)

    private val unread = Indicator(0u, null, dot = false, highlighted = true, marked = true)

    @Test
    fun noUnreadBarWhileTheRowsAreSaved() {
        val channel = row("R", indicator = unread)
        // Saved rows: nothing is read from them (docs/mobile.md, "Offline cache"), loading or failed.
        val saved = timeline(message("o", 1), message("u", 2), more = true, loading = true, reading = RoomReading.OLDER_MESSAGES, saved = true)
        assertNull(UnreadBarRules.bar(channel, saved, true))
        val failed = saved.copy(loadingBefore = false, historyError = ErrorInfo(ErrorKind.Network, null))
        assertNull(UnreadBarRules.bar(channel, failed, true, waitedLong = true))
        assertNull(UnreadBarRules.bar(channel, failed.copy(reading = RoomReading.FIRST_UNREAD, firstUnreadId = "u"), true))
        // The page replaced them: the bar as usual.
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, failed.copy(savedRows = false), true))
    }

    @Test
    fun theUnreadBarFollowsWhatTheRoomWaitsFor() {
        val channel = row("R", indicator = unread)
        val waiting = timeline(message("o", 1), message("u", 2), divider = "u", reading = RoomReading.FIRST_UNREAD, firstUnread = "u")
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, waiting, true))
        // Not visible, or the room waits for nothing (read, marked, "mark read" asked, unread
        // only by its threads): no bar, whatever the room list's row says.
        assertNull(UnreadBarRules.bar(channel, waiting, false))
        assertNull(UnreadBarRules.bar(channel, waiting.copy(reading = RoomReading.NOT_WAITING), true))
        // The short waits (catching up, asking the server) show the bar only once they lasted, so
        // that a message whose subscription change came first does not flash it; "jump" only
        // where there is a row to go to or older pages.
        for (r in listOf(RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER)) {
            assertTrue(UnreadBarRules.shortWait(r))
            assertNull(UnreadBarRules.bar(channel, timeline(message("a", 1), reading = r), true))
            assertEquals(UnreadBar(null, canJump = false), UnreadBarRules.bar(channel, timeline(message("a", 1), reading = r), true, waitedLong = true))
            assertEquals(
                UnreadBar(null, canJump = true),
                UnreadBarRules.bar(channel, timeline(message("o", 1), message("a", 2), reading = r, firstUnread = "a"), true, waitedLong = true),
            )
        }
        assertFalse(UnreadBarRules.shortWait(RoomReading.FIRST_UNREAD))
        assertFalse(UnreadBarRules.shortWait(RoomReading.OLDER_MESSAGES))
        // The first unread row on screen: its report is on its way, no bar (the desktop's
        // first unread in view), whatever the wait.
        assertNull(UnreadBarRules.bar(channel, waiting, true, firstShown = true))
        assertNull(UnreadBarRules.bar(channel, waiting.copy(reading = RoomReading.ASKING_SERVER), true, firstShown = true, waitedLong = true))
        assertTrue(UnreadBarRules.firstShown(waiting, setOf("o", "u")))
        assertFalse(UnreadBarRules.firstShown(waiting, setOf("o")))
        assertFalse(UnreadBarRules.firstShown(timeline(message("o", 1)), setOf("o")))
        assertEquals(
            UnreadBar(null, canJump = true),
            UnreadBarRules.bar(channel, timeline(message("a", 1), more = true, reading = RoomReading.OLDER_MESSAGES), true),
        )
        // The first page still loading: the facade says `OlderMessages` until it is in, also
        // for a room whose unread rows will all be on screen; no bar then (as the desktop).
        val loading = timeline(more = true, loading = true, reading = RoomReading.OLDER_MESSAGES)
        assertNull(UnreadBarRules.bar(channel, loading, true))
        assertNull(UnreadBarRules.bar(channel, loading.copy(reading = RoomReading.CATCHING_UP), true, waitedLong = true))
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, loading.copy(loadingBefore = false), true))
        // A live message (or the user's own send) during that load gives the room rows before
        // its first page is in: still no bar. The facade's own "first page loaded" decides.
        val live = timeline(message("live", 1), more = true, loading = true, reading = RoomReading.OLDER_MESSAGES)
        assertNull(UnreadBarRules.bar(channel, live, true))
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, live.copy(firstPageLoaded = true), true))
        // After a failed first page (not loading, not loaded) the bar shows, as on the desktop.
        val failed = live.copy(loadingBefore = false, historyError = ErrorInfo(ErrorKind.Network, null))
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, failed, true))
        // An older page loading under rows already drawn keeps the bar.
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(channel, waiting.copy(loadingBefore = true), true))
        // The room's row may not even be in the list (filtered): the bar is the facade's.
        assertEquals(UnreadBar(null, canJump = true), UnreadBarRules.bar(null, waiting, true))
        // The first unread below every row on screen: the button to the bottom counts it, no bar.
        assertNull(UnreadBarRules.bar(channel, waiting, true, firstBelow = true))
        assertTrue(UnreadBarRules.firstBelow(waiting, setOf("o")))
        assertFalse(UnreadBarRules.firstBelow(waiting, setOf("o", "u")))
        assertFalse(UnreadBarRules.firstBelow(waiting, emptySet()))
        assertFalse(UnreadBarRules.firstBelow(timeline(message("o", 1), divider = "o"), setOf("o")))
        // After a mark and a new message the divider names a read row: "below" follows the facade's first unread.
        val later = waiting.copy(rows = waiting.rows + message("n1", 3), firstUnreadId = "n1")
        assertTrue(UnreadBarRules.firstBelow(later, setOf("u")))
        assertFalse(UnreadBarRules.firstBelow(later, setOf("u", "n1")))
        // A channel's count is its mentions: no number; a direct conversation counts every message.
        val more = unread.copy(count = 1u, variant = BadgeVariant.MENTION)
        assertEquals(null, UnreadBarRules.bar(row("R", indicator = more), waiting, true)?.count)
        val dm = row("D", kind = RoomKind.Direct, indicator = unread.copy(count = 3u, variant = BadgeVariant.UNREAD))
        assertEquals(3L, UnreadBarRules.bar(dm, waiting, true)?.count)
        assertEquals(text("room_timeline.unread_count", "count" to 3L), UnreadBar(3, true).title)
        assertEquals(text("room_timeline.unread"), UnreadBar(null, true).title)
        assertResolvable(UnreadBar(3, true).title)
        assertResolvable(UnreadBar(null, true).title)
    }

    @Test
    fun theUnreadBarSaysOneLine() {
        val jump = text("room_timeline.jump_first_unread")
        // A count, and what a tap does; without one the words are what the tap does, and nothing says it again.
        val counted = UnreadBar(3, canJump = true)
        assertEquals(counted.title to jump, counted.words to counted.jumpLabel)
        val plain = UnreadBar(null, canJump = true)
        assertEquals(jump to null, plain.words to plain.jumpLabel)
        for (still in listOf(UnreadBar(3, canJump = false), UnreadBar(null, canJump = false))) {
            assertEquals(still.title to null, still.words to still.jumpLabel)
        }
        assertResolvable(jump)
        assertEquals("3 unread messages", SpokenRules.unreadBar("3 unread messages", "3 unread messages"))
        assertEquals("Unread messages, Jump to first unread", SpokenRules.unreadBar("Unread messages", "Jump to first unread"))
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
