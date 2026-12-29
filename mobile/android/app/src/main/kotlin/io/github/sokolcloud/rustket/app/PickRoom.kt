package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TargetRooms
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * The page that picks where a message goes ([Screen.Pick]), over [room] or its [thread] whose menu
 * opened it. [rooms]: which rooms it offers and takes; [quote]: the message, which the composer of the
 * picked room then holds ([QuoteDraft.rid] set). Each is a page of its own (no equality by content).
 * Or where what another app shared goes ([shared]): over any screen, without a message, to a room of
 * [serverId], one of the signed-in [accounts]. In memory only: never saved, never logged.
 */
class OpenPick private constructor(
    val serverId: String,
    val room: OpenRoom?,
    val thread: OpenThread?,
    val rooms: TargetRooms,
    val quote: QuoteDraft?,
    val shared: Shared? = null,
    val accounts: List<String> = emptyList(),
) {
    override fun toString(): String = "OpenPick(rooms=$rooms)"

    companion object {
        /** Forwarding the message of [draft], which its timeline shows in [room] or its [thread]. */
        fun forward(room: OpenRoom, thread: OpenThread?, draft: QuoteDraft): OpenPick =
            OpenPick(room.serverId, room, thread, TargetRooms.FORWARD, draft.copy(rid = room.rid))

        /** What another app shared goes to a room of [serverId], encrypted ones too. */
        fun share(serverId: String, accounts: List<String>, shared: Shared): OpenPick =
            OpenPick(serverId, null, null, TargetRooms.WRITE, null, shared, accounts)
    }
}

/** Whether the account's own rooms are there to be picked. */
sealed interface PickRooms {
    /** Loaded once, or a saved list is there ([RoomListView.knows]). */
    data object Known : PickRooms

    /** Being loaded. */
    data object Asked : PickRooms

    /**
     * Not loaded: [why] the last try failed, and whether the person can have it tried at once ([retry]). The next try
     * is due at [nextAtMs] of the app's clock, or [runs]: the line and its button then keep their place, and the
     * keyboard's focus and a screen reader theirs on it. [taps]: how many of the person's tries it answers.
     */
    data class Missing(
        val why: LocalizedText,
        val retry: Boolean,
        val nextAtMs: Long? = null,
        val runs: Boolean = false,
        val taps: Int = 0,
    ) : PickRooms
}

/** The search of one [OpenPick]: the rooms and people for the text in its field, the user's own rooms before anything is typed. */
class RoomPicker(
    val pick: OpenPick,
    private val scope: CoroutineScope,
    pauseMs: Long,
    find: suspend (String) -> FindResults,
    log: (String) -> Unit,
    /** The account's room list and its state. */
    private val list: StateFlow<RoomListView>,
    private val account: StateFlow<TimedSnapshot>,
    /** What the field holds as the search starts ([PickRules.kept]). */
    typed: String = "",
) {
    val search = FindSearch(scope, pauseMs, find, log, asksEmpty = true)
    // Not over what was shared: the workspace and the rooms are read first, without a soft keyboard over them.
    private val focus = AtomicBoolean(pick.shared == null)

    private val roomsFlow = MutableStateFlow(PickRules.known(list.value, account.value))

    /** Whether nothing found means that there is nothing. */
    val rooms: StateFlow<PickRooms> = roomsFlow.asStateFlow()

    private val taps = MutableStateFlow(0)

    /** The last of the [taps] whose outcome was said; -1: not even the first failure. Main thread. */
    private var said = -1

    /** What a screen reader is told of how the search ended: for a text typed here or kept from the workspace before, not again after a rotation. */
    val outcome = OutcomeWatch("", null)

    /** Gives the field the keyboard's focus, at once; null while there is no field. Main thread. */
    var field: (() -> Unit)? = null

    /** The field's text: here, so that a rotation keeps it; never in the saved state. */
    @Volatile
    var typed: String = typed
        private set

    /** Asks for the own rooms, and again whenever the account's list has others ([PickRules.basis]). */
    fun start() {
        var basis = PickRules.basis(list.value)
        search.start(typed)
        scope.launch {
            var seen = 0
            var tapped: TimedSnapshot? = null
            combine(list, account, taps) { l, a, t -> Triple(l, a, t) }.collectLatest { (l, a, t) ->
                val now = PickRules.basis(l)
                if (now != basis) {
                    basis = now
                    // Before the page may say that there is nothing.
                    search.refresh()
                }
                val known = PickRules.known(l, a)
                if (t != seen) {
                    seen = t
                    tapped = a
                }
                val before = roomsFlow.value
                when {
                    known == PickRooms.Known -> Unit
                    // The state of before the tap: its try has not begun, or changes nothing.
                    a === tapped -> delay(PickRules.TAP_ANSWERED_MS)
                    // A try that is refused at once leaves the page as it is.
                    known == PickRooms.Asked && before is PickRooms.Missing && !before.runs -> delay(PickRules.ASKED_SHOWN_MS)
                }
                tapped = null
                roomsFlow.update { PickRules.after(it, known, t) }
            }
        }
    }

    /** The person has the rooms asked for again: the page says so at once. */
    fun asked() {
        roomsFlow.update { if (it is PickRooms.Missing) PickRules.after(it, PickRooms.Asked, taps.value) else it }
        taps.update { it + 1 }
    }

    /** Whether a screen reader is told of [missing] now: the first time, and once for each try the person asked for. */
    fun says(missing: PickRooms.Missing): Boolean {
        if (missing.runs || missing.taps == said) return false
        said = missing.taps
        return true
    }

    fun goToField() {
        field?.invoke()
    }

    fun type(text: String) {
        typed = text
        search.typed(text)
    }

    /** Whether the field takes the focus, also of one who uses no keys: once, when the page opens. */
    fun takeFocus(): Boolean = focus.getAndSet(false)

    fun close() {
        search.close()
        scope.cancel()
    }
}

