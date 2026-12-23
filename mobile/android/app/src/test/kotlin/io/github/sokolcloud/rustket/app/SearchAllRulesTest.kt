package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.SearchPhase
import io.github.sokolcloud.rustket.ffi.SearchStop
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** [snap]'s lines, asked as [query]. */
fun lines(snap: io.github.sokolcloud.rustket.ffi.MessageSearchSnapshot, query: String = "foo", stale: Boolean = false) =
    SearchAllLines(SearchAllRules.items(snap, emptySet(), emptyMap()), query, snap.serial, stale)

/** The search of every room's pure rules: each phase's and counter's sentence, each stop, the lines and their keys, the entry, `toString`. */
class SearchAllRulesTest {
    private fun shown(snap: io.github.sokolcloud.rustket.ffi.MessageSearchSnapshot, connection: io.github.sokolcloud.rustket.ffi.LocalizedText? = null) =
        SearchAllState(text = "foo", shown = snap, lines = lines(snap), connection = connection)

    @Test
    fun eachPhaseHasItsStatus() {
        assertEquals(SearchAllStatus(), SearchAllRules.status(SearchAllState()))
        assertEquals(SearchAllStatus(), SearchAllRules.status(shown(allSnap(1u, SearchPhase.Idle))))
        // Searching before the rooms are known: no numbers.
        val early = SearchAllRules.status(shown(allSnap(1u, done = 0u, total = 0u)))
        assertTrue(early.searching)
        assertNull(early.fraction)
        assertEquals(listOf(text("mobile.search_all.searching")), early.lines)
        // With numbers, and the account's connection while it is not online.
        val offline = text("connection.connecting")
        val running = SearchAllRules.status(shown(allSnap(1u, done = 3u, total = 12u), offline))
        assertTrue(running.searching)
        assertEquals(0.25f, running.fraction)
        assertEquals(listOf(text("search.progress", "done" to 3L, "total" to 12L), offline), running.lines)
        assertEquals(StatusAction.NONE, running.action)
        val waiting = SearchAllRules.status(shown(allSnap(1u, SearchPhase.Waiting, done = 3u, total = 12u)))
        assertTrue(waiting.searching)
        assertEquals(listOf(text("mobile.search_all.waiting")), waiting.lines)
        // A newer text or an open under way: "Searching…" without numbers.
        assertEquals(listOf(text("mobile.search_all.searching")), SearchAllRules.status(shown(allSnap(1u, done = 3u, total = 12u)).copy(asking = true)).lines)
        assertEquals(listOf(text("mobile.search_all.searching")), SearchAllRules.status(SearchAllState(opening = true)).lines)
    }

    @Test
    fun anEndedSearchSaysItsCountAndOnlyTheCountersThatAreNotZero() {
        val done = SearchAllRules.status(shown(allSnap(1u, SearchPhase.Done, done = 12u, total = 12u, hits = 7u)))
        assertFalse(done.searching)
        assertEquals(listOf(text("mobile.search_all.found", "count" to 7L)), done.lines)
        val all = SearchAllRules.status(shown(allSnap(1u, SearchPhase.Done, done = 12u, total = 12u, failed = 2u, encrypted = 3u, skipped = 4u, hits = 7u)))
        assertEquals(
            listOf(
                text("mobile.search_all.found", "count" to 7L),
                text("mobile.search_all.failed", "count" to 2L),
                text("mobile.search_all.encrypted", "count" to 3L),
                text("mobile.search_all.skipped", "count" to 4L),
            ),
            all.lines,
        )
        // Not asked rooms are said only for a stop.
        assertTrue(all.lines.none { it.key == "mobile.search_all.not_searched" })
        // Nothing found: no "0 messages found" above "Nothing found".
        assertEquals(emptyList<Any>(), SearchAllRules.status(shown(allSnap(1u, SearchPhase.Done, done = 12u, total = 12u))).lines)
        assertEquals(
            listOf(text("mobile.search_all.too_many")),
            SearchAllRules.status(shown(allSnap(1u, SearchPhase.Stopped(SearchStop.TOO_MANY), done = 12u, total = 12u))).lines,
        )
        // A search the facade ended before it finished (`Replaced`): what it found and left, "Search again".
        val replaced = SearchAllRules.status(shown(allSnap(1u, done = 2u, total = 9u, hits = 6u)).copy(ended = true))
        assertFalse(replaced.searching)
        assertEquals(StatusAction.SEARCH_AGAIN, replaced.action)
        assertEquals(listOf(text("mobile.search_all.found", "count" to 6L), text("mobile.search_all.not_searched", "count" to 7L)), replaced.lines)
    }

