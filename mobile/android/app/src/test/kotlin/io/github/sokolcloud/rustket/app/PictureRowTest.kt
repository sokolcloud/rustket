package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.AttachmentContent
import io.github.sokolcloud.rustket.ffi.Collapsed
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FileShape
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.time.ZoneOffset
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private const val MANY = 4_096

private fun image(name: String, depth: Int = 0, size: ULong? = 10u) =
    Attachment(depth.toUByte(), AttachmentContent.Image("https://chat.example.com/thumb/$name", "https://chat.example.com/file-upload/$name", 40u, 30u, "image/png", size, name, null))

private fun quote(depth: Int = 0) =
    Attachment(depth.toUByte(), AttachmentContent.Quote("bob", "https://chat.example.com/avatar/bob", 1L, null, "q1"))

/** A message with the pictures named, all its own. */
private fun pictures(id: String, ts: Long, vararg names: String): MessageRow = message(id, ts, attachments = names.map { image(it) })

/** The pictures the viewer goes along, the place of the shown one, and what a swipe and a key ask for. */
class PictureRowTest {
    private val room = OpenRoom("s", "R")
    private val loadOlder = CopyOnWriteArrayList<String>()

    private fun view(t: TimelineSnapshot) = TimelineView.of(t, ZoneOffset.UTC)

    private fun row(t: TimelineSnapshot, thread: OpenThread? = null, shown: Set<String> = emptySet()) =
        PictureRows.of(view(t), room, thread, shown)!!

    private fun names(row: PictureRow) = row.pictures.map { it.media.name }

    private fun walk(row: PictureRow, name: String) = PictureWalk.of(row, row.pictures.first { it.media.name == name }.media)!!

    private fun turner(row: PictureRow, name: String): PictureTurner {
        val t = PictureTurner(row.pictures.first { it.media.name == name }.media, { loadOlder += "older" }) { _, _ -> }
        t.follow(row)
        return t
    }

    private fun PictureTurner.name() = state.value.media.name

    @Test
    fun theRowHoldsWhatATapOpens() {
        val t = timeline(
            pictures("m1", 1, "a.png", "b.png"),
            // Another message's picture inside a quote, an SVG (a file), a video.
            message(
                "m2",
                2,
                attachments = listOf(quote(), image("quoted.png", depth = 1), image("c.png"), image("d.svg"), AttachmentFixtures.file()),
            ),
            pictures("m3", 3, "ignored.png").copy(collapsed = Collapsed.IGNORED_AUTHOR),
            // The same picture again is another place.
            pictures("m4", 4, "a.png"),
        )
        assertEquals(listOf("a.png", "b.png", "c.png", "a.png"), names(row(t)))
        assertEquals(listOf("m1", "m1", "m2", "m4"), row(t).pictures.map { it.media.card })
        // Shown by the user, it is there.
        assertEquals(listOf("a.png", "b.png", "c.png", "ignored.png", "a.png"), names(row(t, shown = setOf("m3"))))
    }

    @Test
    fun aPictureOfAQuoteStandsAlone() {
        val t = timeline(message("m", 1, attachments = listOf(quote(), image("a.png", depth = 1), image("a.png"))))
        val item = view(t).items.filterIsInstance<TimelineItem.Message>().single()
        val quoted = PictureRows.ofMessage(item, room, null, PictureFrom.QUOTE).single().media
        assertEquals(PictureFrom.QUOTE, quoted.from)
        assertNull(PictureWalk.of(row(t), quoted))
    }

    @Test
    fun aThreadsOlderRepliesComeInAfterItsParent() {
        val thread = OpenThread("s", "R", "p")
        val info = ThreadInfo("p", pictures("p", 1, "parent.png"), null, text("room_panel.thread"), 2u, FollowState.FOLLOWING, null)
        val now = row(timeline(pictures("r9", 9, "r9.png"), thread = info, more = true), thread)
        assertEquals(1, now.gap)
        val w = walk(now, "r9.png")
        // Not over the replies still to load.
        assertEquals(PictureWalk.Step.LOAD, w.step(Turn.OLDER))
        assertEquals("r9.png", w.shown.media.name)
        val then = row(timeline(pictures("r5", 5, "r5.png"), pictures("r9", 9, "r9.png"), thread = info), thread)
        assertEquals(PictureWalk.Step.MOVED, w.follow(then))
        assertEquals("r5.png", w.shown.media.name)
        assertEquals(2 to 3, w.place)
        assertEquals(PictureWalk.Step.MOVED, w.step(Turn.OLDER))
        assertEquals("parent.png", w.shown.media.name)
        assertFalse(w.can(Turn.OLDER))
    }

