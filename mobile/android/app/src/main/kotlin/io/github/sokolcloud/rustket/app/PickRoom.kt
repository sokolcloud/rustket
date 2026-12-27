package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TargetRooms
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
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
enum class PickRooms {
    /** Loaded once, or a saved list is there ([RoomListView.knows]). */
    KNOWN,
    /** Being loaded. */
    ASKED,
    /** Not loaded, and the account is not connected. */
    OFFLINE,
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
) {
    val search = FindSearch(scope, pauseMs, find, log, asksEmpty = true)
    // Not over what was shared: the workspace and the rooms are read first.
    private val focus = AtomicBoolean(pick.shared == null)

    private val roomsFlow = MutableStateFlow(PickRules.known(list.value, account.value.snapshot))

    /** Whether nothing found means that there is nothing. */
    val rooms: StateFlow<PickRooms> = roomsFlow.asStateFlow()

    /** The field's text: here, so that a rotation keeps it; never in the saved state. */
    @Volatile
    var typed: String = ""
        private set

    /** Asks for the own rooms, and again whenever the account's list has others ([PickRules.basis]). */
    fun start() {
        var basis = PickRules.basis(list.value)
        search.start()
        scope.launch {
            combine(list, account) { l, a -> l to a.snapshot }.collect { (l, a) ->
                val now = PickRules.basis(l)
                if (now != basis) {
                    basis = now
                    // Before the page may say that there is nothing.
                    search.refresh()
                }
                roomsFlow.value = PickRules.known(l, a)
            }
        }
    }

    fun type(text: String) {
        typed = text
        search.typed(text)
    }

    /** Whether the field takes the focus: once, when the page opens. */
    fun takeFocus(): Boolean = focus.getAndSet(false)

    fun close() {
        search.close()
        scope.cancel()
    }
}

object PickRules {
    /** What [list] and [account]'s connection say of the own rooms; a connection that is just being made is waited for, as by the list's strip. */
    fun known(list: RoomListView, account: AccountSnapshot): PickRooms {
        val c = account.connection
        return when {
            list.revision != 0uL && list.knows -> PickRooms.KNOWN
            c is Connection.Online || c is Connection.Connecting || c is Connection.Reconnecting && c.attempt <= 1u -> PickRooms.ASKED
            account.phase is AccountPhase.Suspended -> PickRooms.ASKED
            else -> PickRooms.OFFLINE
        }
    }

    /** What of [list] an answer depends on: whether it was loaded, its rooms and their names; not their order, which changes with each message. */
    fun basis(list: RoomListView): Any = Triple(list.knows, list.loaded, list.sections.flatMapTo(HashSet()) { s -> s.rooms.map { it.rid to it.name } })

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
     * server is asked or could not be, or that nothing fits; that only once the own [rooms] are known.
     */
    fun lines(find: FindState, me: String?, rooms: PickRooms = PickRooms.KNOWN): List<SearchItem> {
        val out = ArrayList<SearchItem>()
        rooms(find.results).mapTo(out) { SearchItem.Found(it) }
        val people = people(find.results, me)
        if (people.isNotEmpty()) {
            out += SearchItem.Title(text("room_composer.ac.people"), "find:people")
            people.mapTo(out) { SearchItem.Found(it) }
        }
        when {
            find.asking -> out += SearchItem.Asking
            find.partial -> out += SearchItem.Partial(find.canRetry)
            rooms == PickRooms.ASKED -> out += SearchItem.Asking
            rooms == PickRooms.OFFLINE -> out += SearchItem.Offline
        }
        if (out.isEmpty()) out += SearchItem.Nothing
        return out
    }

    /** How the search ended, for a screen reader; null while it runs and where its own line says it. */
    fun outcome(lines: List<SearchItem>): LocalizedText? {
        if (lines.any { it == SearchItem.Asking || it is SearchItem.Partial }) return null
        return SpokenRules.outcome(null, lines.count { it is SearchItem.Found }, more = false, if (SearchItem.Offline in lines) OFFLINE else NOTHING)
    }

    /** Whether the page of a share names its workspace: the only one signed in of several [configured]. */
    fun onlyWorkspace(pick: OpenPick, configured: Int): Boolean = pick.shared != null && pick.accounts.size == 1 && configured > 1

    val OFFLINE: LocalizedText = text("mobile.search_all.offline")

    val NOTHING: LocalizedText = text("quick_switcher.no_results")
}
