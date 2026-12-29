package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.FoundPerson
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import java.text.BreakIterator
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** One row of the search's "People" and "Other rooms" sections. */
sealed interface FoundLine {
    /** The list's key: one per person or room. */
    val key: String

    /** What a tap opens. */
    val target: AppTarget

    /** The title shown (and the "Opening…" screen's). */
    val title: String

    /** A person without a direct room in the list: [name] is the full name when the server gives one; [userId] their card's. */
    data class Person(
        val username: String,
        val name: String?,
        val avatarUrl: String,
        val status: PresenceStatus?,
        val userId: String = "",
    ) : FoundLine {
        override val key: String get() = "p:$username"
        override val target: AppTarget get() = AppTarget.User(username)
        override val title: String get() = name?.takeIf { it.isNotBlank() } ?: username
    }

    /** A room that is not among the list's rows: hidden, archived, or not joined. */
    data class Room(
        val rid: String,
        val kind: RoomKind,
        override val title: String,
        val avatarUrl: String,
        val joined: Boolean,
        val hidden: Boolean,
        val archived: Boolean,
    ) : FoundLine {
        override val key: String get() = "r:$rid"
        override val target: AppTarget get() = AppTarget.Room(rid)
    }
}

/**
 * What the search adds to the list's own rows: [mine], the user's own visible rooms the list's
 * filter did not show (the core matches more loosely, as the desktop's switcher), listed with
 * the user's rooms; then the sections "People" and "Other rooms" (hidden, archived, not joined).
 */
data class FindSections(
    val people: List<FoundLine.Person>,
    val rooms: List<FoundLine.Room>,
    val mine: List<FoundLine.Room> = emptyList(),
) {
    val empty: Boolean get() = people.isEmpty() && rooms.isEmpty() && mine.isEmpty()

    companion object {
        val EMPTY = FindSections(emptyList(), emptyList())
    }
}

/** Texts cut to what a field takes. */
object TextLimits {
    /** The longest name of a file in a notice, in characters. */
    const val FILE_NAME = 40

    /** [text] cut in the middle to at most [max] characters (code points), [tail] of them its end: a name's ending stays. */
    fun middle(text: String, max: Int, tail: Int = (max - 1) / 2): String {
        if (text.length <= max || text.codePointCount(0, text.length) <= max) return text
        val head = text.substring(0, text.offsetByCodePoints(0, max - 1 - tail)).trimEnd()
        return head + "…" + text.substring(text.offsetByCodePoints(text.length, -tail)).trimStart()
    }

    /** [text] cut to at most [max] characters (code points), never inside what is drawn as one ([whole]). */
    fun cut(text: String, max: Int): String =
        if (text.length <= max || text.codePointCount(0, text.length) <= max) text else text.substring(0, whole(text, text.offsetByCodePoints(0, max.coerceAtLeast(0))))

    /**
     * [at], or a little before it where a cut there would part what is drawn as one. Asked both
     * ways, since each misses some: the iterator of the tests' Java parts emoji and flags, `\X`
     * the joined letters of Devanagari. Never between the halves of a pair.
     */
    fun whole(text: String, at: Int): Int {
        var from = maxOf(0, at - MAX_BACK)
        // Flags are pairs of letters, counted from where their row begins.
        while (from > 0 && (text[from] == '\uD83C' || text[from] in '\uDDE6'..'\uDDFF')) from--
        val near = text.substring(from, minOf(at + 2, text.length))
        val starts = CHARACTER.findAll(near).mapTo(HashSet()) { it.range.first }
        val breaks = BreakIterator.getCharacterInstance().apply { setText(near) }
        val last = if (at <= MAX_BACK) 0 else at - MAX_BACK + 1
        for (i in at downTo last) if (i - from in starts && breaks.isBoundary(i - from) && !inPair(text, i)) return i
        return if (inPair(text, at)) at - 1 else at
    }

    private fun inPair(text: String, i: Int): Boolean = i > 0 && i < text.length && text[i].isLowSurrogate() && text[i - 1].isHighSurrogate()

    /**
     * [new] as an edit of [old], within [max] characters (code points): what the edit put in (between
     * the longest common prefix and suffix of the two) is cut so the whole fits, and the rest of the
     * text is kept whole; never inside what is drawn as one ([whole]). An [old] already over [max]: [cut].
     */
    fun fit(old: String, new: String, max: Int): String = fitted(old, new, max).first