    @Test
    fun theStateComparesTheSnapshotAndTheLinesByIdentity() {
        val snap = allSnap(1u, hits = 1u, groups = listOf(allGroup("A")))
        val l = lines(snap)
        val a = SearchAllState(text = "foo", shown = snap, lines = l)
        assertEquals(a, SearchAllState(text = "foo", shown = snap, lines = l))
        assertEquals(a.hashCode(), SearchAllState(text = "foo", shown = snap, lines = l).hashCode())
        // Equal but other instances: not walked, not equal.
        assertNotEquals(a, SearchAllState(text = "foo", shown = snap.copy(), lines = l))
        assertNotEquals(a, SearchAllState(text = "foo", shown = snap, lines = lines(snap)))
        assertNotEquals(a, a.copy(text = "bar"))
    }

    @Test
    fun atTheVeryTopTheListFollowsTheTopElsewhereItKeepsItsLine() {
        val before = lines(allSnap(1u, groups = listOf(allGroup("A", shown = 2), allGroup("B", shown = 2))))
        // A group whose newest hit is newer arrives first.
        val after = lines(allSnap(1u, groups = listOf(allGroup("C"), allGroup("A", shown = 2), allGroup("B", shown = 2))))
        assertEquals(0 to 0, SearchAllPlaces.afterChange(before, after, SearchAllPlace(0, 0), null))
        // Scrolled, even by a little: the first visible line keeps its place by key (the list does it).
        assertNull(SearchAllPlaces.afterChange(before, after, SearchAllPlace(0, 5), null))
        assertNull(SearchAllPlaces.afterChange(before, after, SearchAllPlace(3, 0), null))
        // The same lines (a recomposition): nothing.
        assertNull(SearchAllPlaces.afterChange(before, before, SearchAllPlace(0, 0), null))
        // Another query's lines: their top.
        val other = lines(allSnap(2u, groups = listOf(allGroup("D"))), "bar")
        assertEquals(0 to 0, SearchAllPlaces.afterChange(before, other, SearchAllPlace(3, 10), null))
        // Lines that go stale keep the place.
        val stale = SearchAllLines(before.items, before.query, before.serial, stale = true)
        assertNull(SearchAllPlaces.afterChange(before, stale, SearchAllPlace(3, 10), null))
        // At the very top with the same first line: no request.
        val grown = lines(allSnap(1u, groups = listOf(allGroup("A", shown = 3), allGroup("B", shown = 2))))
        assertNull(SearchAllPlaces.afterChange(before, grown, SearchAllPlace(0, 0), null))
        // The handle ended: its lines lose their serial and keep the place; a new handle's lines (its serials from 1) go to their top.
        val ended = SearchAllLines(before.items, before.query, null, stale = false)
        assertNull(SearchAllPlaces.afterChange(before, ended, SearchAllPlace(3, 10), null))
        assertEquals(0 to 0, SearchAllPlaces.afterChange(ended, lines(allSnap(1u, groups = listOf(allGroup("D"))), "bar"), SearchAllPlace(3, 10), null))
    }

    @Test
    fun showAllAndShowLessTakeATapOnlyOnTheLiveSearchsLines() {
        val live = shown(allSnap(1u, groups = listOf(allGroup("A", shown = 5, count = 9u))))
        assertTrue(SearchAllRules.toggles(live))
        // Dimmed: a newer text asked, its lines not there yet, a refusal.
        assertFalse(SearchAllRules.toggles(live.copy(asking = true)))
        assertFalse(SearchAllRules.toggles(live.copy(lines = SearchAllLines(live.items, "foo", 1u, stale = true))))
        assertFalse(SearchAllRules.toggles(live.copy(problem = SearchAllProblem.Failed(text("app.error")))))
        // The handle ended (replaced while running, or its lines without a serial).
        assertFalse(SearchAllRules.toggles(live.copy(ended = true)))
        assertFalse(SearchAllRules.toggles(live.copy(lines = SearchAllLines(live.items, "foo", null, stale = false))))
    }

