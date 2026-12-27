package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Participant
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadList
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.ThreadListRow
import io.github.sokolcloud.rustket.ffi.ThreadListSnapshot
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What a thread list shows: its pill and the search field's text (as typed, not trimmed). */
data class ThreadQuery(val filter: ThreadFilter = ThreadFilter.ALL, val text: String = "") {
    /** Whether [other] asks the facade for the same list (it trims the text). */
    fun sameList(other: ThreadQuery): Boolean = filter == other.filter && text.trim() == other.text.trim()
}

/** The calls the app makes on an open thread list: the facade's `ThreadList` ([FfiThreadListHandle]), a fake in tests. */
interface ThreadListHandle {
    suspend fun loadMore(): Boolean

    suspend fun followThread(tmid: String, follow: Boolean)

    /** Ends the list: no callback starts afterwards; releases the object. */
    fun detach()
}

class FfiThreadListHandle(private val list: ThreadList) : ThreadListHandle {
    override suspend fun loadMore(): Boolean = list.loadMore()

    override suspend fun followThread(tmid: String, follow: Boolean) = list.followThread(tmid, follow)

    override fun detach() {
        list.detach()
        list.close()
    }
}

/** Opens a thread list of the open room (`Room.thread_list`). */
fun interface ThreadListOpener {
    suspend fun open(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle
}

/** What the thread list screen draws: one value, so that no frame mixes two lists. */
data class ThreadListState(
    /** The pill and the field: what the user chose (the text may still wait for its pause). */
    val query: ThreadQuery,
    /** The query of the list shown ([list]). */
    val listed: ThreadQuery,
    /** The latest snapshot of the list of [listed]; null until its first one came. */
    val list: ThreadListSnapshot? = null,
    /** The list could not be opened (a refusal, a failure): its sentence, with "Retry". */
    val failed: LocalizedText? = null,
    /** A `load_more` of this list has not answered yet. */
    val paging: Boolean = false,
    /** Why no text is asked ([ThreadListSession.block]), said in the field's place; null: it is. */
    val block: SearchBlock? = null,
    /** Grows with every new list (a pill, a search, a retried open): the screen starts at its top. */
    val generation: Long = 0,
)

/** Where a thread list's screen was ([ThreadListSession.keepScroll]). */
data class ListScroll(val generation: Long, val index: Int, val offset: Int)

/**
 * What the thread list screen shows after its rows: [FAILED] alone (the list could not be
 * opened: its sentence and "Retry"), a progress row ([LOADING]), a failed page with "Retry"
 * ([ERROR]), "No threads" ([EMPTY]), or nothing.
 */
enum class ListFooter { NONE, LOADING, ERROR, EMPTY, FAILED }

/** The followers part of a row: up to two faces, then "+N" or the count. */
data class Followers(val faces: List<Participant>, val more: String?, val count: LocalizedText?)

object ThreadListRules {
    /** The pause in typing after which a search is a new list. */
    const val PAUSE_MS = 350L

    /** The longest search text the facade takes (longer: `InvalidArgument`); the field stops there. */
    const val MAX_TEXT = 1_000

    /** Faces shown in a row (the desktop's list shows two). */
    const val FACES = 2

    /**
     * The room's Threads button for [header]: null while threads are off (or no header yet);
     * its badge or dot as the room list draws an indicator.
     */
    fun button(header: RoomHeader?): ThreadsButton? {
        if (header == null || !header.threads) return null
        val i = header.threadsUnread
        val badge = i?.takeIf { it.count > 0u }?.let { Badge(it.count, RowRules.tone(it.variant)) }
        val dot = if (badge == null && i?.dot == true) RowRules.tone(i.variant) else null
        val unread = badge != null || dot != null || header.unreadThreads.isNotEmpty()
        return ThreadsButton(badge, dot, unread)
    }

    /** The list a tap on the button opens: the unread threads while the header shows some, else all. */
    fun startQuery(button: ThreadsButton): ThreadQuery = ThreadQuery(if (button.unread) ThreadFilter.UNREAD else ThreadFilter.ALL)

    fun footer(state: ThreadListState): ListFooter {
        if (state.failed != null) return ListFooter.FAILED
        val list = state.list ?: return ListFooter.LOADING
        return when {
            list.loading || state.paging -> ListFooter.LOADING
            list.error != null -> ListFooter.ERROR
            list.rows.isEmpty() -> ListFooter.EMPTY
            else -> ListFooter.NONE
        }
    }

    /** How the list of a pill and a text ended, for a screen reader; null while it loads and for a failure, whose own line is live. */
    fun outcome(state: ThreadListState): LocalizedText? {
        val list = state.list ?: return null
        if (footer(state) != ListFooter.NONE && footer(state) != ListFooter.EMPTY) return null
        return SpokenRules.outcome(maxOf(list.total.toLong(), list.rows.size.toLong()), list.rows.size, list.hasMore, text("room_panel.no_threads"))
    }

    /**
     * Whether the screen draws its list (the rows, then the footer): only while the list shown
     * has rows. Until then (loading, "No threads", a failed open) the footer alone takes the
     * list's place, so that the list is first laid out with its rows and starts at its first
     * row, not where the lone footer was.
     */
    fun showsRows(state: ThreadListState): Boolean = state.failed == null && !state.list?.rows.isNullOrEmpty()

    /**
     * Whether the end of the list is in view: [last], the index of the last item laid out, is
     * the last of [total]. A list not laid out yet (no item) is not at its end.
     */
    fun endInView(last: Int?, total: Int): Boolean = last != null && total > 0 && last >= total - 1

    /**
     * Whether the screen asks for the next page now: the end of the list is in view ([atEnd]),
     * the facade has more, no page is loading or being asked for, and the last one did not fail
     * (that waits for "Retry").
     */
    fun wantsMore(state: ThreadListState, atEnd: Boolean): Boolean {
        val list = state.list ?: return false
        return atEnd && list.hasMore && !list.loading && list.error == null && !state.paging && state.failed == null
    }

    /** "Couldn't load threads" (a failed page; why goes under it). */
    fun failed(): LocalizedText = text("mobile.thread_list.failed")

    fun filterLabel(filter: ThreadFilter): LocalizedText = text(
        when (filter) {
            ThreadFilter.ALL -> "room_panel.all"
            ThreadFilter.FOLLOWING -> "room_panel.following"
            ThreadFilter.UNREAD -> "room_panel.unread"
        },
    )

    fun replies(count: ULong): LocalizedText = text("room_panel.replies", "count" to count.toString())

    /** "last %{time}" ([time]: as the thread summary formats it, [ThreadRules.lastReplyTime]). */
    fun lastReply(time: String): LocalizedText = text("room_panel.last_reply", "time" to time)

    fun followerCount(count: ULong): LocalizedText = text("room_panel.followers", "count" to count.toLong())

    /**
     * The followers of [row]: its first faces, "+N" for the others when there are faces, the
     * count in words when there are none; the count is also what a screen reader says.
     */
    fun followers(row: ThreadListRow): Followers {
        val faces = row.followers.take(FACES)
        val total = maxOf(row.followerCount, faces.size.toULong())
        val more = if (faces.isNotEmpty() && total > faces.size.toULong()) "+${total - faces.size.toULong()}" else null
        return Followers(faces, more, if (total > 0u) followerCount(total) else null)
    }

    /** The bell of [row] ([busy]: the threads whose follow call has not answered). */
    fun bell(row: ThreadListRow, busy: Set<String>): Bell = Bell(row.following, row.id in busy)

    fun closedText(reason: RoomClosedReason): LocalizedText = when (reason) {
        RoomClosedReason.GONE -> text("mobile.room.closed_gone")
        RoomClosedReason.SIGNED_OUT -> text("mobile.room.closed_signed_out")
        RoomClosedReason.THREAD_GONE -> ThreadRules.gone()
    }
}

/** The room's Threads button: the room list's [badge] or [dot]; [unread]: the header shows unread threads. */
data class ThreadsButton(val badge: Badge?, val dot: BadgeTone?, val unread: Boolean)

/**
 * The thread list of one room screen: one facade list at a time, from [start] until [close]
 * (one session per list screen, across rotations and a thread opened over it: it lives in
 * [AppCore]). A new pill, a search once typing pauses ([pauseMs]) or a retried open is a new
 * list: the old one is detached at once and its later callbacks and answers are dropped (each
 * list has its own observer and [ThreadListState.generation]). [room] waits until the room's
 * handle can be asked (cancellable); the facade's open itself runs to its end, and a list it
 * brings for a query already left is detached at once. Calls from the main thread return at
 * once; the facade's calls run on [scope], ended by [close].
 */
class ThreadListSession(
    val key: OpenThreadList,
    private val scope: CoroutineScope,
    private val room: suspend () -> ThreadListOpener,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    start: ThreadQuery = ThreadQuery(),
    private val pauseMs: Long = ThreadListRules.PAUSE_MS,
) {
    private val lock = Any()
    private var closed = false
    private var handle: ThreadListHandle? = null
    private var typing: Job? = null
    @Volatile private var scrollMemory = ListScroll(0, 0, 0)
    private val q = start.copy(text = start.text.take(ThreadListRules.MAX_TEXT))
    private val stateFlow = MutableStateFlow(ThreadListState(query = q, listed = q))
    private val closedFlow = MutableStateFlow<LocalizedText?>(null)
    private val followingFlow = MutableStateFlow<Set<String>>(emptySet())

    val state: StateFlow<ThreadListState> = stateFlow.asStateFlow()

    /** Why the facade ended the list, or it could not be opened for good: the screen leaves. */
    val closedWhy: StateFlow<LocalizedText?> = closedFlow.asStateFlow()

    /** Rows whose follow or unfollow has not answered (their bell is off). */
    val following: StateFlow<Set<String>> = followingFlow.asStateFlow()

    /** Whether the list shown has its handle: its open answered and was taken (for tests). */
    internal val attached: Boolean get() = synchronized(lock) { handle != null }

    /** Opens the first list. */
    fun start() {
        synchronized(lock) { openList(stateFlow.value.query) }
    }

    /** A pill: a new list at once (with the text typed so far); the same pill again changes nothing. */
    fun setFilter(filter: ThreadFilter) {
        val old = synchronized(lock) {
            if (closed) return
            val now = stateFlow.value
            val next = now.query.copy(filter = filter)
            if (next == now.query && asked(next).sameList(now.listed) && typing == null) return
            typing?.cancel()
            typing = null
            openList(next)
        }
        old?.detach()
    }

    /** The search field holds [typed]; a new list once typing pauses (none when it asks for the list shown). */
    fun type(typed: String): Unit = synchronized(lock) {
        // Under a block the field is gone: a key that was on its way.
        if (closed || stateFlow.value.block != null) return
        val textNow = typed.take(ThreadListRules.MAX_TEXT)
        stateFlow.update { it.copy(query = it.query.copy(text = textNow)) }
        typing?.cancel()
        typing = scope.launch {
            delay(pauseMs)
            val old = synchronized(lock) {
                // A newer keystroke, a pill or the end replaced this one meanwhile.
                if (typing != coroutineContext[Job] || closed) return@launch
                typing = null
                val now = stateFlow.value
                if (now.query.sameList(now.listed) && now.failed == null) {
                    // The facade's observer writes the same flow without the lock: never a stale copy.
                    stateFlow.update { it.copy(listed = it.query) }
                    return@launch
                }
                openList(now.query)
            }
            old?.detach()
        }
    }

    /**
     * Whether a text may be asked ([why]: why not). Once it may not, the list of one gives way to
     * the list without it; the words are forgotten, or wait ([SearchBlockRules.kept]).
     */
    fun block(why: SearchBlock?) {
        val old = synchronized(lock) {
            val was = stateFlow.value
            if (closed || was.block == why) return
            stateFlow.update { it.copy(block = why, query = it.query.copy(text = SearchBlockRules.kept(it.query.text, why))) }
            typing?.cancel()
            typing = null
            val query = stateFlow.value.query
            if (asked(query).sameList(was.listed)) return
            openList(query)
        }
        old?.detach()
    }

    /** What the list of [query] asks: no text under a block. */
    private fun asked(query: ThreadQuery): ThreadQuery = if (stateFlow.value.block == null) query else query.copy(text = "")

    /** "Retry" under a failed open: the same query again. */
    fun retryOpen() {
        val old = synchronized(lock) {
            if (closed || stateFlow.value.failed == null) return
            openList(stateFlow.value.query)
        }
        old?.detach()
    }

    /**
     * Under [lock]: a new list for [query]; returns the old handle, which the caller detaches
     * outside the lock (no facade call waits under it).
     */
    private fun openList(query: ThreadQuery): ThreadListHandle? {
        val old = handle
        handle = null
        val generation = stateFlow.value.generation + 1
        val listed = asked(query)
        stateFlow.value = stateFlow.value.copy(query = query, listed = listed, list = null, failed = null, paging = false, generation = generation)
        scope.launch { openHandle(listed, generation) }
        return old
    }

    private suspend fun openHandle(query: ThreadQuery, generation: Long) {
        val opener = try {
            room()
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            failed(generation, e)
            return
        }
        // Run to its end: a list it brings is either taken or detached, never left open.
        withContext(NonCancellable) {
            val h = try {
                opener.open(query.filter, query.text.trim(), Observer(generation))
            } catch (e: FfiException) {
                failed(generation, e)
                null
            }
            if (h != null && !adopt(h, generation)) h.detach()
        }
    }

    private fun adopt(h: ThreadListHandle, generation: Long): Boolean = synchronized(lock) {
        if (closed || stateFlow.value.generation != generation) return false
        handle = h
        true
    }

    private fun failed(generation: Long, e: FfiException) {
        log("thread list open failed: ${e.javaClass.simpleName}")
        synchronized(lock) {
            if (closed || stateFlow.value.generation != generation) return
            when (ErrorText.info(e).kind) {
                // The room is no longer open here: the screen leaves (the room's own end says why).
                ErrorKind.UnknownRoom -> closedFlow.value = text("mobile.room.closed_gone")
                ErrorKind.NotSignedIn -> closedFlow.value = text("mobile.room.closed_signed_out")
                else -> stateFlow.update { it.copy(failed = ErrorText.room(e)) }
            }
        }
    }

    /** The next page ("Retry" under a failed page too); one call at a time. */
    fun loadMore() {
        val (h, generation) = synchronized(lock) {
            val now = stateFlow.value
            if (closed || now.paging) return
            val h = handle ?: return
            stateFlow.update { it.copy(paging = true) }
            h to now.generation
        }
        scope.launch {
            try {
                h.loadMore()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // A failed page is the list's `error`, shown with "Retry".
                log("thread list page failed: ${e.javaClass.simpleName}")
            } finally {
                stateFlow.update { if (it.generation == generation) it.copy(paging = false) else it }
            }
        }
    }

    /**
     * The bell of row [tmid]: follows ([on]) or unfollows it through the list shown, no change
     * before the snapshot shows it, one call per thread at a time ([following]); a failure says
     * "Couldn't change thread following" while that list is still the one shown.
     */
    fun follow(tmid: String, on: Boolean) {
        val (h, generation) = synchronized(lock) {
            if (closed) return
            (handle ?: return) to stateFlow.value.generation
        }
        var taken = false
        followingFlow.update { if (tmid in it) it else it.plus(tmid).also { taken = true } }
        if (!taken) return
        scope.launch {
            try {
                h.followThread(tmid, on)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("follow failed: ${e.javaClass.simpleName}")
                val current = synchronized(lock) { !closed && stateFlow.value.generation == generation }
                if (e is FfiException && current) post(ThreadRules.followFailed())
            } finally {
                followingFlow.update { it - tmid }
            }
        }
    }

    /** Where the screen of list [generation] was, to come back to (a thread over it, a rotation). */
    fun keepScroll(generation: Long, index: Int, offset: Int) {
        scrollMemory = ListScroll(generation, index, offset)
    }

    /** Where the screen of list [generation] starts: where it was, or the top of a new list. */
    fun scrollFor(generation: Long): ListScroll = scrollMemory.takeIf { it.generation == generation } ?: ListScroll(generation, 0, 0)

    /** Ends the list (once) and the session's work. */
    fun close() {
        val h = synchronized(lock) {
            if (closed) return
            closed = true
            typing?.cancel()
            typing = null
            handle.also { handle = null }
        }
        h?.detach()
        scope.cancel()
    }

    /** The observer of list [generation]: what a list already left sends is dropped. */
    private inner class Observer(private val generation: Long) : ThreadListObserver {
        override fun onThreads(list: ThreadListSnapshot) {
            stateFlow.update { if (it.generation == generation) it.copy(list = list) else it }
        }

        override fun onClosed(reason: RoomClosedReason) {
            if (stateFlow.value.generation == generation) closedFlow.compareAndSet(null, ThreadListRules.closedText(reason))
        }
    }
}