    @Test
    fun theFilesListTurnsRound() {
        val files = PagedState(
            hits = listOf(fileRow("3", FileShape.IMAGE), fileRow("2", FileShape.VIDEO), fileRow("1", FileShape.IMAGE), fileRow("0", FileShape.IMAGE, url = "")),
            loaded = true,
            nextOffset = 25u,
        )
        val now = PictureRows.of(files, room)!!
        assertEquals(listOf("1", "3"), now.pictures.map { it.media.card })
        assertEquals(OlderPictures.MORE, now.older)
        assertEquals(OlderPictures.LOADING, PictureRows.of(files.copy(loading = true), room)!!.older)
        assertNull(PictureRows.of(files.copy(loaded = false, hits = emptyList()), room))
    }

    @Test
    fun theOldestAsksForOnePageAndGoesOnWithIt() {
        val t = turner(row(timeline(pictures("m5", 5, "a.png"), pictures("m6", 6, "b.png"), more = true)), "b.png")
        // The whole number is not known.
        assertNull(t.state.value.place)
        assertEquals(emptyList<String>(), loadOlder.toList())
        t.turn(Turn.OLDER)
        assertEquals("a.png", t.name())
        assertEquals(1, loadOlder.size)
        t.follow(row(timeline(pictures("m5", 5, "a.png"), pictures("m6", 6, "b.png"), more = true, loading = true, loaded = true)))
        assertEquals(OlderPictures.LOADING, t.state.value.older)
        // Once more while it loads: not asked again, but gone on when it is there.
        t.turn(Turn.OLDER)
        assertEquals(1, loadOlder.size)
        t.follow(row(timeline(pictures("m4", 4, "z.png"), pictures("m5", 5, "a.png"), pictures("m6", 6, "b.png"))))
        assertEquals("z.png", t.name())
        assertEquals(1 to 3, t.state.value.place)
        assertEquals(1, loadOlder.size)
        t.turn(Turn.OLDER)
        assertEquals("z.png", t.name())
        assertFalse(t.state.value.canOlder)
    }

    @Test
    fun aFailedPageStaysAndIsAskedForAgain() {
        val rows = arrayOf(pictures("m5", 5, "a.png"), pictures("m6", 6, "b.png"))
        val t = turner(row(timeline(*rows, more = true)), "a.png")
        t.turn(Turn.OLDER)
        assertEquals(1, loadOlder.size)
        t.follow(row(timeline(*rows, more = true, loading = true, loaded = true)))
        t.follow(row(timeline(*rows, more = true, error = ErrorInfo(ErrorKind.Network, null))))
        assertEquals("a.png", t.name())
        assertEquals(OlderPictures.FAILED, t.state.value.older)
        t.turn(Turn.OLDER)
        assertEquals(2, loadOlder.size)
        // An unrelated change before the page is on its way: the step still waits.
        t.follow(row(timeline(*rows, pictures("m7", 7, "c.png"), more = true, error = ErrorInfo(ErrorKind.Network, null))))
        t.follow(row(timeline(pictures("m4", 4, "z.png"), *rows)))
        assertEquals("z.png", t.name())
    }

    @Test
    fun aDeletedPictureSaysSoAndTheRowGoesOn() {
        val all = row(timeline(pictures("m1", 1, "a.png"), pictures("m2", 2, "b.png"), pictures("m3", 3, "c.png")))
        val left = row(timeline(pictures("m1", 1, "a.png"), pictures("m3", 3, "c.png"), pictures("m4", 4, "new.png")))
        for ((way, name) in listOf(Turn.OLDER to "a.png", Turn.NEWER to "c.png")) {
            val t = turner(all, "b.png")
            t.follow(left)
            assertEquals("b.png", t.name())
            assertTrue(t.state.value.gone)
            assertNull(t.state.value.place)
            t.turn(way)
            assertEquals(name, t.name())
            assertFalse(t.state.value.gone)
        }
    }