    @Test
    fun aListMadeAnewStartsAtTheLineItShowedFirst() {
        val before = lines(allSnap(1u, groups = listOf(allGroup("A", shown = 2), allGroup("B", shown = 2))))
        // B's header was first on screen; meanwhile C arrived above it.
        val saved = SearchAllPlace(3, 12, "g:B", 1u)
        val now = lines(allSnap(1u, groups = listOf(allGroup("C", shown = 3), allGroup("A", shown = 2), allGroup("B", shown = 2))))
        assertEquals(before.items.indexOfFirst { it.key == "g:B" }, 3)
        assertEquals(7 to 12, SearchAllPlaces.start(saved, now))
        // Its line gone: the index it had.
        val gone = lines(allSnap(1u, groups = listOf(allGroup("C", shown = 3), allGroup("A", shown = 2))))
        assertEquals(3 to 12, SearchAllPlaces.start(saved, gone))
        assertEquals(1 to 12, SearchAllPlaces.start(saved.copy(key = "g:X", index = 40), lines(allSnap(1u, groups = listOf(allGroup("C"))))))
        // At the very top: the top.
        assertEquals(0 to 0, SearchAllPlaces.start(SearchAllPlace(0, 0, "g:A", 1u), now))
        // Another query's lines, or nothing saved: the top.
        assertEquals(0 to 0, SearchAllPlaces.start(saved.copy(serial = 2u), now))
        assertEquals(0 to 0, SearchAllPlaces.start(null, now))
    }

    @Test
    fun aFoldFromBelowBringsTheGroupsHeaderBackToTheTop() {
        val snap = allSnap(1u, groups = listOf(allGroup("A", shown = 2), allGroup("B", shown = 5, count = 25u), allGroup("C", shown = 2)))
        val full = mapOf("B" to (0 until 25).map { hit("B-$it") })
        val open = SearchAllLines(SearchAllRules.items(snap, setOf("B"), full), "foo", 1u, false)
        val folded = lines(snap)
        val header = folded.items.indexOfFirst { it.key == "g:B" }
        // "Show less" tapped far below B's header (the list showed B's 20th hit first).
        val far = SearchAllPlace(open.items.indexOfFirst { it.key == "h:B:B-20" }, 30)
        assertEquals(header to 0, SearchAllPlaces.afterChange(open, folded, far, "B"))
        // The header on screen: nothing moves.
        assertNull(SearchAllPlaces.afterChange(open, folded, SearchAllPlace(header, 0), "B"))
        assertNull(SearchAllPlaces.afterChange(open, folded, SearchAllPlace(1, 0), "B"))
        // No fold: the key rule.
        assertNull(SearchAllPlaces.afterChange(open, folded, far, null))
    }

    @Test
    fun eachStopHasItsSentenceAndOnlyTheSuspensionsOffersSearchAgain() {
        val reasons = mapOf(
            SearchStop.REJECTED to "mobile.search.invalid",
            SearchStop.TOO_LARGE to "mobile.search_all.too_large",
            SearchStop.TOO_MANY to "mobile.search_all.too_many",
            SearchStop.NOT_CONNECTED to "mobile.search_all.interrupted",
        )
        for ((why, key) in reasons) {
            val s = SearchAllRules.status(shown(allSnap(1u, SearchPhase.Stopped(why), done = 4u, total = 10u, failed = 1u, hits = 2u, groups = listOf(allGroup("A")))))
            assertEquals(
                why.name,
                listOf(
                    text("mobile.search_all.found", "count" to 2L),
                    text(key),
                    text("mobile.search_all.failed", "count" to 1L),
                    text("mobile.search_all.not_searched", "count" to 6L),
                ),
                s.lines,
            )
            assertEquals(why.name, if (why == SearchStop.NOT_CONNECTED) StatusAction.SEARCH_AGAIN else StatusAction.NONE, s.action)
        }
        // All rooms asked before the stop: none "not searched".
        val s = SearchAllRules.status(shown(allSnap(1u, SearchPhase.Stopped(SearchStop.TOO_MANY), done = 10u, total = 10u, hits = 1000u)))
        assertTrue(s.lines.none { it.key == "mobile.search_all.not_searched" })
    }

