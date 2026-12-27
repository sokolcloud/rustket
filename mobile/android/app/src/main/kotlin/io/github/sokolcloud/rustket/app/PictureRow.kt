package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FileRow
import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** Where the viewer's picture was opened, which decides the pictures it can go on to ([PictureRows]). */
enum class PictureFrom {
    /** A message of the room's timeline or of a thread. */
    MESSAGES,

    /** The room's files. */
    FILES,

    /** A quote: that picture alone. */
    QUOTE,
}

/** What lies before the oldest picture of a row. */
enum class OlderPictures {
    /** Nothing: the row is whole. */
    NOTHING,

    /** Pages that are not loaded. */
    MORE,
    LOADING,

    /** The last page could not be loaded; asking again is possible. */
    FAILED,
}

/** The older or the newer picture. Older stands to the left, in a right-to-left language too. */
enum class Turn { OLDER, NEWER }

/** A picture of a row: [media] as the viewer opens it, [size] in bytes and [tsMs] as far as they are known. */
data class RowPicture(val media: OpenMedia, val size: Long?, val tsMs: Long?) {
    override fun toString(): String = "RowPicture"
}

/**
 * The pictures the viewer can go to, oldest first. [gap]: where an older page comes in (after the
 * pictures of a thread's parent); [fromMs]: the time from which on the messages are loaded, null when
 * all are.
 */
data class PictureRow(val pictures: List<RowPicture>, val older: OlderPictures, val gap: Int = 0, val fromMs: Long? = null) {
    fun place(of: OpenMedia): Int? = pictures.indexOfFirst { PictureRows.same(it.media, of) }.takeIf { it >= 0 }

    /** [place] for looking up many: a member may put thousands of pictures with long addresses into a room. */
    val places: Map<PictureKey, Int> by lazy {
        HashMap<PictureKey, Int>(pictures.size * 2).also { map -> pictures.forEachIndexed { i, p -> map.putIfAbsent(PictureKey(p.media), i) } }
    }
}

/** What [PictureRows.same] compares. In an order, so that addresses made to share a hash are found as fast. */
class PictureKey(private val media: OpenMedia) : Comparable<PictureKey> {
    override fun hashCode(): Int = media.url.hashCode() * 31 + media.card.hashCode()

    override fun equals(other: Any?): Boolean = other is PictureKey && PictureRows.same(media, other.media)

    override fun compareTo(other: PictureKey): Int = compareValuesBy(this, other, { it.media.url }, { it.media.card }, { it.media.from })
}

/** The one rule of which pictures the viewer goes along. */
object PictureRows {
    /** The same picture of the same message (or file), however it was drawn. */
    fun same(a: OpenMedia, b: OpenMedia): Boolean = a.url == b.url && a.card == b.card && a.from == b.from

    /**
     * The pictures drawn in [view] of a room's timeline or of [thread]: those a tap opens in the
     * viewer, but none inside a quote and none of a collapsed row the user did not show ([shown]).
     * Null while nothing is loaded.
     */
    fun of(view: TimelineView, room: OpenRoom, thread: OpenThread?, shown: Set<String>): PictureRow? {
        val snapshot = view.snapshot ?: return null
        if (!snapshot.firstPageLoaded && snapshot.rows.isEmpty()) return null
        val out = ArrayList<RowPicture>()
        var gap = 0
        for (item in view.items.asReversed()) when (item) {
            is TimelineItem.Message -> if (CollapseRules.collapsed(item.row, item.row.id in shown) == null) {
                out += ofMessage(item, room, thread, PictureFrom.MESSAGES).distinctBy { it.media.url }
            }
            TimelineItem.ThreadDivider -> gap = out.size
            else -> Unit
        }
        val older = when {
            snapshot.loadingBefore -> OlderPictures.LOADING
            snapshot.historyError != null -> OlderPictures.FAILED
            snapshot.hasMoreBefore -> OlderPictures.MORE
            else -> OlderPictures.NOTHING
        }
        return PictureRow(out, older, gap, snapshot.rows.firstOrNull()?.tsMs?.takeIf { snapshot.hasMoreBefore })
    }

    /** The pictures of one message in their order; [from] says which: its own, or those in its quotes. */
    fun ofMessage(item: TimelineItem.Message, room: OpenRoom, thread: OpenThread?, from: PictureFrom): List<RowPicture> {
        val out = ArrayList<RowPicture>()
        fun walk(nodes: List<AttachmentNode>, quoted: Boolean) {
            for (node in nodes) {
                val p = node.shown as? Shown.Picture
                if (p != null && quoted == (from == PictureFrom.QUOTE)) {
                    media(p, room, thread, item.row.id, from)?.let { out += RowPicture(it, p.size, item.row.tsMs) }
                }
                walk(node.children, quoted || node.shown is Shown.Quote)
            }
        }
        walk(item.model.attachments, false)
        return out
    }