    @Test
    fun aWaitingStepIsForgottenOnceThePictureIsTouched() {
        val first = timeline(pictures("m5", 5, "e.png"), more = true)
        val then = row(timeline(pictures("m4", 4, "d.png"), pictures("m5", 5, "e.png")))
        val left = turner(row(first), "e.png")
        left.turn(Turn.OLDER)
        left.follow(row(first.copy(loadingBefore = true)))
        // Zoomed or moved.
        left.stay()
        left.follow(then)
        assertEquals("e.png", left.name())
        left.turn(Turn.OLDER)
        assertEquals("d.png", left.name())
        // Untouched, the step is made.
        val waits = turner(row(first), "e.png")
        waits.turn(Turn.OLDER)
        waits.follow(then)
        assertEquals("d.png", waits.name())
    }

    @Test
    fun aNewPictureMovesNothing() {
        val t = turner(row(timeline(pictures("m1", 1, "a.png"), pictures("m2", 2, "b.png"))), "b.png")
        assertFalse(t.state.value.canNewer)
        t.follow(row(timeline(pictures("m1", 1, "a.png"), pictures("m2", 2, "b.png"), pictures("m3", 3, "c.png"))))
        assertEquals("b.png", t.name())
        assertEquals(2 to 3, t.state.value.place)
        assertTrue(t.state.value.canNewer)
        // Nor does one that goes.
        t.follow(row(timeline(pictures("m2", 2, "b.png"), pictures("m3", 3, "c.png"))))
        assertEquals("b.png", t.name())
        assertEquals(1 to 2, t.state.value.place)
    }

    /** Thousands of pictures with long addresses that differ only at their end, all replaced at once. */
    @Test
    fun aRowOfManyLongAddressesIsFollowed() {
        val start = "https://a.example/" + "x".repeat(7_900)
        // "Aa" and "BB" have one hash: so do all these ends.
        fun end(n: Int) = (12 downTo 0).joinToString("") { if (n shr it and 1 == 0) "Aa" else "BB" }
        fun row(from: Int) = PictureRow(
            List(MANY) { RowPicture(OpenMedia(room, null, MediaKind.PICTURE, start + end(from + it), null, card = "m"), 1, 1) },
            OlderPictures.NOTHING,
        )
        val (now, next) = row(0) to row(MANY)
        val walk = PictureWalk.of(now, now.pictures[MANY / 2].media)!!
        val began = System.nanoTime()
        walk.follow(next)
        val took = (System.nanoTime() - began) / 1_000_000
        assertTrue(walk.gone)
        assertTrue("$took ms", took < 2_500)
        // The one before it that is left gives its place.
        val some = PictureWalk.of(now, now.pictures[MANY / 2].media)!!
        some.follow(PictureRow(now.pictures.take(10) + next.pictures, OlderPictures.NOTHING))
        assertEquals("the place after the tenth", next.pictures[0].media, some.also { it.step(Turn.NEWER) }.shown.media)
    }

    @Test
    fun aPictureOfAnUnloadedPartIsNotCalledDeleted() {
        val t = turner(row(timeline(pictures("m1", 1, "a.png"), pictures("m9", 9, "z.png"))), "a.png")
        // The room loaded anew, from its end.
        t.follow(row(timeline(pictures("m9", 9, "z.png"), more = true, epoch = 2u)))
        assertEquals("a.png", t.name())
        assertFalse(t.state.value.gone)
        t.turn(Turn.NEWER)
        assertEquals("z.png", t.name())
    }

