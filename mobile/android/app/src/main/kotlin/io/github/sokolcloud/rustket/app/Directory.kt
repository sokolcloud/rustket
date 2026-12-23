package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.DirectoryKind
import io.github.sokolcloud.rustket.ffi.DirectoryPage
import io.github.sokolcloud.rustket.ffi.DirectoryQuery
import io.github.sokolcloud.rustket.ffi.DirectoryRow
import io.github.sokolcloud.rustket.ffi.DirectoryRowKind
import io.github.sokolcloud.rustket.ffi.DirectorySort
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomKind
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

object DirectoryRules {
    /** Whether the workspace menu offers the directory. */
    fun offered(a: Abilities): Boolean = a.directoryRooms || a.directoryPeople

    /** The tabs [a] allows, in the desktop's order (teams need no ability of their own). */
    fun tabs(a: Abilities): List<DirectoryKind> = if (!offered(a)) {
        emptyList()
    } else {
        buildList {
            if (a.directoryRooms) add(DirectoryKind.CHANNELS)
            if (a.directoryPeople) add(DirectoryKind.PEOPLE)
            add(DirectoryKind.TEAMS)
        }
    }

    /** The sorts a kind offers (the facade refuses another), as the desktop lists them. */
    fun sorts(kind: DirectoryKind): List<DirectorySort> = when (kind) {
        DirectoryKind.PEOPLE -> listOf(DirectorySort.NAME, DirectorySort.USERNAME, DirectorySort.CREATED)
        DirectoryKind.CHANNELS, DirectoryKind.TEAMS -> listOf(DirectorySort.NAME, DirectorySort.MEMBERS, DirectorySort.CREATED)
    }

    /**
     * The order after choosing [sort] (the desktop's): the same sort again turns the order
     * round; a new one starts ascending for names, descending for counts and dates.
     */
    fun choose(current: DirectorySort, ascending: Boolean, sort: DirectorySort): Boolean =
        if (sort == current) !ascending else sort == DirectorySort.NAME || sort == DirectorySort.USERNAME

    fun tabText(kind: DirectoryKind): LocalizedText = when (kind) {
        DirectoryKind.CHANNELS -> text("directory.channels")
        DirectoryKind.PEOPLE -> text("directory.users")
        DirectoryKind.TEAMS -> text("directory.teams")
    }

    fun sortText(sort: DirectorySort): LocalizedText = when (sort) {
        DirectorySort.NAME -> text("directory.sort_name")
        DirectorySort.USERNAME -> text("directory.sort_username")
        DirectorySort.MEMBERS -> text("directory.sort_members")
        DirectorySort.CREATED -> text("directory.sort_created")
    }

    /** What a tap on [row] opens: a person by user name (none without one), a room by id. */
    fun target(row: DirectoryRow): AppTarget? = when (row.kind) {
        DirectoryRowKind.User -> row.username?.takeIf { it.isNotEmpty() }?.let { AppTarget.User(it) }
        is DirectoryRowKind.Channel, is DirectoryRowKind.Team -> AppTarget.Room(row.id)
    }

    /** The list's key of [row]: its kind and id (two rows with one key are one row, the first kept). */
    fun key(row: DirectoryRow): String = when (row.kind) {
        DirectoryRowKind.User -> "u:"
        is DirectoryRowKind.Channel -> "c:"
        is DirectoryRowKind.Team -> "t:"
    } + row.id

    /** [shown] then the rows of a further [page], each key once: offset paging repeats a row when the order shifts between two pages. */
    fun append(shown: List<DirectoryRow>, page: List<DirectoryRow>): List<DirectoryRow> = (shown + page).distinctBy(::key)

    /**
     * Whether the list on screen has reached its end, so that the next page is asked: the first
     * page has answered and nothing is asked or failed, there is a next page, the layout
     * ([laidOut] items, [lastVisible] the last one on screen) is of the rows in [state] (the
     * [before] items above them, the rows, the end line), and the last row or the end line is
     * on screen. A first page that just landed in front of a stale layout reaches nothing.
     */
    fun reached(state: DirectoryState, lastVisible: Int?, laidOut: Int, before: Int): Boolean {
        if (!state.loaded || state.loading || state.error != null || state.nextOffset == null) return false
        if (lastVisible == null || laidOut != before + state.rows.size + 1) return false
        return lastVisible >= laidOut - 2
    }

