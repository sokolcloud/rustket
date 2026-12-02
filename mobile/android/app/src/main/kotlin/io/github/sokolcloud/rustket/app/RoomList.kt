package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomListPrefs
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.RoomSection
import io.github.sokolcloud.rustket.ffi.RoomSort
import io.github.sokolcloud.rustket.ffi.SectionKind
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextLabel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first

/**
 * The colour of a badge or dot, loudest first. The desktop's Rocket.Chat look (its default
 * scheme, `BadgeKind::colors_in`, sidebar palette): a mention red, `@all` orange, threads blue,
 * a plain unread and a muted room grey; the Rustket look adds a quiet grey for muted rooms.
 */
enum class BadgeTone { MENTION, GROUP_MENTION, THREAD, UNREAD, MUTED }

/** A badge's background and text colour (ARGB). */
data class BadgeColors(val background: Long, val content: Long)

/**
 * The badge colours, fixed whatever the wallpaper or the Android version gives the Material
 * scheme: the desktop's Rocket.Chat look draws room badges in its sidebar palette, the same in
 * light and dark, with white digits (`rustket-ui` `theme.rs` `rc_sidebar_*`, `rc_badge_fg`;
 * `badge.rs` `BadgeKind::colors_in`). The Rustket scheme's muted badge keeps its quiet grey
 * (`badge_muted`, `badge_muted_fg`), which differs between light and dark.
 */
object BadgePalette {
    private const val WHITE = 0xFFFFFFFFL

    fun of(tone: BadgeTone, dark: Boolean): BadgeColors = when (tone) {
        BadgeTone.MENTION -> BadgeColors(0xFFB43C4CL, WHITE)
        BadgeTone.GROUP_MENTION -> BadgeColors(0xFF955828L, WHITE)
        BadgeTone.THREAD -> BadgeColors(0xFF2C65BAL, WHITE)
        BadgeTone.UNREAD -> BadgeColors(0xFF6C737AL, WHITE)
        BadgeTone.MUTED -> if (dark) BadgeColors(0xFF474C55L, 0xFFEEF1F5L) else BadgeColors(0xFFCBCED1L, 0xFF1A1D22L)
    }
}

/** The kind icon before a room's name (the desktop's `room_icon`). */
enum class KindIcon { CHANNEL, PRIVATE, DIRECT, GROUP_DIRECT, DISCUSSION, TEAM, PRIVATE_TEAM, OMNICHANNEL }

/** The quiet marks after a room's name, in the order they are drawn. */
enum class RowMark { FAVORITE, MUTED, DRAFT, ENCRYPTED, INVITED }

/** A number on a pill. */
data class Badge(val count: ULong, val tone: BadgeTone)

/** What a room row draws, each read from its own field of `RoomRow` (docs/mobile.md, "The room list"). */
data class RowLook(
    val kind: KindIcon,
    /** `indicator.highlighted`: the name bold. */
    val bold: Boolean,
    /** `indicator.count > 0`: a number, coloured by `indicator.variant`. */
    val badge: Badge?,
    /** `indicator.dot`: a dot without a number (only without a badge). */
    val dot: BadgeTone?,
    /** The partner's presence of a one-to-one conversation. */
    val presence: PresenceStatus?,
    val marks: List<RowMark>,
)

object RowRules {
    fun look(row: RoomRow): RowLook {
        val i = row.indicator
        val badge = if (i.count > 0u) Badge(i.count, tone(i.variant)) else null
        return RowLook(
            kind = kind(row.kind),
            bold = i.highlighted,
            badge = badge,
            dot = if (badge == null && i.dot) tone(i.variant) else null,
            presence = if (row.kind == RoomKind.Direct) row.dmStatus else null,
            marks = buildList {
                if (row.favorite) add(RowMark.FAVORITE)
                if (row.muted) add(RowMark.MUTED)
                if (row.hasDraft) add(RowMark.DRAFT)
                if (row.encrypted) add(RowMark.ENCRYPTED)
                if (row.invited) add(RowMark.INVITED)
            },
        )
    }