    /**
     * [fit], with where the cursor goes when the edit was cut: right after what was kept of the
     * insertion (null: nothing was cut, the field keeps its own selection).
     */
    fun fitted(old: String, new: String, max: Int): Pair<String, Int?> {
        if (new.length <= max || new.codePointCount(0, new.length) <= max) return new to null
        var p = 0
        while (p < old.length && p < new.length && old[p] == new[p]) p++
        var s = 0
        while (s < old.length - p && s < new.length - p && old[old.length - 1 - s] == new[new.length - 1 - s]) s++
        // Neither edge inside a pair: the prefix does not end on a high surrogate, the suffix does not start on a low one.
        if (p > 0 && Character.isHighSurrogate(new[p - 1])) p--
        if (s > 0 && Character.isLowSurrogate(new[new.length - s])) s--
        val end = new.length - s
        val room = max - new.codePointCount(0, p) - new.codePointCount(end, new.length)
        if (room < 0) return cut(new, max).let { it to it.length }
        val kept = maxOf(p, whole(new, new.offsetByCodePoints(p, room)))
        return (new.substring(0, kept) + new.substring(end)) to kept
    }

    private const val MAX_BACK = 64
    private val CHARACTER = Regex("\\X")
}

object FindRules {
    /** The facade's longest search text, in characters; a longer one is not asked. */
    const val MAX_TEXT = 256

    /**
     * The sections of [results] under the list's rows ([listed]: the room ids the list shows;
     * [partner]: whether the list shows a direct room with a user name), in the facade's order,
     * each person and room once (the server may repeat a row): people without a direct room the
     * list shows, rooms the list does not show, the user's own visible ones apart ([FindSections.mine]).
     */
    fun sections(results: FindResults?, partner: (String) -> Boolean = { false }, listed: (String) -> Boolean): FindSections {
        if (results == null) return FindSections.EMPTY
        val people = results.people
            .filter { p -> p.directRid?.let(listed) != true && !partner(p.user.username) }
            .distinctBy { it.user.username }
            .map(::person)
        val (mine, rooms) = results.rooms
            .filter { r -> !listed(r.rid) }
            .distinctBy { it.rid }
            .map(::room)
            .partition { it.joined && !it.hidden && !it.archived }
        return FindSections(people, rooms, mine)
    }

    fun person(p: FoundPerson) = FoundLine.Person(p.user.username, p.user.name, p.user.avatarUrl, p.user.status, p.user.userId)

    fun room(r: FoundRoom) = FoundLine.Room(r.rid, r.kind, r.title, r.avatarUrl, r.joined, r.hidden, r.archived)

    /** A found room's mark: archived, hidden, or not joined (none for a room of the user's own, [FindSections.mine]). */
    fun mark(room: FoundLine.Room): LocalizedText? = when {
        room.archived -> text("quick_switcher.archived")
        room.hidden -> text("quick_switcher.hidden")
        !room.joined -> text("quick_switcher.not_joined")
        else -> null
    }

    /** Whether [lines] hold a "Retry" that takes a tap. */
    fun retry(lines: List<SearchItem>): Boolean = lines.any { it is SearchItem.Partial && it.canRetry }

    /** Whether [text] (trimmed) is one the facade takes. */
    fun askable(text: String): Boolean = text.isNotEmpty() && text.codePointCount(0, text.length) <= MAX_TEXT
}

/**
 * What the search's sections show for [text] (the trimmed text they belong to; empty: nothing):
 * [results] the last answer for exactly this text, [asking] while one is on its way, [partial]
 * when the server's part is missing (a partial answer or a failure) with a Retry that takes a tap
 * once [canRetry].
 */
data class FindState(
    val text: String = "",
    val results: FindResults? = null,
    val asking: Boolean = false,
    val partial: Boolean = false,
    val canRetry: Boolean = false,
) {
    companion object {
        val NONE = FindState()
    }
}

/**
 * The room list search's people and rooms (`Account.find`), asked after the same pause as the
 * list's filter ([pauseMs]). A new text drops the rows of the old one at once and cancels its
 * call; only the answer of the latest request for the text on screen is shown. A partial answer
 * (also a `Cancelled` one: the facade replaced the call with another search's) shows its rows and
 * offers Retry, after the facade's wait when it gave one; nothing is asked again by itself except
 * once by [again]. The text is never logged.
 */