object PickRules {
    /** How long a further try lasts before the page says that it runs. */
    const val ASKED_SHOWN_MS = 300L

    /** How long a tap on "Retry now" may change nothing before the page says again how it stands. */
    const val TAP_ANSWERED_MS = 2_000L

    /**
     * What [list] and [account] say of the own rooms. Between two tries (of the connection or of the load) the page
     * says why the last one failed; while one runs, and over a live connection that was only just lost, it waits.
     */
    fun known(list: RoomListView, timed: TimedSnapshot): PickRooms {
        val account = timed.snapshot
        val c = account.connection
        val sync = account.sync
        fun failed(error: ErrorInfo, retryInMs: ULong?) =
            PickRooms.Missing(text("mobile.sync.failed", "error" to ErrorText.of(error)), retry = true, nextAtMs = timed.dueAt(retryInMs))
        return when {
            list.revision != 0uL && list.knows -> PickRooms.Known
            account.phase is AccountPhase.Suspended -> PickRooms.Asked
            c is Connection.Connecting || c is Connection.Reconnecting && c.retryInMs == null -> PickRooms.Asked
            sync is SyncStatus.Retrying -> failed(sync.error, sync.retryInMs)
            c is Connection.Online -> PickRooms.Asked
            c is Connection.Reconnecting -> {
                val reason = c.reason
                when {
                    c.attempt <= 1u && reason == null -> PickRooms.Asked
                    reason != null -> failed(reason, c.retryInMs)
                    else -> PickRooms.Missing(OFFLINE, retry = true, nextAtMs = timed.dueAt(c.retryInMs))
                }
            }
            c is Connection.Failed -> PickRooms.Missing(StatusText.connection(account.phase, c, 0).text, retry = true)
            else -> PickRooms.Missing(OFFLINE, retry = false)
        }
    }

    private fun TimedSnapshot.dueAt(retryInMs: ULong?): Long? = retryInMs?.let { receivedAtMs + it.toSafeLong() }

    /**
     * What the page shows of [now] after [before], the person having tapped [taps] times: "Retry now", once there,
     * goes only with the rooms' coming. Where it went under the keyboard's focus that would jump to Back, and a
     * second Enter end the page.
     */
    fun after(before: PickRooms, now: PickRooms, taps: Int): PickRooms = when {
        before !is PickRooms.Missing || !before.retry -> if (now is PickRooms.Missing) now.copy(taps = taps) else now
        now == PickRooms.Asked -> before.copy(nextAtMs = null, runs = true)
        now is PickRooms.Missing -> now.copy(retry = true, taps = taps)
        else -> now
    }