    @Test
    fun theBodyByState() {
        assertEquals(SearchAllBody.HINT, SearchAllRules.body(SearchAllState()))
        assertEquals(SearchAllBody.HINT, SearchAllRules.body(SearchAllState(text = "  ")))
        assertEquals(SearchAllBody.NONE, SearchAllRules.body(shown(allSnap(1u, done = 1u, total = 5u))))
        assertEquals(SearchAllBody.NOTHING, SearchAllRules.body(shown(allSnap(1u, SearchPhase.Done, done = 5u, total = 5u))))
        assertEquals(SearchAllBody.NOTHING, SearchAllRules.body(shown(allSnap(1u, SearchPhase.Stopped(SearchStop.NOT_CONNECTED)))))
        // A newer text on its way: not "Nothing found" yet.
        assertEquals(SearchAllBody.NONE, SearchAllRules.body(shown(allSnap(1u, SearchPhase.Done)).copy(asking = true)))
        assertEquals(SearchAllBody.LIST, SearchAllRules.body(shown(allSnap(1u, groups = listOf(allGroup("A"))))))
    }

    @Test
    fun theLinesAndTheirKeys() {
        val snap = allSnap(
            1u,
            groups = listOf(allGroup("A", shown = 5, count = 7u, cut = true), allGroup("B", shown = 2)),
            more = 3u,
        )
        val items = SearchAllRules.items(snap, emptySet(), emptyMap())
        assertEquals(
            listOf("g:A", "h:A:A-0", "h:A:A-1", "h:A:A-2", "h:A:A-3", "h:A:A-4", "t:A", "m:A", "g:B", "h:B:B-0", "h:B:B-1", "more-rooms"),
            items.map { it.key },
        )
        assertEquals(AllItem.Toggle("A", 7u, false, "Room A"), items[6])
        assertEquals(AllItem.More("A", "Room A"), items[7])
        assertEquals(AllItem.MoreRooms(3u), items.last())
        // Expanded: all the hits the facade gave, "Show less"; its five while they are not there.
        val full = mapOf("A" to (0 until 7).map { hit("A-$it") })
        val open = SearchAllRules.items(snap, setOf("A"), full)
        assertEquals(7, open.count { it is AllItem.Hit && it.rid == "A" })
        assertEquals(AllItem.Toggle("A", 7u, true, "Room A"), open.filterIsInstance<AllItem.Toggle>().single())
        assertEquals(5, SearchAllRules.items(snap, setOf("A"), emptyMap()).count { it is AllItem.Hit && it.rid == "A" })
        // A count of five or less: no toggle.
        assertTrue(SearchAllRules.items(allSnap(1u, groups = listOf(allGroup("A", shown = 5, count = 5u))), emptySet(), emptyMap()).none { it is AllItem.Toggle })
    }

    @Test
    fun aGroupArrivingAboveLeavesTheKeysOfTheLinesBelowAsTheyWere() {
        val before = SearchAllRules.items(allSnap(1u, groups = listOf(allGroup("A", shown = 2), allGroup("B", shown = 2))), emptySet(), emptyMap())
        // The newest hit is another room's: it comes first.
        val after = SearchAllRules.items(allSnap(1u, groups = listOf(allGroup("C", shown = 1), allGroup("A", shown = 2), allGroup("B", shown = 3))), emptySet(), emptyMap())
        val keys = after.map { it.key }
        // Every line shown before keeps its key and order: the list keeps the one on top by its key.
        assertEquals(before.map { it.key }, keys.filter { k -> before.any { it.key == k } })
        assertEquals(listOf("g:C", "h:C:C-0"), keys.take(2))
        // A room or a hit the facade repeated is drawn once: the keys stay unique.
        val repeated = SearchAllRules.items(
            allSnap(1u, groups = listOf(allGroup("A", shown = 2), allGroup("A", shown = 1), allGroup("B", shown = 2, prefix = "x").let { g -> g.copy(hits = g.hits + g.hits) })),
            emptySet(),
            emptyMap(),
        )
        assertEquals(repeated.size, repeated.map { it.key }.toSet().size)
        assertEquals(listOf("g:A", "h:A:A-0", "h:A:A-1", "g:B", "h:B:x-0", "h:B:x-1"), repeated.map { it.key })
    }