    /** A badge or dot without a variant is a plain unread. */
    fun tone(variant: BadgeVariant?): BadgeTone = when (variant) {
        BadgeVariant.MENTION -> BadgeTone.MENTION
        BadgeVariant.GROUP_MENTION -> BadgeTone.GROUP_MENTION
        BadgeVariant.THREAD -> BadgeTone.THREAD
        BadgeVariant.MUTED -> BadgeTone.MUTED
        BadgeVariant.UNREAD, null -> BadgeTone.UNREAD
    }

    fun kind(kind: RoomKind): KindIcon = when (kind) {
        RoomKind.Channel -> KindIcon.CHANNEL
        RoomKind.Private -> KindIcon.PRIVATE
        RoomKind.Direct -> KindIcon.DIRECT
        RoomKind.GroupDirect -> KindIcon.GROUP_DIRECT
        RoomKind.Discussion -> KindIcon.DISCUSSION
        is RoomKind.Team -> if (kind.`private`) KindIcon.PRIVATE_TEAM else KindIcon.TEAM
        RoomKind.Omnichannel -> KindIcon.OMNICHANNEL
    }

    /** The generated name of a room kind (screen readers, the room's top bar). */
    fun kindText(kind: KindIcon): LocalizedText = text(
        when (kind) {
            KindIcon.CHANNEL -> "create_room.kind_channel"
            KindIcon.PRIVATE -> "admin.rooms.t_private"
            KindIcon.DIRECT -> "create_room.kind_dm"
            KindIcon.GROUP_DIRECT -> "mobile.room_kind.group_direct"
            KindIcon.DISCUSSION -> "create_room.kind_discussion"
            KindIcon.TEAM -> "teams.team"
            KindIcon.PRIVATE_TEAM -> "mobile.room_kind.private_team"
            KindIcon.OMNICHANNEL -> "sidebar.omnichannel"
        },
    )

    fun markText(mark: RowMark): LocalizedText = text(
        when (mark) {
            RowMark.FAVORITE -> "mobile.room_mark.favorite"
            RowMark.MUTED -> "mobile.room_mark.muted"
            RowMark.DRAFT -> "mobile.room_mark.draft"
            RowMark.ENCRYPTED -> "room_panel.encrypted"
            RowMark.INVITED -> "mobile.room_mark.invited"
        },
    )

    /**
     * What a badge's number says to a screen reader: the room's unread messages. The number is
     * their total whatever the colour (`rc_badge_of`), so it is never read as that many
     * mentions; the colour's meaning is [badgeKindText].
     */
    fun badgeText(badge: Badge): LocalizedText = text("sidebar.rc_unread", "count" to badge.count.toLong())

    /**
     * What a badge's colour says, read after its number: the loudest kind among the unread
     * messages (a mention of the user, of everyone, threads); null for a plain or muted badge.
     */
    fun badgeKindText(badge: Badge): LocalizedText? = when (badge.tone) {
        BadgeTone.MENTION -> text("mobile.room_mark.mention")
        BadgeTone.GROUP_MENTION -> text("mobile.room_mark.group_mention")
        BadgeTone.THREAD -> text("mobile.room_mark.thread")
        BadgeTone.UNREAD, BadgeTone.MUTED -> null
    }

    /** What an unread row without a number (bold, or with a dot) says to a screen reader; null when read. */
    fun unreadText(look: RowLook): LocalizedText? =
        if (look.badge == null && (look.bold || look.dot != null)) text("mobile.room_mark.unread") else null

    fun presenceText(status: PresenceStatus): LocalizedText = text(
        when (status) {
            PresenceStatus.ONLINE -> "status_menu.online"
            PresenceStatus.AWAY -> "status_menu.away"
            PresenceStatus.BUSY -> "status_menu.busy"
            PresenceStatus.OFFLINE -> "room_panel.status_offline"
        },
    )
}