    private fun messageIn(view: TimelineView, id: String): TimelineItem.Message? = view.indexOf(id)?.let { view.items[it] as? TimelineItem.Message }

    /** The place of [media] in [view] for the saved state; null when its message is not loaded. */
    fun saved(view: TimelineView, media: OpenMedia): SavedPicture? {
        val item = media.card?.let { messageIn(view, it) } ?: return null
        val nth = ofMessage(item, media.room, media.thread, media.from).indexOfFirst { same(it.media, media) }
        return if (nth < 0) null else SavedPicture(item.row.id, nth, media.from, item.row.tsMs)
    }

    /**
     * The picture [saved] names, once its message is in [views]: when the first page has not got it,
     * [show] is asked for it, as for a search hit. Null for a collapsed row, or without that picture.
     */
    suspend fun find(saved: SavedPicture, views: Flow<TimelineView>, room: OpenRoom, thread: OpenThread?, show: (id: String, tsMs: Long?) -> Unit): OpenMedia? {
        val first = views.first { it.snapshot?.firstPageLoaded == true || it.indexOf(saved.id) != null }
        val view = if (first.indexOf(saved.id) != null) {
            first
        } else {
            show(saved.id, saved.tsMs)
            views.first { it.indexOf(saved.id) != null }
        }
        val item = messageIn(view, saved.id)?.takeIf { CollapseRules.collapsed(it.row, false) == null } ?: return null
        return ofMessage(item, room, thread, saved.from).getOrNull(saved.nth)?.media
    }

    /** [p] of message [card] as a tap opens it; null when it does not open in the viewer (no original, or an SVG, which is a file). */
    private fun media(p: Shown.Picture, room: OpenRoom, thread: OpenThread?, card: String, from: PictureFrom): OpenMedia? {
        if (p.fullUrl == null || FileTypes.extension(p.name) == "svg") return null
        return OpenMedia(room, thread, MediaKind.PICTURE, p.fullUrl, p.name, p.url, p.box, card, from)
    }

    /** A picture of the files list as a tap opens it. */
    fun media(row: FileRow, room: OpenRoom): OpenMedia =
        OpenMedia(room, null, MediaKind.PICTURE, row.url, row.name, card = row.fileId, from = PictureFrom.FILES)

    /** The pictures of the files list, which has the newest first; null until its first page is there. */
    fun of(files: PagedState<FileRow>, room: OpenRoom): PictureRow? {
        if (!files.loaded) return null
        val pictures = files.hits.asReversed().filter { FilesRules.tap(it) == FileTap.VIEW }
            .map { RowPicture(media(it, room), it.size.toLong().takeIf { n -> n > 0 }, it.uploadedMs) }
        val older = when {
            files.loading -> OlderPictures.LOADING
            files.error != null -> OlderPictures.FAILED
            files.nextOffset != null -> OlderPictures.MORE
            else -> OlderPictures.NOTHING
        }
        return PictureRow(pictures, older)
    }
}

/** The place of the shown picture in its row, as the row changes under it. One thread at a time. */
class PictureWalk private constructor(private var row: PictureRow, private var at: Int) {
    enum class Step {
        /** Another picture is shown. */
        MOVED,

        /** The next older page is to be asked for. */
        LOAD,

        /** There is nothing that way, or the page is on its way. */
        STAYS,
    }

    private enum class Stand { IN, GONE, UNLOADED }

    private enum class Wait { NONE, ASKED, LOADING }

    var shown: RowPicture = row.pictures[at]
        private set
    private var stand = Stand.IN

    /** A step to an older picture that waits for the page it asked for. */
    private var wait = Wait.NONE
    private var way: Turn? = null

    /** Deleted, or no longer to be seen. */
    val gone: Boolean get() = stand == Stand.GONE

    /** What lies beyond the oldest loaded picture, when that is the shown one. */
    val older: OlderPictures? get() = row.older.takeIf { beforeGap() }

    private fun beforeGap() = at == row.gap && row.older != OlderPictures.NOTHING

    private fun next(way: Turn): Int? = when (way) {
        Turn.OLDER -> at - 1
        // A picture that is gone has the one after it in its place.
        Turn.NEWER -> if (stand == Stand.IN) at + 1 else at
    }.takeIf { it in row.pictures.indices }

    fun can(way: Turn): Boolean = next(way) != null || way == Turn.OLDER && beforeGap()