class FindSearch(
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    private val find: suspend (String) -> FindResults,
    private val log: (String) -> Unit,
    /** Whether an empty text is asked too: the page that picks a room lists the user's own rooms for it ([start]). */
    private val asksEmpty: Boolean = false,
) {
    private val lock = Any()
    private var seq = 0L
    private var job: Job? = null
    private var waitJob: Job? = null
    private val stateFlow = MutableStateFlow(FindState.NONE)

    val state: StateFlow<FindState> = stateFlow.asStateFlow()

    /** Asks for the empty field ([asksEmpty]), or for what it holds already ([typed]), now. */
    fun start(typed: String = "") = synchronized(lock) { ask(typed.trim(), pause = false) }

    private fun askable(text: String): Boolean = FindRules.askable(text) || asksEmpty && text.isEmpty()

    /** The field holds [typed]; asked once typing pauses. */
    fun typed(typed: String) = synchronized(lock) {
        val text = typed.trim()
        if (text == stateFlow.value.text) return
        ask(text, pause = true)
    }

    /**
     * The search came back to the front with its text (a room opened from it was left): the
     * text is asked again after the pause, as a typed one, one request; the rows stay until
     * the answer. Nothing for a text the facade does not take.
     */
    fun again() = synchronized(lock) {
        val s = stateFlow.value
        if (!askable(s.text)) return
        ask(s.text, pause = true, keep = s.results)
    }

    /**
     * What an answer is made of changed (the account's rooms): the text is asked again behind the rows on
     * screen, which keep their places ([kept]); said to be asked only while there are none. Not while the
     * server lets it wait.
     */
    fun refresh() = synchronized(lock) {
        val s = stateFlow.value
        if (!askable(s.text) || s.partial && !s.canRetry) return
        ask(s.text, pause = s.text.isNotEmpty(), keep = s.results, quiet = !s.asking && s.results?.let { it.rooms.isEmpty() && it.people.isEmpty() } == false)
    }

    /** [new] with the rows [old] had first, in their order. */
    private fun kept(old: FindResults, new: FindResults): FindResults {
        fun <T> order(old: List<T>, new: List<T>, key: (T) -> String): List<T> {
            val now = new.associateBy(key)
            val before = old.map(key).filter { it in now }.distinct()
            return before.map(now::getValue) + new.filter { key(it) !in before.toSet() }
        }
        return new.copy(rooms = order(old.rooms, new.rooms) { it.rid }, people = order(old.people, new.people) { it.user.username })
    }

    /** Asks again for the text on screen, now (the Retry of a partial answer). */
    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        if (!s.partial || !s.canRetry || s.asking) return
        ask(s.text, pause = false, keep = s.results)
    }

    /** The search closed: nothing more is shown or asked. */
    fun close() = synchronized(lock) {
        seq++
        job?.cancel()
        waitJob?.cancel()
        stateFlow.value = FindState.NONE
    }

    /** Under [lock]. */
    private fun ask(text: String, pause: Boolean, keep: FindResults? = null, quiet: Boolean = false) {
        val mine = ++seq
        job?.cancel()
        waitJob?.cancel()
        if (!askable(text)) {
            stateFlow.value = FindState(text)
            return
        }
        stateFlow.value = if (quiet) stateFlow.value else FindState(text, results = keep, asking = true)
        job = scope.launch {
            if (pause) delay(pauseMs)
            val answer = try {
                Result.success(find(text))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != seq) return@launch
                answer.fold(
                    onSuccess = { answered ->
                        val r = if (quiet && keep != null) kept(keep, answered) else answered
                        stateFlow.value = FindState(text, r, asking = false, partial = !r.complete, canRetry = r.retryAfterMs == null)
                        if (!r.complete) r.retryAfterMs?.let { waitRetry(mine, it.toSafeLong()) }
                    },
                    onFailure = { e ->
                        val info = ErrorText.info(e as FfiException)
                        if (info.kind == ErrorKind.Cancelled) {
                            // Replaced by a newer call of the account's (another search): the
                            // server's part is missing for this text, which Retry asks again.
                            stateFlow.update { it.copy(asking = false, partial = true, canRetry = true) }
                            return@fold
                        }
                        log("find failed: ${e.javaClass.simpleName}")
                        val wait = (info.kind as? ErrorKind.RateLimited)?.retryAfterMs
                        stateFlow.update { it.copy(asking = false, partial = true, canRetry = wait == null) }
                        wait?.let { waitRetry(mine, it.toSafeLong()) }
                    },
                )
            }
        }
    }

    /** Under [lock]: Retry takes a tap once the facade's wait is over (it asks nothing by itself). */
    private fun waitRetry(mine: Long, ms: Long) {
        waitJob = scope.launch {
            delay(ms)
            synchronized(lock) { if (mine == seq) stateFlow.update { it.copy(canRetry = true) } }
        }
    }
}

/** One line of the room list while the search field has text. */
sealed interface SearchItem {
    val key: String

    /** A line of the account's own list for this filter. */
    data class Own(val item: RoomItem) : SearchItem {
        override val key: String get() = item.key
    }