/** What a folded section's header says about the rooms it hides. */
sealed interface FoldMark {
    /** The section's unread count, in the loudest colour among the rooms counted. */
    data class Count(val count: ULong, val tone: BadgeTone) : FoldMark

    /** Unread rooms with a dot only (the Rustket scheme): [rooms] of them. */
    data class Dot(val tone: BadgeTone, val rooms: Int) : FoldMark
}

object SectionRules {
    /**
     * The mark of a folded section, as the desktop's Rocket.Chat look counts it
     * (`indicators::rc_collapsed`, Rocket.Chat's `useRoomList`): the sum of the hidden rooms'
     * numbers plus one for each room that is unread without a number (`marked` with no count:
     * a plain channel message). Otherwise a dot when a hidden room has one (the Rustket scheme);
     * nothing when no hidden room counts as unread. A muted room's badge (the Rustket scheme's
     * quiet grey) does not count (`room_list::collapsed_unread`). The colour is the loudest among
     * the counted rooms, in Rocket.Chat's order (`rc_variant`: a mention, threads, `@all`, a
     * plain unread); a room unread without a number counts as a plain unread.
     */
    fun foldMark(rows: List<RoomRow>): FoldMark? {
        val counted = rows.filter { it.indicator.variant != BadgeVariant.MUTED }
        val numbered = counted.filter { it.indicator.count > 0u }
        val unnumbered = counted.filter { it.indicator.count == 0uL && it.indicator.marked && !it.indicator.dot }
        if (numbered.isNotEmpty() || unnumbered.isNotEmpty()) {
            val tones = numbered.map { RowRules.tone(it.indicator.variant) } +
                unnumbered.map { BadgeTone.UNREAD }
            val count = numbered.sumOf { it.indicator.count } + unnumbered.size.toULong()
            return FoldMark.Count(count, loudest(tones) ?: BadgeTone.UNREAD)
        }
        val dots = counted.filter { it.indicator.dot }
        return loudest(dots.map { RowRules.tone(it.indicator.variant) })?.let { FoldMark.Dot(it, dots.size) }
    }

    private val ORDER = listOf(BadgeTone.MENTION, BadgeTone.THREAD, BadgeTone.GROUP_MENTION, BadgeTone.UNREAD, BadgeTone.MUTED)

    fun loudest(tones: Collection<BadgeTone>): BadgeTone? = ORDER.firstOrNull { it in tones }
}

/** One line of the room list: a section header or a room. [key] is stable across snapshots. */
sealed interface RoomItem {
    val key: String

    data class Header(
        val sectionId: String,
        val kind: SectionKind?,
        val title: TextLabel,
        val folded: Boolean,
        /** Only for a folded section. */
        val mark: FoldMark?,
    ) : RoomItem {
        override val key: String get() = "s:$sectionId"
    }

    data class Room(val sectionId: String, val row: RoomRow, val look: RowLook, override val key: String) : RoomItem
}

