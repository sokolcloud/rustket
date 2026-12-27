package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.util.concurrent.atomic.AtomicBoolean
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

/** Why a page of a room's search failed: its sentence, and whether Retry is offered (a new text is the only way past the others). */
data class SearchFailure(val text: LocalizedText, val retry: Boolean)

/** What the search screen shows under its field, besides the hits. */
enum class SearchFooter {
    /** A blank text: what can be typed. */
    HINT,

    /** The first page is asked. */
    LOADING,

    /** The first page failed: its sentence in the list's place. */
    FAILED,

    /** The first page had no hit and there is no more. */
    NOTHING,

    /** A further page is asked: a progress row after the hits. */
    MORE,

    /** A further page failed: a row with its sentence and Retry after the hits. */
    ERROR,

    /** Nothing after the hits (the end of all hits, or more to reach). */
    NONE,
}

/**
 * Why words typed to search a room stay on the phone (`RoomEncryption.search`), said in place of
 * the search field.
 */
object SearchBlockRules {
    /** What [timeline]'s header says; null while it is the handle's placeholder, which knows nothing of the room. */
    fun of(timeline: TimelineSnapshot?): Known? {
        val t = timeline ?: return null
        if (t.epoch == 0uL && t.version == 0uL && t.header.avatarUrl.isEmpty()) return null
        return Known(t.header.encryption.search)
    }

    /** What the room's header says: [why], null where the room is searched. */
    data class Known(val why: SearchBlock?)

    /** The search page's heading over the sentence. */
    fun title(why: SearchBlock): LocalizedText = when (why) {
        SearchBlock.ENCRYPTED -> text("e2e.search_hint")
        SearchBlock.ASKS, SearchBlock.ASKS_HERE, SearchBlock.UNKNOWN -> text("e2e.search_not_yet")
    }

    /** The sentence; [files]: the names of files are searched, not messages. */
    fun sentence(why: SearchBlock, files: Boolean = false): LocalizedText = when (why) {
        SearchBlock.ENCRYPTED -> text(if (files) "e2e.search_encrypted_files" else "e2e.search_encrypted")
        SearchBlock.ASKS -> text("e2e.search_asks")
        SearchBlock.ASKS_HERE -> text("e2e.search_asks_here")
        SearchBlock.UNKNOWN -> text("e2e.search_unknown")
    }

    /** The button under the sentence, a yes to [UnencryptedReason.ROOM_OFF]; null where nothing is asked, or the composer asks. */
    fun agree(why: SearchBlock): LocalizedText? = if (why == SearchBlock.ASKS_HERE) text("e2e.search_allow") else null

    /** What is left of the words [typed] under [why]: they wait only while it is not known yet whether the room is encrypted. */
    fun kept(typed: String, why: SearchBlock?): String = if (why == null || why == SearchBlock.UNKNOWN) typed else ""
}

object MessageSearchRules {
    /** The facade's longest search text (characters); the field takes no more. */
    const val MAX_TEXT = FindRules.MAX_TEXT

    /** The pause in typing after which the text is asked: the desktop's search panel's (`room/panel.rs`, `DEBOUNCE`). */
    const val PAUSE_MS = 350L

    /** Whether [text] (trimmed) is asked at all: not blank, within [MAX_TEXT]. */
    fun askable(text: String): Boolean = FindRules.askable(text.trim())