    /** Which of how many, once all are known. */
    val place: Pair<Int, Int>?
        get() = (at + 1 to row.pictures.size).takeIf { row.older == OlderPictures.NOTHING && stand == Stand.IN && it.second > 1 }

    /** A step further on the way taken: the only one that may be fetched beforehand ([AheadRules]). */
    val ahead: RowPicture? get() = way?.let(::next)?.let(row.pictures::get)

    fun step(way: Turn): Step {
        wait = Wait.NONE
        if (way == Turn.OLDER && beforeGap()) {
            if (row.older == OlderPictures.LOADING) {
                wait = Wait.LOADING
                return Step.STAYS
            }
            wait = Wait.ASKED
            return Step.LOAD
        }
        return go(way)
    }

    /** The person does something with the shown picture: a step that waits for a page is not made any more. */
    fun stay() {
        wait = Wait.NONE
    }

    private fun go(way: Turn): Step {
        at = next(way) ?: return Step.STAYS
        shown = row.pictures[at]
        stand = Stand.IN
        this.way = way
        return Step.MOVED
    }

    /** The row as it is now: the shown picture stays, wherever it stands. A step that waited for a page is made with it. */
    fun follow(now: PictureRow): Step {
        val place = now.place(shown.media)
        val wasIn = stand == Stand.IN
        val old = row.pictures
        stand = when {
            place != null -> Stand.IN
            // Its part of the history is not loaded any more.
            now.fromMs != null && (shown.tsMs ?: Long.MAX_VALUE) < now.fromMs -> Stand.UNLOADED
            else -> Stand.GONE
        }
        at = place
            ?: old.take(at).asReversed().firstNotNullOfOrNull { now.places[PictureKey(it.media)] }?.plus(1)
            ?: old.drop(if (wasIn) at + 1 else at).firstNotNullOfOrNull { now.places[PictureKey(it.media)] }
            ?: 0
        val before = row.older
        row = now
        when {
            wait == Wait.NONE -> return Step.STAYS
            !beforeGap() -> Unit
            now.older == OlderPictures.LOADING -> {
                wait = Wait.LOADING
                return Step.STAYS
            }
            // Not asked for yet as this row was made.
            wait == Wait.ASKED && now.older == before -> return Step.STAYS
        }
        wait = Wait.NONE
        // Not one picture on the page, or no page.
        return if (beforeGap()) Step.STAYS else go(Turn.OLDER)
    }

    companion object {
        /** Null when [shown] is not in [row]: it is shown alone. */
        fun of(row: PictureRow, shown: OpenMedia): PictureWalk? = row.place(shown)?.let { PictureWalk(row, it) }
    }
}

/** What the viewer shows around its picture [media]; [older] only at the oldest picture loaded. */
data class ViewerPlace(
    val media: OpenMedia,
    val place: Pair<Int, Int>? = null,
    val older: OlderPictures? = null,
    val canOlder: Boolean = false,
    val canNewer: Boolean = false,
    val gone: Boolean = false,
    val ahead: RowPicture? = null,
) {
    fun can(way: Turn): Boolean = if (way == Turn.OLDER) canOlder else canNewer

    /** [place] in words. */
    val where: LocalizedText? get() = place?.let { (n, all) -> text("room_timeline.image_place", "n" to n, "all" to all) }

    /** There is a row to go along. */
    val along: Boolean get() = canOlder || canNewer
}

/**
 * The viewer's way along its [rows] from the picture it was opened with; it outlives a rotation.
 * [loadOlder] asks for the next older page; [turned] shows another picture in place of the first.
 */
class PictureTurner(
    start: OpenMedia,
    private val loadOlder: () -> Unit,
    private val turned: (from: OpenMedia, to: OpenMedia) -> Unit,
) {
    private val lock = Any()
    private var walk: PictureWalk? = null
    private val flow = MutableStateFlow(ViewerPlace(start))
    val state: StateFlow<ViewerPlace> = flow.asStateFlow()
    private val been = hashSetOf(start)

    /** Whether this way came to [media] (a later step may be under way). */
    fun knows(media: OpenMedia): Boolean = synchronized(lock) { media in been }

    fun start(scope: CoroutineScope, rows: Flow<PictureRow?>) = scope.launch { rows.collect { row -> row?.let(::follow) } }

    fun follow(row: PictureRow) = act {
        val w = walk
        if (w != null) return@act w.follow(row)
        walk = PictureWalk.of(row, flow.value.media)
        PictureWalk.Step.STAYS
    }

    fun turn(way: Turn) = act { walk?.step(way) ?: PictureWalk.Step.STAYS }

    /** The person zooms, moves or keeps the shown picture ([PictureWalk.stay]). */
    fun stay() = synchronized(lock) { walk?.stay() ?: Unit }

    private fun act(change: () -> PictureWalk.Step) {
        val load = synchronized(lock) {
            val step = change()
            val w = walk ?: return
            val before = flow.value.media
            // The one on screen keeps the media it was opened with.
            val media = if (step == PictureWalk.Step.MOVED) w.shown.media else before
            flow.value = ViewerPlace(media, w.place, w.older, w.can(Turn.OLDER), w.can(Turn.NEWER), w.gone, w.ahead)
            if (media != before) {
                been += media
                turned(before, media)
            }
            // Reaching the oldest asks for the next page, as scrolling up to it does.
            step == PictureWalk.Step.LOAD || step == PictureWalk.Step.MOVED && w.older == OlderPictures.MORE
        }
        if (load) loadOlder()
    }
}

