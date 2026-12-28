package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/**
 * A screen over a room ([OpenPanels]): its room and kind, and the message it is [about] (a new
 * discussion's); the key of its model ([AppCore.panels]).
 */
data class PanelKey(val room: OpenRoom, val kind: PanelKind, val about: String? = null)

/** The model of a screen over a room ([AppCore.panels]): ended when its screen leaves the navigation. */
interface PanelModel {
    fun close()
}

/** What a person has in a form over a room ([FormModel]), for the next form of the same key and the saved state. */
sealed interface FormWords {
    /** Its characters. */
    val length: Int
}

/** A form over a room whose words are not lost: leaving it asks, and what cannot ask leaves them to [KeptForms]. */
interface FormModel : PanelModel {
    /** The person's words that nothing has yet; null when there are none, or they were thrown away. */
    fun unsaved(): FormWords?

    /** The person leaves the form: true when it stays (it asks, or a save runs). */
    fun holdLeave(): Boolean

    /** The answer to that question: true when the form is to close now, its words thrown away. */
    fun answerDiscard(discard: Boolean): Boolean

    /** Its words go with the account that signs out. */
    fun dropWords()
}

/**
 * The words of forms that closed without a question ([AppCore.panels]: a notification's tap, a link, a
 * share), by their key, until the next form with it takes them: in memory, at most [MAX].
 */
class KeptForms {
    private val kept = LinkedHashMap<PanelKey, FormWords>()

    @Synchronized
    fun put(key: PanelKey, words: FormWords) {
        kept -= key
        kept[key] = words
        while (kept.size > MAX) kept -= kept.keys.first()
    }

    @Synchronized
    fun take(key: PanelKey): FormWords? = kept.remove(key)

    /** [words] of [key] are wanted no more; what another form left since stays. */
    @Synchronized
    fun forget(key: PanelKey, words: FormWords?) {
        if (kept[key] == words) kept -= key
    }

    @Synchronized
    fun drop(serverId: String) {
        kept.keys.removeAll { it.room.serverId == serverId }
    }

    @Synchronized
    fun holds(serverId: String): Boolean = kept.keys.any { it.room.serverId == serverId }

    companion object {
        const val MAX = 10

        /**
         * What of [forms], the ones over the rooms under the one on screen, the newest first, the saved
         * state carries: the first, and the others while all fit into [DraftRules.MAX_SAVED] together.
         */
        fun fitting(forms: List<Pair<OpenRoom, FormWords>>): Map<OpenRoom, FormWords> {
            var left = DraftRules.MAX_SAVED
            return forms.filterIndexed { i, (_, words) -> (i == 0 || words.length <= left).also { if (it) left -= words.length } }.toMap()
        }
    }
}

object PanelRules {
    /** The screens whose model is a [FormModel]. */
    val FORMS = setOf(PanelKind.START_DISCUSSION, PanelKind.EDIT)

    /** The rooms whose search is on the navigation: over the room on screen, or over one under it. */
    fun searchRooms(nav: NavState): Set<OpenRoom> = buildSet {
        nav.search?.let { add(it.room) }
        nav.below.forEach { layer -> layer.search?.let { add(it.room) } }
    }

    /**
     * The screen over a room that is on display ([ScreenRules.decide]'s `Screen.Panel`): the top
     * of the room's panels in front, nothing over them; null when none is.
     */
    fun frontKey(nav: NavState): PanelKey? {
        val room = nav.room ?: return null
        val panels = nav.panels?.takeIf { it.front && it.room == room } ?: return null
        if (nav.thread != null || nav.threadList != null || nav.search?.front == true || nav.media != null || nav.text != null || nav.pick != null || nav.accountScreen != null) return null
        return PanelKey(room, panels.top, panels.about(panels.top))
    }

    /** The last screen over the room on screen, in front or behind it; null when it has none. */
    fun top(nav: NavState): PanelKey? = nav.panels?.let(::top)

    fun top(panels: OpenPanels): PanelKey = PanelKey(panels.room, panels.top, panels.about(panels.top))

    /** The screens over rooms on the navigation: over the room on screen, or over one under it. */
    fun liveKeys(nav: NavState): Set<PanelKey> = buildSet {
        fun add(p: OpenPanels?) = p?.kinds?.forEach { add(PanelKey(p.room, it, p.about(it))) }
        add(nav.panels)
        nav.below.forEach { add(it.panels) }
    }
}

/**
 * The room list's sheet of room [key]'s actions ([AppCore.openRoomSheet]): [name] as the row
 * shows it, [model] the room's details read on [handle], a handle opened for the sheet alone and
 * detached when it closes.
 */
class RoomSheet(
    val key: OpenRoom,
    val name: String,
    val model: RoomDetailsModel,
    private val handle: SheetHandle,
) {
    private val closed = java.util.concurrent.atomic.AtomicBoolean(false)

    /** Retry of a failed read: the handle is opened again when it could not be opened, then the details are read. */
    fun retry() {
        handle.retry()
        model.reload()
    }

    fun close() {
        if (!closed.compareAndSet(false, true)) return
        model.close()
        handle.close()
    }

    // The room's name is never written out.
    override fun toString(): String = "RoomSheet($key)"
}

/**
 * The handle of a room list's sheet ([RoomSheet]), opened by [open] in [scope]: asked when the
 * sheet opens, and again by [retry] after an open that failed. [close] detaches it, when it comes
 * if it is still being opened, and once the last action on it ([use]) has ended if one runs.
 */
class SheetHandle(
    private val scope: CoroutineScope,
    private val open: suspend () -> RoomHandle,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var current: CompletableDeferred<RoomHandle>? = null
    private var closed = false
    private var users = 0

    /** The handle (the open's failure when it could not be opened). */
    suspend fun get(): RoomHandle = opened(again = false).await()

    /** [block] on the handle; a close meanwhile detaches it only after [block] has ended. */
    suspend fun <T> use(block: suspend (RoomHandle) -> T): T {
        synchronized(lock) { users++ }
        try {
            return block(get())
        } finally {
            val last = synchronized(lock) { --users == 0 && closed }
            if (last) detach()
        }
    }

    /** Starts the open (the sheet opens), unless one is under way or done. */
    fun start() {
        opened(again = false)
    }

    /** Opens it again when the last open failed (Retry). */
    fun retry() {
        opened(again = true)
    }

    private fun opened(again: Boolean): Deferred<RoomHandle> = synchronized(lock) {
        // A failed open (completed exceptionally) is asked again only by Retry.
        current?.takeUnless { again && it.isCancelled }?.let { return it }
        val d = CompletableDeferred<RoomHandle>()
        current = d
        if (closed) {
            d.cancel()
            return d
        }
        scope.launch {
            try {
                d.complete(open())
            } catch (e: CancellationException) {
                d.cancel()
                throw e
            } catch (e: FfiException) {
                log("room sheet open failed: ${e.javaClass.simpleName}")
                d.completeExceptionally(e)
            }
        }
        d
    }

    fun close() {
        val idle = synchronized(lock) {
            closed = true
            users == 0
        }
        if (idle) detach()
        scope.cancel()
    }

    /** Detaches the handle, when it comes if it is still being opened (nobody else takes it). */
    @OptIn(ExperimentalCoroutinesApi::class)
    private fun detach() {
        val d = synchronized(lock) { current } ?: return
        d.invokeOnCompletion { e -> if (e == null) d.getCompleted().detach() }
    }
}