    /**
     * The failure of a page: the facade's refusals that a second try does not pass (an
     * encrypted room, a room the user may not read, a pattern the server could not run) without
     * Retry; a rate limit and the usual errors with it.
     */
    fun failure(e: FfiException): SearchFailure {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.ENCRYPTED -> SearchFailure(text("e2e.search_hint"), retry = false)
                Refusal.MAYBE_ENCRYPTED -> SearchFailure(ErrorText.room(info), retry = false)
                Refusal.NOT_ALLOWED -> SearchFailure(text("mobile.search.not_allowed"), retry = false)
                else -> SearchFailure(ErrorText.room(info), retry = true)
            }
            ErrorKind.InvalidArgument -> SearchFailure(text("mobile.search.invalid"), retry = false)
            is ErrorKind.RateLimited -> SearchFailure(ErrorText.rateLimited(kind.retryAfterMs), retry = true)
            else -> SearchFailure(ErrorText.room(info), retry = true)
        }
    }

    fun footer(s: PagedState<*>): SearchFooter = when {
        !s.fixed && !askable(s.asked) -> SearchFooter.HINT
        s.error != null -> if (s.loaded) SearchFooter.ERROR else SearchFooter.FAILED
        s.loading -> if (s.loaded) SearchFooter.MORE else SearchFooter.LOADING
        // A page whose messages were all left out may still be followed by others.
        s.loaded && s.hits.isEmpty() && s.nextOffset == null -> SearchFooter.NOTHING
        else -> SearchFooter.NONE
    }

    /**
     * Whether the list on screen has reached its end, so that the next page is asked: the first
     * page has answered and nothing is asked or failed, there is a next page, the layout
     * ([laidOut] items, [lastVisible] the last one on screen) is of the hits in [s] and the end
     * line (after the [before] items above the hits: a list whose field scrolls with it), and the
     * last hit or the end line is on screen. A first page that just landed in
     * front of a stale layout reaches nothing.
     */
    fun reached(s: PagedState<*>, lastVisible: Int?, laidOut: Int, before: Int = 0): Boolean {
        if (!s.loaded || s.loading || s.error != null || s.nextOffset == null) return false
        if (lastVisible == null || laidOut != before + s.hits.size + 1) return false
        return lastVisible >= laidOut - 2
    }

    /** [shown] then the hits of a further [page], each message once (offset paging repeats one when messages come or go). */
    fun append(shown: List<SearchHit>, page: List<SearchHit>): List<SearchHit> = (shown + page).distinctBy { it.messageId }

    /** The author as the row names them: the shown name, else the user name. */
    fun author(a: Author): String = a.name.ifEmpty { a.username.orEmpty() }

    /** The hit's text, none when it has none (a file alone, an encrypted message). */
    fun body(hit: SearchHit): String? = hit.text.takeIf { it.isNotBlank() }

    /** "N files" when the message carries files. */
    fun files(hit: SearchHit): LocalizedText? = if (hit.files > 0u) text("mobile.search.files", "count" to hit.files.toLong()) else null

    fun edited(hit: SearchHit): LocalizedText? = if (hit.edited) text("room_render.edited") else null

    /** "Replied in a thread" for a thread's reply (it opens in its thread). */
    fun inThread(hit: SearchHit): LocalizedText? = hit.threadId?.let { text("room_timeline.in_thread") }
}

/**
 * A paged list's state ([Pager]): what the field holds ([text]), the trimmed text the rows are of
 * ([asked]: an answer is only ever shown under its own text and [filter]), the rows of the pages
 * loaded so far ([hits]; [nextOffset] where the next page starts, null when the server has no
 * more), [loading] while a page is asked (or waits for the pause), [error] the last page's
 * failure (Retry takes a tap once [canRetry]). [loaded]: the first page of [asked] has answered.
 * [query] changes with each new text or filter (the list goes back to its top). [fixed]: a list
 * asked also without a text (a room's pinned messages, its files); a search asks nothing for a
 * blank text.
 */
data class PagedState<T>(
    val text: String = "",
    val asked: String = "",
    val hits: List<T> = emptyList(),
    val nextOffset: UInt? = null,
    val loaded: Boolean = false,
    val loading: Boolean = false,
    val error: SearchFailure? = null,
    val canRetry: Boolean = true,
    val query: Long = 0,
    val fixed: Boolean = false,
    val filter: Any? = null,
    /** The server's count of the rows of [asked] and [filter] (a room's members), from the latest page; null when the list has none. */
    val total: ULong? = null,
    /** Why no text is asked (the room's search and its files, [Pager.block]); null: it is. */
    val block: SearchBlock? = null,
) {
    // The search text and the rows' texts are never written out.
    override fun toString(): String =
        "PagedState(text=${text.length}, hits=${hits.size}, next=$nextOffset, loaded=$loaded, loading=$loading, error=${error != null}, query=$query, filter=$filter, total=$total)"
}

/** The room search's state, and the message lists' ([PagedState] of search hits). */
typealias MessageSearchState = PagedState<SearchHit>

/** The room's search and its message lists ([Pager] of search hits). */
typealias MessageSearch = Pager<SearchHit>

/** A page of a [Pager]'s list: its rows, where the next starts (null: no more), the server's count of all rows when it gives one. */
data class PageOf<T>(val rows: List<T>, val nextOffset: UInt?, val total: ULong? = null)