    @Test
    fun theRoomListsSearchOffersMessagesOnceTheTextCanBeAsked() {
        val rooms = ListContent.NothingFound
        val lines = SearchLines.of(rooms, FindState.NONE, " foo ") { false }
        assertEquals(SearchItem.Messages("foo"), lines.first())
        // Above the found people and rooms, and with nothing else found the sentence stays.
        assertTrue(lines.any { it is SearchItem.Asking || it is SearchItem.Nothing })
        val answered = SearchLines.of(rooms, FindState("foo", null, asking = false), "foo") { false }
        assertEquals(listOf(SearchItem.Messages("foo"), SearchItem.Nothing), answered)
        // A blank text, a text the facade does not take: no entry.
        assertTrue(SearchLines.of(rooms, FindState.NONE, "  ") { false }.none { it is SearchItem.Messages })
        assertTrue(SearchLines.of(rooms, FindState.NONE, "x".repeat(SearchAllRules.MAX_TEXT + 1)) { false }.none { it is SearchItem.Messages })
        assertFalse("foo" in SearchItem.Messages("foo").toString())
    }

    @Test
    fun theStateAndItsLinesNeverWriteOutTheTextOrAHit() {
        val secretHit = hit("m1", text = "classified words", name = "Mallory", username = "mallory")
        val group = allGroup("A").copy(name = "Hidden room", hits = listOf(secretHit))
        val snap = allSnap(1u, groups = listOf(group))
        val s = SearchAllState(text = "needle phrase", shown = snap, lines = lines(snap, "needle phrase"))
        val out = s.toString() + s.items.joinToString { it.toString() }
        for (secret in listOf("needle", "classified", "Mallory", "mallory", "Hidden")) assertFalse(secret, secret in out)
        assertFalse(SearchAllState(problem = SearchAllProblem.Failed(text("mobile.text", "text" to "needle"))).toString().contains("needle"))
    }

    @Test
    fun oldLinesStayReadableAndTheStatusSaysWhoseTheyAre() {
        val previous = text("mobile.search_all.previous")
        val live = shown(allSnap(1u, SearchPhase.Done, done = 5u, total = 5u, hits = 9u, groups = listOf(allGroup("A", shown = 5, count = 9u))))
        assertEquals(1f, SearchAllRules.listAlpha(live))
        assertFalse(previous in SearchAllRules.status(live).lines)
        // A newer text awaited, or without lines of its own yet.
        for (s in listOf(live.copy(asking = true), live.copy(lines = SearchAllLines(live.items, "foo", 1u, stale = true)))) {
            assertEquals(0.75f, SearchAllRules.listAlpha(s))
            val status = SearchAllRules.status(s)
            assertEquals(previous, status.lines.last())
            assertEquals(2, status.lines.size)
        }
        // A search that failed: nothing newer comes, the old lines are drawn whole, the reason stands first.
        for (p in listOf(SearchAllProblem.Failed(text("app.error")), SearchAllProblem.TooLong, SearchAllProblem.Offline(again = true), SearchAllProblem.OpenFailed(text("app.error")))) {
            val s = live.copy(problem = p)
            assertEquals(1f, SearchAllRules.listAlpha(s))
            assertFalse(SearchAllRules.toggles(s))
            val before = SearchAllRules.status(SearchAllState(text = "foo", problem = p))
            assertEquals(before.copy(lines = before.lines + previous), SearchAllRules.status(s))
        }
        // Without old lines there is nothing to say of them.
        assertEquals(listOf(text("mobile.search_all.searching")), SearchAllRules.status(SearchAllState(text = "foo", asking = true)).lines)
        assertResolvable(previous)
    }

    @Test
    fun aRoomsNameIsNeverWrittenOutWithItsLines() {
        assertFalse(AllItem.Toggle("A", 7u, false, "Secret plans").toString().contains("Secret"))
        assertFalse(AllItem.More("A", "Secret plans").toString().contains("Secret"))
    }
}
