package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TargetRooms
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel

/**
 * The page that picks where a message goes ([Screen.Pick]), over [room] or its [thread] whose menu
 * opened it. [rooms]: which rooms it offers and takes; [quote]: the message, which the composer of the
 * picked room then holds ([QuoteDraft.rid] set). Each is a page of its own (no equality by content).
 * In memory only: never saved, never logged.
 */
class OpenPick(val room: OpenRoom, val thread: OpenThread?, val rooms: TargetRooms, val quote: QuoteDraft) {
    val serverId: String get() = room.serverId

    override fun toString(): String = "OpenPick(rooms=$rooms)"

    companion object {
        /** Forwarding the message of [draft], which its timeline shows in [room] or its [thread]. */
        fun forward(room: OpenRoom, thread: OpenThread?, draft: QuoteDraft): OpenPick =
            OpenPick(room, thread, TargetRooms.FORWARD, draft.copy(rid = room.rid))
    }
}

/** The search of one [OpenPick]: the rooms and people for the text in its field, the user's own rooms before anything is typed. */
class RoomPicker(
    val pick: OpenPick,
    private val scope: CoroutineScope,
    pauseMs: Long,
    find: suspend (String) -> FindResults,
    log: (String) -> Unit,
) {
    val search = FindSearch(scope, pauseMs, find, log, asksEmpty = true)
    private val focus = AtomicBoolean(true)

    /** The field's text: here, so that a rotation keeps it; never in the saved state. */
    @Volatile
    var typed: String = ""
        private set

    fun start() = search.start()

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
    /** The page's title: the desktop's, for one message. */
    fun title(): LocalizedText = text("quick_switcher.forward_title", "count" to 1)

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
     * server is asked or could not be, or that nothing fits.
     */
    fun lines(find: FindState, me: String?): List<SearchItem> {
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
        }
        if (out.isEmpty()) out += SearchItem.Nothing
        return out
    }

    /** How the search ended, for a screen reader; null while it runs and where its own line says it. */
    fun outcome(lines: List<SearchItem>): LocalizedText? {
        if (lines.any { it == SearchItem.Asking || it is SearchItem.Partial }) return null
        return SpokenRules.outcome(null, lines.count { it is SearchItem.Found }, more = false, NOTHING)
    }

    val NOTHING: LocalizedText = text("quick_switcher.no_results")
}