/** The room list as the screen draws it: computed off the main thread from a snapshot. */
data class RoomListView(
    /** The snapshot's; 0: no list computed yet. */
    val revision: ULong,
    /** The filter the snapshot was computed with. */
    val filter: String,
    val items: List<RoomItem>,
    /** Rooms in the snapshot, folded sections included. */
    val roomCount: Int,
    /** The snapshot's sections, folded ones included. */
    val sections: List<RoomSection> = emptyList(),
) {
    /** The row of room [rid] in this list, folded sections included. */
    fun row(rid: String): RoomRow? = rows[rid]

    private val rows: Map<String, RoomRow> by lazy { sections.flatMap { s -> s.rooms }.associateBy { it.rid } }

    companion object {
        val EMPTY = RoomListView(0u, "", emptyList(), 0)

        /**
         * Whether a list computed with [filter] folds by the search's set: only a filtered list
         * is a search's list. An open search whose field is empty shows the account's list, and
         * a tap on its headers folds the account's sections ([AppCore.toggleSection] decides by
         * the list on screen with this same rule).
         */
        fun searchFolds(filter: String): Boolean = filter.isNotBlank()

        /**
         * The lines of [snapshot]: without a filter the sections in [folded] are folded; a
         * filtered list (a search) folds only the sections in [searchFolded], which a search
         * starts empty, so that a match is never hidden behind a header folded before (the
         * desktop's `search_collapsed`).
         */
        fun of(snapshot: RoomListSnapshot, folded: Set<String>, searchFolded: Set<String> = emptySet()): RoomListView {
            val foldedHere = if (searchFolds(snapshot.filter)) searchFolded else folded
            val items = ArrayList<RoomItem>()
            val seen = HashSet<String>()
            var count = 0
            for (section in snapshot.sections) {
                val isFolded = section.id in foldedHere
                items += RoomItem.Header(
                    sectionId = section.id,
                    kind = section.kind,
                    title = section.title,
                    folded = isFolded,
                    mark = if (isFolded) SectionRules.foldMark(section.rooms) else null,
                )
                count += section.rooms.size
                if (isFolded) continue
                for (row in section.rooms) {
                    // A room is in one section; should one ever be in two, its second line
                    // gets a key of its own (two equal keys would crash the list).
                    val key = if (seen.add(row.rid)) "r:${row.rid}" else "r:${section.id}/${row.rid}"
                    items += RoomItem.Room(section.id, row, RowRules.look(row), key)
                }
            }
            return RoomListView(snapshot.revision, snapshot.filter, items, count, snapshot.sections)
        }
    }
}

/**
 * The folded sections of each user who signed in on one workspace, for the life of the
 * process: another user signed in there does not get the previous one's folds.
 */
class FoldMemory {
    private var user: String? = null
    private val byUser = HashMap<String, Set<String>>()

    /**
     * [username] is signed in and [current] is folded now; returns the folds to show instead
     * when the user changed (theirs from before, or none), null when it is the same user. The
     * first user seen keeps what is folded: a fold made before the sign-in was noticed is theirs.
     */
    fun signedIn(username: String, current: Set<String>): Set<String>? {
        if (username == user) return null
        if (user == null && byUser.isEmpty()) {
            user = username
            return null
        }
        user?.let { byUser[it] = current }
        user = username
        return byUser[username] ?: emptySet()
    }
}

/** What the list area shows. */
sealed interface ListContent {
    /** The list computed for another filter than the one asked for: wait for it. */
    data object Searching : ListContent

    /** No room yet and the first load has not finished (or cannot run while offline). */
    data object Loading : ListContent

    data object NoRooms : ListContent

    data object NothingFound : ListContent

    data class Rooms(val view: RoomListView) : ListContent
}

object ListRules {
    /**
     * [view] is the latest list; [wanted] the filter the screen asks for ("" without a search;
     * compared trimmed, as the core filters); [loaded] whether the account's first load has
     * finished ([LoadTracker]). A list computed for another filter is never shown as the result
     * of this one.
     */
    fun content(view: RoomListView, wanted: String, loaded: Boolean): ListContent = when {
        view.filter.trim() != wanted.trim() -> ListContent.Searching
        view.revision == 0uL -> if (wanted.isBlank()) ListContent.Loading else ListContent.Searching
        view.roomCount > 0 -> ListContent.Rooms(view)
        wanted.isNotBlank() -> ListContent.NothingFound
        loaded -> ListContent.NoRooms
        else -> ListContent.Loading
    }

    /** How long a state that usually passes in a moment must last before the strip shows it. */
    const val QUIET_STRIP_MS = 2_000L

    /**
     * How long the strip waits before it shows [snapshot]'s lines: a suspension, a connection
     * being made and a first reconnect usually end within a second (every return from the
     * background goes through them), so they show only once they last [QUIET_STRIP_MS]; a
     * failure, a later attempt, no network and a failed sync show at once.
     */
    fun stripDelayMs(snapshot: AccountSnapshot): Long {
        if (snapshot.sync is SyncStatus.Retrying) return 0
        val c = snapshot.connection
        return when {
            snapshot.phase is AccountPhase.Suspended -> QUIET_STRIP_MS
            c is Connection.Connecting -> QUIET_STRIP_MS
            c is Connection.Reconnecting && c.attempt <= 1u -> QUIET_STRIP_MS
            else -> 0
        }
    }