    /** What stands under [missing]'s sentence at [nowMs]: when the next try is due, or that one runs; null: neither. */
    fun detail(missing: PickRooms.Missing, nowMs: Long): LocalizedText? {
        if (missing.runs) return ASKING
        val left = (missing.nextAtMs ?: return null) - nowMs
        return if (left > 0) text("mobile.connection.next_attempt", "count" to Countdown.seconds(left)) else ASKING
    }

    /** What of [list] an answer depends on: whether it was loaded, its rooms and their names; not their order, which changes with each message. */
    fun basis(list: RoomListView): Any = Triple(list.knows, list.loaded, list.sections.flatMapTo(HashSet()) { s -> s.rooms.map { it.rid to it.name } })

    /**
     * What makes the page of [pick] a page of its own: each forwarding, and each share, which keeps its page, and
     * the keyboard's focus on it, when another workspace is chosen.
     */
    fun page(pick: OpenPick): Any = pick.shared ?: pick

    /** The text the search of [pick] starts with: what was typed on the same page ([page]) for the workspace [before]. */
    fun kept(before: RoomPicker?, pick: OpenPick): String =
        before?.takeIf { pick.shared != null && page(it.pick) === page(pick) }?.typed.orEmpty()

    /** The page's title: the desktop's, for one message. */
    fun title(pick: OpenPick? = null): LocalizedText =
        if (pick?.shared != null) ShareRules.title() else text("quick_switcher.forward_title", "count" to 1)

    /** The rooms a message can go to, in the facade's order. */
    fun rooms(results: FindResults?): List<FoundLine.Room> = results?.rooms.orEmpty().distinctBy { it.rid }.map(FindRules::room)

    /** The people without a room among [results], but [me]. */
    fun people(results: FindResults?, me: String?): List<FoundLine.Person> {
        val rooms = results?.rooms.orEmpty().mapTo(HashSet()) { it.rid }
        return results?.people.orEmpty()
            .filter { p -> p.directRid !in rooms && !NewRules.isMe(p.user.username, me) }
            .distinctBy { it.user.username }
            .map(FindRules::person)
    }

    /**
     * The lines for the text of [find]: the rooms, the people under their title, then that the
     * server is asked or could not be, or that nothing fits; that only once the own [rooms] are known. While they
     * are not, that is what the page says of the server: with them the text is asked again.
     */
    fun lines(find: FindState, me: String?, rooms: PickRooms = PickRooms.Known): List<SearchItem> {
        val out = ArrayList<SearchItem>()
        rooms(find.results).mapTo(out) { SearchItem.Found(it) }
        val people = people(find.results, me)
        if (people.isNotEmpty()) {
            out += SearchItem.Title(text("room_composer.ac.people"), "find:people")
            people.mapTo(out) { SearchItem.Found(it) }
        }
        when {
            rooms is PickRooms.Missing -> out += SearchItem.Missing(rooms)
            find.asking || rooms == PickRooms.Asked -> out += SearchItem.Asking
            find.partial -> out += SearchItem.Partial(find.canRetry)
        }
        if (out.isEmpty()) out += SearchItem.Nothing
        return out
    }

    /** How the search ended, for a screen reader; null while it runs and where its own line says it. */
    fun outcome(lines: List<SearchItem>): LocalizedText? {
        if (lines.any { it == SearchItem.Asking || it is SearchItem.Partial || it is SearchItem.Missing }) return null
        return SpokenRules.outcome(null, lines.count { it is SearchItem.Found }, more = false, NOTHING)
    }

    /** Whether the page of a share names its workspace: the only one signed in of several [configured]. */
    fun onlyWorkspace(pick: OpenPick, configured: Int): Boolean = pick.shared != null && pick.accounts.size == 1 && configured > 1

    val ASKING: LocalizedText = text("mobile.find.asking")

    /** The widest of [detail]'s countdowns: its line keeps one height. */
    val DETAIL_ROOM: LocalizedText = text("mobile.connection.next_attempt", "count" to Countdown.WIDEST)

    val OFFLINE: LocalizedText = text("mobile.search_all.offline")

    val NOTHING: LocalizedText = text("quick_switcher.no_results")
}