    /** How a search ended, for a screen reader; null while a page is asked and for a failure, whose own line is live. */
    fun outcome(s: DirectoryState): LocalizedText? =
        if (!s.loaded || s.loading || s.error != null) null else SpokenRules.outcome(s.total, s.rows.size, s.nextOffset != null, text("directory.empty"))

    /** A person's mark: what the row is (a person, not a room). */
    fun kindText(row: DirectoryRow): LocalizedText? = if (row.kind == DirectoryRowKind.User) text("room_panel.role_user") else null

    /** "joined" beside a room the user is in; never beside a person. */
    fun joined(row: DirectoryRow): Boolean = row.joined && row.kind != DirectoryRowKind.User

    /** The room kind a row's avatar and icon are drawn as. */
    fun kind(row: DirectoryRow): RoomKind = when (val k = row.kind) {
        DirectoryRowKind.User -> RoomKind.Direct
        is DirectoryRowKind.Channel -> if (k.private) RoomKind.Private else RoomKind.Channel
        is DirectoryRowKind.Team -> RoomKind.Team(k.private)
    }

    /** The row's second line: a person's user name, a room's topic. */
    fun subtitle(row: DirectoryRow): String? = when (row.kind) {
        DirectoryRowKind.User -> row.username?.let { "@$it" }
        else -> row.topic?.takeIf { it.isNotBlank() }
    }

    /** "Members: N" of a room, "Rooms: N" of a team when the server counts them. */
    fun counts(row: DirectoryRow): List<LocalizedText> = buildList {
        if (row.kind != DirectoryRowKind.User) row.usersCount?.let { add(text("directory.members", "n" to it.toLong())) }
        if (row.kind is DirectoryRowKind.Team) row.roomsCount?.let { add(text("directory.rooms", "n" to it.toLong())) }
    }
}

/**
 * The directory screen's state: the tabs [abilities] allow, the [tab] on screen, the search
 * [text], the sort and order, the rows of the pages loaded so far ([rows]; [nextOffset] where
 * the next page starts, null when the server has no more), [loading] while a page is asked,
 * [error] the last page's failure (Retry takes a tap once [canRetry]). [loaded]: the first page
 * of this query has answered. [position]: the list's first row and offset, kept across a rotation.
 */
data class DirectoryState(
    val tabs: List<DirectoryKind> = emptyList(),
    val tab: DirectoryKind? = null,
    val text: String = "",
    val sort: DirectorySort = DirectorySort.NAME,
    val ascending: Boolean = true,
    val rows: List<DirectoryRow> = emptyList(),
    val total: Long? = null,
    val nextOffset: ULong? = null,
    val loaded: Boolean = false,
    val loading: Boolean = false,
    val error: LocalizedText? = null,
    val canRetry: Boolean = true,
    /** The query these rows belong to: a new tab, text or sort is a new one (the list goes back to its top). */
    val query: Long = 0,
)

/**
 * One directory screen's pages (`Account.directory`): a new tab, sort or text (asked after
 * [pauseMs]) drops the pages loaded and asks the first page again; an answer for an older query
 * is ignored. The next page is asked at the page's `next_offset` when the list reaches its end,
 * once per reach ([reachedEnd]). Lives while the screen is on the navigation (a rotation keeps
 * it); [close] ends it.
 */