    /** The strip above the list: whenever the session is not online, or a sync waits to retry. */
    fun strip(snapshot: AccountSnapshot, elapsedMs: Long): List<StatusLine> {
        val lines = mutableListOf<StatusLine>()
        if (snapshot.phase is AccountPhase.Suspended || snapshot.connection !is Connection.Online) {
            lines += StatusText.connection(snapshot.phase, snapshot.connection, elapsedMs)
        }
        if (snapshot.sync is SyncStatus.Retrying) {
            StatusText.sync(snapshot.sync, snapshot.connection, elapsedMs)?.let { lines += it }
        }
        return lines
    }
}

/**
 * Whether an account's first room load has finished since it signed in: a sync that was
 * `Loading` and then went `Idle` while signed in. Before that an empty list is not "no rooms".
 * Starts over when the account leaves the signed-in phases or another user signs in.
 *
 * The state that ends the load reaches the app before the room list computed after it (the
 * list is computed in another coroutine, and the facade may deliver either first), so the load
 * counts as finished only for a list at least as new as [listRevision]: the account's latest
 * list (`Account.room_list()`) when the end of the load was seen ([loadedFor]).
 */
data class LoadTracker(
    val userId: String? = null,
    val sawLoading: Boolean = false,
    val loaded: Boolean = false,
    val listRevision: ULong = 0u,
) {
    /** [latestList]: the revision of the account's latest list, read when the load ends. */
    fun next(snapshot: AccountSnapshot, latestList: () -> ULong = { 0u }): LoadTracker {
        val signedIn = snapshot.phase == AccountPhase.SignedIn || snapshot.phase == AccountPhase.Suspended
        if (!signedIn) return LoadTracker()
        val user = snapshot.me?.userId
        val base = if (user != null && userId != null && user != userId) LoadTracker(user) else copy(userId = user ?: userId)
        return when (snapshot.sync) {
            is SyncStatus.Loading -> base.copy(sawLoading = true)
            is SyncStatus.Idle ->
                if (base.sawLoading && !base.loaded) base.copy(loaded = true, listRevision = latestList()) else base
            is SyncStatus.Retrying -> base
        }
    }

    /** Whether the first load has finished as far as [view] shows it. */
    fun loadedFor(view: RoomListView): Boolean = loaded && view.revision >= listRevision
}

/**
 * Keeps the list on screen still while the user touches or scrolls it: a new snapshot waits
 * until the finger is lifted and the list stopped, so that no row moves under the finger and a
 * tap opens the room that was under it.
 */
class ListHold<T>(initial: T) {
    var shown: T = initial
        private set
    private var latest: T = initial
    private var held = false

    /** A new value arrived; returns whether [shown] changed. */
    fun offer(value: T): Boolean {
        latest = value
        return release()
    }

    /** The finger is down or the list scrolls ([holding]); returns whether [shown] changed. */
    fun hold(holding: Boolean): Boolean {
        held = holding
        return release()
    }

    private fun release(): Boolean {
        if (held || shown === latest) return false
        shown = latest
        return true
    }
}

/**
 * Where the list stays when a new list replaces the one on screen. Compose keeps the first
 * visible line by its key, so when that very room moves (a message arrives in it and it goes
 * to the top of its section) the list would follow it and jump. Instead the line after it, which
 * did not move, takes its place at the top: the moved room leaves the screen, the rest stays.
 */
object ScrollAnchor {
    /**
     * [old] and [new] are the lines' keys before and after; [firstIndex] the first visible line
     * in [old]. The key to show at the top instead of the first visible line, when that line
     * moved away from both its neighbours; null when Compose's own rule keeps the place (the
     * line stayed between its neighbours, or lines were added or removed elsewhere).
     */
    fun replacement(old: List<String>, new: List<String>, firstIndex: Int): String? {
        val first = old.getOrNull(firstIndex) ?: return null
        val at = new.indexOf(first)
        if (at < 0) return null
        val prevOld = old.getOrNull(firstIndex - 1)
        val nextOld = old.getOrNull(firstIndex + 1)
        val moved = new.getOrNull(at - 1) != prevOld && new.getOrNull(at + 1) != nextOld
        return if (moved) nextOld?.takeIf { it in new } else null
    }