    @Test
    fun onlyASmallNeighbourOnTheWayIsFetchedBeforehand() {
        val big = message("m3", 3, attachments = listOf(image("big.png", size = 9_000_000u)))
        val unknown = message("m0", 0, attachments = listOf(image("unknown.png", size = null)))
        val t = turner(row(timeline(unknown, pictures("m1", 1, "a.png"), pictures("m2", 2, "b.png"), big)), "a.png")
        fun ahead(done: Boolean = true, metered: Boolean = false) = AheadRules.fetch(t.state.value.ahead, done, metered)?.name
        // Nothing before the first step: the way is not known.
        assertNull(ahead())
        t.turn(Turn.NEWER)
        assertEquals("b.png", t.name())
        assertEquals("big.png", t.state.value.ahead?.media?.name)
        assertNull(ahead())
        t.turn(Turn.NEWER)
        t.turn(Turn.OLDER)
        assertEquals("a.png", ahead())
        assertNull(ahead(metered = true))
        assertNull(ahead(done = false))
        t.turn(Turn.OLDER)
        assertNull(ahead())
    }

    @Test
    fun theSavedPictureIsFoundAgain() = runBlocking<Unit> {
        val whole = view(timeline(pictures("m1", 1, "a.png", "b.png"), pictures("m9", 9, "z.png")))
        val second = PictureRows.of(whole, room, null, emptySet())!!.pictures[1].media
        val saved = PictureRows.saved(whole, second)!!
        // No address and no name.
        assertEquals(SavedPicture("m1", 1, PictureFrom.MESSAGES, 1), saved)
        val asked = CopyOnWriteArrayList<String>()
        assertEquals(second, PictureRows.find(saved, MutableStateFlow(whole), room, null) { id, _ -> asked += id })
        assertEquals(emptyList<String>(), asked.toList())
        // Not on the first page: asked for once that page is there.
        val views = MutableStateFlow(TimelineView.EMPTY)
        val found = async { PictureRows.find(saved, views, room, null) { id, ts -> asked += "$id $ts" } }
        yield()
        assertEquals(emptyList<String>(), asked.toList())
        views.value = view(timeline(pictures("m9", 9, "z.png"), more = true))
        while (asked.isEmpty()) yield()
        assertEquals(listOf("m1 1"), asked.toList())
        views.value = whole
        assertEquals(second, found.await())
    }

    @Test
    fun aSwipeOverAZoomedPictureTurnsNothing() {
        assertTrue(SwipeRules.swipes(zoomed = false, fingers = 1, x = 30f, y = 10f))
        assertFalse(SwipeRules.swipes(zoomed = true, fingers = 1, x = 30f, y = 10f))
        assertFalse(SwipeRules.swipes(zoomed = false, fingers = 2, x = 30f, y = 10f))
        assertFalse(SwipeRules.swipes(zoomed = false, fingers = 1, x = 10f, y = 30f))
        // Drawn to the right: the older one, which stands to the left.
        assertEquals(Turn.OLDER, SwipeRules.turn(300f, 0f, 1000f, 1f))
        assertEquals(Turn.NEWER, SwipeRules.turn(-300f, 0f, 1000f, 1f))
        assertNull(SwipeRules.turn(100f, 100f, 1000f, 1f))
        assertEquals(Turn.OLDER, SwipeRules.turn(100f, 500f, 1000f, 1f))
        // Taken back at the end.
        assertNull(SwipeRules.turn(300f, -500f, 1000f, 1f))
    }

    @Test
    fun theArrowsTurnWhenNothingIsZoomed() {
        assertEquals(Turn.OLDER, SwipeRules.key(ViewerKey.LEFT, zoomed = false))
        assertEquals(Turn.NEWER, SwipeRules.key(ViewerKey.RIGHT, zoomed = false))
        assertNull(SwipeRules.key(ViewerKey.LEFT, zoomed = true))
        assertNull(SwipeRules.key(ViewerKey.UP, zoomed = false))
    }

    @Test
    fun theViewerGoesOnOnlyFromThePictureItShows() {
        val media = row(timeline(pictures("m1", 1, "a.png", "b.png"))).pictures.map { it.media }
        val nav = ScreenRules.openMedia(NavState(selected = "s", room = room), media[0])
        assertEquals(media[1], ScreenRules.turnPicture(nav, media[0], media[1]).media)
        // Closed meanwhile.
        val closed = nav.copy(media = null)
        assertEquals(closed, ScreenRules.turnPicture(closed, media[0], media[1]))
    }
}