/** The search of one room's messages ([Pager] over `Room.search`, rows by message id). */
fun MessageSearch(
    key: OpenRoom,
    scope: CoroutineScope,
    pauseMs: Long,
    load: suspend (String, UInt) -> SearchPage,
    log: (String) -> Unit,
    start: String = "",
    front: Boolean = true,
): MessageSearch = Pager(key, scope, pauseMs, { text, _, offset -> load(text, offset).let { PageOf(it.hits, it.nextOffset) } }, { it.messageId }, log, start, front)

/**
 * One of a room's message lists ([kind]: pinned, starred, mentions; `Room.message_list`): asked
 * at once, without a text, paged and shown as the search's hits.
 */
fun MessageList(
    key: OpenRoom,
    scope: CoroutineScope,
    load: suspend (UInt) -> SearchPage,
    log: (String) -> Unit,
    front: Boolean = true,
): MessageSearch = Pager(
    key,
    scope,
    0,
    { _, _, offset -> load(offset).let { PageOf(it.hits, it.nextOffset) } },
    { it.messageId },
    log,
    front = front,
    fixed = true,
    failure = MessageListRules::failure,
)

object MessageListRules {
    /** As a search's, but a list the user may not see says so in its own words. */
    fun failure(e: FfiException): SearchFailure {
        val kind = ErrorText.info(e).kind
        if (kind is ErrorKind.Refused && kind.refusal == Refusal.NOT_ALLOWED) return SearchFailure(text("room_panel.err_not_allowed"), retry = false)
        return MessageSearchRules.failure(e)
    }
}

/**
 * A paged list of one room ([key]; the room's search, its message lists, its files, through
 * [load] with the text, the [PagedState.filter] and the offset): a new text (asked after
 * [pauseMs], or at once by [submit]) or filter ([filter]) cancels the running call's coroutine
 * and drops the rows shown; an answer for an older text or filter is ignored; no call for a blank
 * text unless the list is [fixed] (asked at once when it opens). A row a further page repeats
 * ([id]) is shown once. The next page is
 * asked at the page's `next_offset` when the list reaches its end, once per reach
 * ([reachedEnd]); a failure waits for Retry (after a rate limit's wait), never asks by itself.
 * Lives while its screen is on the navigation (a rotation and a hit shown in the room keep it);
 * [close] ends it. [start]: the text restored after a process death, asked after the pause, or,
 * restored behind its room ([front] false), only once the search comes to the front ([toFront]).
 * A search that starts with a text never takes the focus.
 */