    /** Where to scroll: the line at [index], scrolled [offset] pixels past the top. */
    data class Placement(val index: Int, val offset: Int)

    /**
     * The scroll position that keeps the [replacement] line at the pixel where it was: the first
     * visible line (at [firstIndex] in [old], scrolled [firstOffset] pixels past the top, [sizes]
     * of the lines on screen by key) moved away, so the line after it sat at its size less that
     * offset. The position is given by the line above it in [new], scrolled by its own size less
     * that pixel; its size is known when it was on screen, else taken as the first line's when
     * both are of one kind (a room under a room). Null when the replacement is not under the
     * first line or no such position exists (then the replacement goes to the top).
     */
    fun placement(
        old: List<String>,
        new: List<String>,
        firstIndex: Int,
        firstOffset: Int,
        sizes: Map<String, Int>,
        replacement: String,
    ): Placement? {
        val first = old.getOrNull(firstIndex) ?: return null
        if (old.getOrNull(firstIndex + 1) != replacement) return null
        val firstSize = sizes[first] ?: return null
        val pixel = firstSize - firstOffset
        val at = new.indexOf(replacement)
        if (at <= 0 || pixel <= 0) return null
        val above = new[at - 1]
        val aboveSize = sizes[above] ?: firstSize.takeIf { above.take(2) == first.take(2) } ?: return null
        if (aboveSize < pixel) return null
        return Placement(at - 1, aboveSize - pixel)
    }
}

/** A room a link asked for, against the account's list. */
sealed interface RoomRequestDecision {
    data object Wait : RoomRequestDecision

    data class Open(val rid: String) : RoomRequestDecision

    /** The list has loaded and the room is not in it. */
    data object NotFound : RoomRequestDecision
}

object RoomRequestResolver {
    /**
     * Waits until [request] can be decided against the account's list ([views]), its first load
     * ([loads]) and whether it is signed in ([signedIn]); a [RoomRequestDecision.Wait] never ends
     * the wait. Returns the decision with the list it was taken on.
     */
    suspend fun await(
        request: RoomRequest,
        views: Flow<RoomListView>,
        loads: Flow<LoadTracker>,
        signedIn: Flow<Boolean>,
    ): Pair<RoomRequestDecision, RoomListView> =
        combine(views, loads, signedIn) { view, load, isIn ->
            RoomRequestRules.decide(request, view, load.loadedFor(view), isIn) to view
        }.first { it.first != RoomRequestDecision.Wait }
}

object RoomRequestRules {
    /**
     * Resolves [request] against [view] (the account's unfiltered list) once the first load has
     * finished ([loaded]); until then, and while the list is filtered or not signed in, waits.
     * By id first; a link with only a path (`channel/<name>`, `group/<name>`) matches a channel,
     * group or team whose shown name is that name (the facade gives no other name).
     */
    fun decide(request: RoomRequest, view: RoomListView, loaded: Boolean, signedIn: Boolean): RoomRequestDecision {
        if (!signedIn || view.filter.isNotBlank()) return RoomRequestDecision.Wait
        request.rid?.let { rid -> if (view.row(rid) != null) return RoomRequestDecision.Open(rid) }
        nameOf(request.path)?.let { name ->
            view.sections.flatMap { it.rooms }
                .firstOrNull { it.name == name && it.kind.byName() }
                ?.let { return RoomRequestDecision.Open(it.rid) }
        }
        return if (loaded) RoomRequestDecision.NotFound else RoomRequestDecision.Wait
    }

    private fun RoomKind.byName(): Boolean =
        this == RoomKind.Channel || this == RoomKind.Private || this is RoomKind.Team || this == RoomKind.Discussion