    /** The own list is being computed for this filter. */
    data object Waiting : SearchItem {
        override val key: String get() = "find:waiting"
    }

    /** A section's title ("People", "Other rooms"). */
    data class Title(val text: LocalizedText, override val key: String) : SearchItem

    data class Found(val line: FoundLine) : SearchItem {
        override val key: String get() = "f:" + line.key
    }

    /** The server is being asked (a quiet progress line). */
    data object Asking : SearchItem {
        override val key: String get() = "find:asking"
    }

    /** The server's part is missing: "Could not ask the server" with Retry ([canRetry]: it takes a tap). */
    data class Partial(val canRetry: Boolean) : SearchItem {
        override val key: String get() = "find:partial"
    }

    /** Nothing at all for this text. */
    data object Nothing : SearchItem {
        override val key: String get() = "find:nothing"
    }

    /** The account's rooms are not known: the last try failed. */
    data class Missing(val rooms: PickRooms.Missing) : SearchItem {
        override val key: String get() = "find:missing"
    }

    /** "Search messages" with [text]: opens the search of every room's messages with it. */
    data class Messages(val text: String) : SearchItem {
        override val key: String get() = "find:messages"

        // The search text is never written out.
        override fun toString(): String = "Messages(text=${text.length})"
    }
}

object SearchLines {
    /**
     * How the search ended, for a screen reader: the rooms and people of [lines], each once. Null
     * while the list or the server is asked, and when the server's part is missing, whose own line is live.
     */
    fun outcome(lines: List<SearchItem>): LocalizedText? {
        if (lines.any { it == SearchItem.Waiting || it == SearchItem.Asking || it is SearchItem.Partial }) return null
        val own = lines.mapNotNullTo(HashSet()) { ((it as? SearchItem.Own)?.item as? RoomItem.Room)?.row?.rid }
        return SpokenRules.outcome(null, own.size + lines.count { it is SearchItem.Found }, more = false, text("sidebar.no_results"))
    }

    /**
     * The lines for [filter] (the field's text): the own list's ([content], as [ListRules.content]
     * judged it), then the found people and rooms of [find] only while it is for this very text
     * (trimmed), never a previous text's. [listed]: whether the list shows a room id (the found
     * rows leave those out); [partner]: whether it shows a direct room with a user name (that
     * person is not offered again). The user's own rooms the filter did not show come right
     * after the own rows. Once the text can be asked and the own list is computed for it,
     * "Search messages" with it ([SearchItem.Messages]) comes right after the list's own rows and
     * before every row the server sends later (its own rooms, people, rooms): it appears once, in
     * its final place, so nothing lands above it under a finger (the room a user opens out of habit
     * keeps its place: that tap starts no search of every room); with no own row it is the first.
     * While the own list is still computed ([SearchItem.Waiting]) it is not shown.
     */
    fun of(
        content: ListContent,
        find: FindState,
        filter: String,
        partner: (String) -> Boolean = { false },
        listed: (String) -> Boolean,
    ): List<SearchItem> {
        val text = filter.trim()
        val out = ArrayList<SearchItem>()
        val settled = when (content) {
            is ListContent.Rooms -> {
                content.view.items.mapTo(out) { SearchItem.Own(it) }
                true
            }
            ListContent.Searching, ListContent.Loading -> {
                out += SearchItem.Waiting
                false
            }
            ListContent.NothingFound, ListContent.NoRooms -> true
        }
        val messagesAt = out.size
        val mine = find.text == text
        val sections = if (mine) FindRules.sections(find.results, partner, listed) else FindSections.EMPTY
        sections.mine.mapTo(out) { SearchItem.Found(it) }
        if (sections.people.isNotEmpty()) {
            out += SearchItem.Title(text("room_composer.ac.people"), "find:people")
            sections.people.mapTo(out) { SearchItem.Found(it) }
        }
        if (sections.rooms.isNotEmpty()) {
            out += SearchItem.Title(text("mobile.find.other_rooms"), "find:rooms")
            sections.rooms.mapTo(out) { SearchItem.Found(it) }
        }
        // A text not answered yet (or not asked yet: the pause) shows the quiet line too.
        val asking = if (mine) find.asking else FindRules.askable(text)
        when {
            asking -> out += SearchItem.Asking
            mine && find.partial -> out += SearchItem.Partial(find.canRetry)
        }
        if (out.isEmpty()) out += SearchItem.Nothing
        if (settled && FindRules.askable(text)) out.add(messagesAt, SearchItem.Messages(text))
        return out
    }
}