/** Which neighbour the viewer fetches beforehand. */
object AheadRules {
    /** What a message's picture may have to be loaded without asking (`Account.fetch_asset`). */
    const val MAX_BYTES = 8L shl 20

    /** [ahead] when it may be fetched now: the shown picture is there ([done]), the network is not [metered], its size is known and small enough. */
    fun fetch(ahead: RowPicture?, done: Boolean, metered: Boolean): OpenMedia? =
        ahead?.takeIf { done && !metered && it.size != null && it.size <= MAX_BYTES }?.media
}

/**
 * The full-size downloads the viewer itself asked for: the shown picture's and that of one neighbour.
 * One it has gone away from is given up, unless somebody else asked for it too ([Downloads.giveUp]).
 */
class ViewerLoads(private val downloads: Downloads, private val cap: Long?) {
    private val lock = Any()
    private var wanted: List<FileRef> = emptyList()

    /** [shown] is on the screen and [ahead] may be fetched: the others are given up. Any thread. */
    fun want(shown: FileRef, ahead: FileRef? = null) {
        val left = synchronized(lock) {
            val now = listOfNotNull(shown, ahead)
            (wanted - now.toSet()).also { wanted = now }
        }
        left.forEach { downloads.giveUp(it.url) }
    }

    /** Starts [ref] while it is wanted; off the main thread (it looks at the disk). */
    fun load(ref: FileRef) {
        if (!wants(ref)) return
        downloads.look(ref.url, ref.name, cap)
        if (!wants(ref)) downloads.giveUp(ref.url)
    }

    /** The viewer left: the neighbour is given up, the shown one goes on. */
    fun leave() = synchronized(lock) { wanted.firstOrNull() }?.let { want(it) }

    private fun wants(ref: FileRef) = synchronized(lock) { ref in wanted }
}

/** The one-finger swipe between pictures. */
object SwipeRules {
    /** The part of the screen's width a slow swipe has to pass. */
    const val PART = 0.25f

    /** A flick, in dp a second. */
    const val FLICK_DP = 400f

    /** Whether a finger that moved by ([x], [y]) past the slop swipes: only over a picture that is not [zoomed], and only sideways. */
    fun swipes(zoomed: Boolean, fingers: Int, x: Float, y: Float): Boolean =
        !zoomed && fingers == 1 && kotlin.math.abs(x) > kotlin.math.abs(y)

    /** What a finger lifted after [x] pixels at [velocity] (pixels a second) asks for; to the right comes the older one. */
    fun turn(x: Float, velocity: Float, width: Float, density: Float): Turn? {
        val far = kotlin.math.abs(x) >= width * PART
        val flick = kotlin.math.abs(velocity) >= FLICK_DP * density && (velocity > 0) == (x > 0)
        // Going back at the end takes the swipe back.
        val back = kotlin.math.abs(velocity) >= FLICK_DP * density && (velocity > 0) != (x > 0)
        if (width <= 0f || x == 0f || back || !far && !flick) return null
        return if (x > 0) Turn.OLDER else Turn.NEWER
    }

    /** The arrow [key] over a picture that is not [zoomed]; null: not a turn. */
    fun key(key: ViewerKey, zoomed: Boolean): Turn? = when {
        zoomed -> null
        key == ViewerKey.LEFT -> Turn.OLDER
        key == ViewerKey.RIGHT -> Turn.NEWER
        else -> null
    }
}

/**
 * The viewer's picture as the activity's saved state keeps it: which one of the message (or file)
 * [id], and that message's time. No address and no name.
 */
data class SavedPicture(val id: String, val nth: Int, val from: PictureFrom, val tsMs: Long?)