class Pager<T>(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    private val load: suspend (String, Any?, UInt) -> PageOf<T>,
    private val id: (T) -> String,
    private val log: (String) -> Unit,
    start: String = "",
    front: Boolean = true,
    private val fixed: Boolean = false,
    private val failure: (FfiException) -> SearchFailure = MessageSearchRules::failure,
    filter: Any? = null,
) : PanelModel {
    private val lock = Any()
    private var query = 0L
    private var job: Job? = null
    private var waitJob: Job? = null
    private var asked: UInt? = null
    private var pausing = false
    private val focus = AtomicBoolean(start.isEmpty())
    /** A restored text not asked yet: the search is behind its room ([toFront]). */
    private var held = false
    private val stateFlow = MutableStateFlow(PagedState<T>(fixed = fixed, filter = filter))

    val state: StateFlow<PagedState<T>> = stateFlow.asStateFlow()

    /** Where the list was (first item, offset); the screen sets it and reads it back (a rotation, the return from a hit). */
    @Volatile
    var position: Pair<Int, Int> = 0 to 0

    /** The query whose first page the screen has shown from its top ([MessageSearchState.query]); a rotation does not move the list again. */
    @Volatile
    var topShown: Long = 0

    init {
        if (start.isNotEmpty() || fixed) {
            if (front) {
                if (start.isNotEmpty()) type(start) else synchronized(lock) { restart(pause = false) }
            } else {
                // The field shows it; nothing is asked while the list is not on screen.
                stateFlow.update { it.copy(text = TextLimits.cut(start, MessageSearchRules.MAX_TEXT)) }
                held = true
            }
        }
    }

    /** The list came to the front: a text restored behind its room is asked now (after the pause; a list without a text at once). */
    fun toFront() = synchronized(lock) {
        if (!held) return
        held = false
        restart(pause = stateFlow.value.text.isNotBlank())
    }

    /** Shows the rows of [filter] (the files' type): asked at once, the rows shown dropped. */
    fun filter(filter: Any?) = synchronized(lock) {
        if (stateFlow.value.filter == filter) return
        stateFlow.update { it.copy(filter = filter) }
        if (!held) restart(pause = false)
    }

    /**
     * Whether the field takes the focus (the keyboard comes up): once, when the search opens
     * empty; not after a rotation or a hit, nor for a text restored after a process death.
     */
    fun takeFocus(): Boolean = focus.getAndSet(false)

    /** The field holds [input] (cut to the facade's longest text: a longer one is never asked). */
    fun type(input: String) = synchronized(lock) {
        val typed = TextLimits.cut(input, MessageSearchRules.MAX_TEXT)
        val s = stateFlow.value
        // Under a block the field is gone: a key that was on its way.
        if (typed == s.text || s.block != null) return
        val again = typed.trim() != s.text.trim()
        stateFlow.value = s.copy(text = typed)
        if (again) restart(pause = true)
    }

    /** The user asked for the list again (a pull): its first page anew, the rows shown dropped; nothing for a list held behind its room. */
    fun refresh() = synchronized(lock) {
        if (!held) restart(pause = false)
    }

    /**
     * Whether texts may be asked ([why]: why not, in the field's place). Once they may not, a
     * running or waiting one is dropped with its rows, and a list asked also without a text is
     * asked so; the words are forgotten, or wait ([SearchBlockRules.kept]) and are asked when
     * they may be.
     */
    fun block(why: SearchBlock?) = synchronized(lock) {
        val s = stateFlow.value
        if (s.block == why) return
        stateFlow.update { it.copy(block = why, text = SearchBlockRules.kept(it.text, why)) }
        if (!held && s.asked != textToAsk()) restart(pause = false)
    }

    /** Under [lock]: the text the list is of now. */
    private fun textToAsk(): String = stateFlow.value.let { if (it.block == null) it.text.trim() else "" }

    /** The keyboard's search action: a text waiting for the pause is asked now. */
    fun submit() = synchronized(lock) {
        if (pausing) page(0u, pause = false)
    }

    /** The list's last hit came on screen: the next page, if there is one and it was not asked yet. */
    fun reachedEnd() = synchronized(lock) {
        val s = stateFlow.value
        val next = s.nextOffset ?: return
        if (!s.loaded || s.loading || s.error != null || asked == next) return
        page(next, pause = false)
    }

    /** Asks again the page that failed (a failure that offers Retry, once its wait is over). */
    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        val e = s.error ?: return
        if (!e.retry || !s.canRetry || s.loading) return
        page(if (s.loaded) s.nextOffset ?: return else 0u, pause = false)
    }

    override fun close() = synchronized(lock) {
        query++
        scope.cancel()
    }

    /** Under [lock]: a new text; its pages start over (none for a text that is not asked). */
    private fun restart(pause: Boolean) {
        held = false
        query++
        position = 0 to 0
        asked = null
        pausing = false
        job?.cancel()
        waitJob?.cancel()
        val text = textToAsk()
        stateFlow.update {
            it.copy(asked = text, hits = emptyList(), nextOffset = null, loaded = false, loading = false, error = null, canRetry = true, query = query, total = null)
        }
        if (fixed || MessageSearchRules.askable(text)) page(0u, pause && text.isNotEmpty())
    }

    /** Under [lock]: the page at [offset] of the text asked. */
    private fun page(offset: UInt, pause: Boolean) {
        val s = stateFlow.value
        val text = s.asked
        val filter = s.filter
        val mine = query
        job?.cancel()
        waitJob?.cancel()
        asked = offset
        pausing = pause
        stateFlow.value = s.copy(loading = true, error = null)
        job = scope.launch {
            if (pause) {
                delay(pauseMs)
                synchronized(lock) { if (mine == query) pausing = false }
            }
            val answer = try {
                Result.success(load(text, filter, offset))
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
                                hits = (if (offset == 0u) p.rows else it.hits + p.rows).distinctBy(id),
                                nextOffset = p.nextOffset,
                                loaded = true,
                                loading = false,
                                total = p.total ?: it.total,
                            )
                        }
                    },
                    onFailure = { e ->
                        // Only the class: never the text.
                        log("room list page failed: ${e.javaClass.simpleName}")
                        val failure = failure(e as FfiException)
                        val wait = (ErrorText.info(e).kind as? ErrorKind.RateLimited)?.retryAfterMs
                        // The page may be asked again (Retry).
                        asked = null
                        stateFlow.update { it.copy(loading = false, error = failure, canRetry = wait == null) }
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