class DirectoryModel(
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    private val load: suspend (DirectoryQuery) -> DirectoryPage,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var query = 0L
    private var job: Job? = null
    private var waitJob: Job? = null
    private var asked: ULong? = null
    private val stateFlow = MutableStateFlow(DirectoryState())

    val state: StateFlow<DirectoryState> = stateFlow.asStateFlow()

    /** Where the list was (first row, offset); the screen sets it and reads it back after a rotation. */
    @Volatile
    var position: Pair<Int, Int> = 0 to 0

    /** The query whose first page the screen has shown from its top ([DirectoryState.query]); a rotation does not move the list again. */
    @Volatile
    var topShown: Long = 0

    /** The abilities as the account publishes them: the tabs follow, a tab no longer allowed gives way. */
    fun abilities(a: Abilities) = synchronized(lock) {
        val tabs = DirectoryRules.tabs(a)
        val s = stateFlow.value
        if (tabs == s.tabs) return
        val tab = s.tab?.takeIf { it in tabs } ?: tabs.firstOrNull()
        if (tab == s.tab) {
            stateFlow.value = s.copy(tabs = tabs)
            return
        }
        stateFlow.value = s.copy(tabs = tabs, tab = tab, sort = DirectorySort.NAME, ascending = true)
        restart(pause = false)
    }

    fun selectTab(kind: DirectoryKind) = synchronized(lock) {
        val s = stateFlow.value
        if (kind == s.tab || kind !in s.tabs) return
        stateFlow.value = s.copy(tab = kind, sort = DirectorySort.NAME, ascending = true)
        restart(pause = false)
    }

    /** The field holds [input] (cut to the facade's longest text: a longer one is never asked). */
    fun type(input: String) = synchronized(lock) {
        val typed = TextLimits.cut(input, FindRules.MAX_TEXT)
        val s = stateFlow.value
        if (typed == s.text) return
        val again = typed.trim() != s.text.trim()
        stateFlow.value = s.copy(text = typed)
        if (again) restart(pause = true)
    }

    fun sort(sort: DirectorySort) = synchronized(lock) {
        val s = stateFlow.value
        val tab = s.tab ?: return
        if (sort !in DirectoryRules.sorts(tab)) return
        stateFlow.value = s.copy(sort = sort, ascending = DirectoryRules.choose(s.sort, s.ascending, sort))
        restart(pause = false)
    }

    /** The list's last row came on screen: the next page, if there is one and it was not asked yet. */
    fun reachedEnd() = synchronized(lock) {
        val s = stateFlow.value
        val next = s.nextOffset ?: return
        if (!s.loaded || s.loading || s.error != null || asked == next) return
        page(next, pause = false)
    }

    /** Asks again the page that failed. */
    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        if (s.error == null || !s.canRetry || s.loading) return
        page(if (s.loaded) s.nextOffset ?: return else 0u, pause = false)
    }

    fun close() = synchronized(lock) {
        query++
        scope.cancel()
    }

    /** Under [lock]: a new query; its pages start over. */
    private fun restart(pause: Boolean) {
        query++
        position = 0 to 0
        stateFlow.update {
            it.copy(rows = emptyList(), total = null, nextOffset = null, loaded = false, error = null, canRetry = true, query = query)
        }
        page(0u, pause)
    }

    /** Under [lock]: the page at [offset] of the current query. */
    private fun page(offset: ULong, pause: Boolean) {
        val s = stateFlow.value
        val kind = s.tab ?: return
        val mine = query
        job?.cancel()
        waitJob?.cancel()
        asked = offset
        val q = DirectoryQuery(kind, s.text.trim(), s.sort, s.ascending, offset)
        stateFlow.value = s.copy(loading = true, error = null)
        job = scope.launch {
            if (pause) delay(pauseMs)
            val answer = try {
                Result.success(load(q))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != query) return@launch
                answer.fold(
                    onSuccess = { p ->
                        stateFlow.update {
                            it.copy(
                                rows = DirectoryRules.append(if (offset == 0uL) emptyList() else it.rows, p.rows),
                                total = p.total.toLong(),
                                nextOffset = p.nextOffset,
                                loaded = true,
                                loading = false,
                            )
                        }
                    },
                    onFailure = { e ->
                        log("directory failed: ${e.javaClass.simpleName}")
                        val info = ErrorText.info(e as FfiException)
                        val wait = (info.kind as? ErrorKind.RateLimited)?.retryAfterMs
                        // The page may be asked again (Retry).
                        asked = null
                        stateFlow.update { it.copy(loading = false, error = ErrorText.room(info), canRetry = wait == null) }
                        if (wait != null) {
                            waitJob = scope.launch {
                                delay(wait.toSafeLong())
                                synchronized(lock) { if (mine == query) stateFlow.update { it.copy(canRetry = true) } }
                            }
                        }
                    },
                )
            }
        }
    }
}