    /** The room name of a `channel/<name>` or `group/<name>` path (more segments may follow). */
    fun nameOf(path: String?): String? {
        val parts = path?.trim('/')?.split('/') ?: return null
        if (parts.size < 2 || parts[0] !in setOf("channel", "group")) return null
        return percentDecode(parts[1]).takeIf { it.isNotEmpty() }
    }
}

/** The room screen's room: its row in the list, while it is there. */
sealed interface RoomScreenState {
    data class Shown(val row: RoomRow) : RoomScreenState

    /** Not known yet (the list has not loaded since a restart). */
    data object Waiting : RoomScreenState

    /** The list has loaded and the room is no longer in it (left, deleted). */
    data object Gone : RoomScreenState
}

object RoomScreenRules {
    /**
     * [remembered] is the row the user tapped, or the list's latest row of the open room (the
     * list may be filtered since); [view] the latest list. The list's row wins (fresh name and
     * avatar). [held]: the room's handle is open; a room the list dropped (archived) stays on
     * screen then, with its composer's line, until the facade closes it (deleted, left).
     */
    fun state(rid: String, view: RoomListView, remembered: RoomRow?, loaded: Boolean, held: Boolean = false): RoomScreenState {
        view.row(rid)?.let { return RoomScreenState.Shown(it) }
        val unfiltered = view.filter.isBlank() && view.revision > 0u
        if (unfiltered && loaded) {
            return remembered?.takeIf { held && it.rid == rid }?.let { RoomScreenState.Shown(it) } ?: RoomScreenState.Gone
        }
        remembered?.takeIf { it.rid == rid }?.let { return RoomScreenState.Shown(it) }
        return RoomScreenState.Waiting
    }
}

/** "Show users as": the facade's `real_names` (null: as the server says). */
enum class NameMode { SERVER, FULL_NAMES, USERNAMES }

object PrefsRules {
    fun nameMode(realNames: Boolean?): NameMode = when (realNames) {
        null -> NameMode.SERVER
        true -> NameMode.FULL_NAMES
        false -> NameMode.USERNAMES
    }

    fun realNames(mode: NameMode): Boolean? = when (mode) {
        NameMode.SERVER -> null
        NameMode.FULL_NAMES -> true
        NameMode.USERNAMES -> false
    }

    fun withNames(prefs: RoomListPrefs, mode: NameMode) = prefs.copy(realNames = realNames(mode))

    fun withSort(prefs: RoomListPrefs, sort: RoomSort) = prefs.copy(sort = sort)

    fun sortText(sort: RoomSort): LocalizedText = text(
        when (sort) {
            RoomSort.ACTIVITY -> "settings.sort_newest"
            RoomSort.ACTIVITY_ASC -> "settings.sort_oldest"
            RoomSort.ALPHABETICAL -> "settings.sort_alpha"
        },
    )

    fun nameText(mode: NameMode): LocalizedText = text(
        when (mode) {
            NameMode.SERVER -> "settings.names_server"
            NameMode.FULL_NAMES -> "settings.names_real"
            NameMode.USERNAMES -> "settings.names_usernames"
        },
    )
}

private fun Char.isHexDigit() = this in '0'..'9' || this in 'a'..'f' || this in 'A'..'F'

/** Decodes `%XX` escapes as UTF-8; a malformed escape stays as it is. A `+` stays a `+`. */
fun percentDecode(s: String): String {
    if ('%' !in s) return s
    val out = java.io.ByteArrayOutputStream(s.length)
    var i = 0
    while (i < s.length) {
        val c = s[i]
        if (c == '%' && i + 2 < s.length && s[i + 1].isHexDigit() && s[i + 2].isHexDigit()) {
            out.write(s.substring(i + 1, i + 3).toInt(16))
            i += 3
            continue
        }
        out.write(c.toString().toByteArray(Charsets.UTF_8))
        i++
    }
    return out.toString(Charsets.UTF_8.name())
}
