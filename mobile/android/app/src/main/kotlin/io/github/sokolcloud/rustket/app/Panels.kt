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

object PanelRules {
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
    fun top(nav: NavState): PanelKey? = nav.panels?.let { PanelKey(it.room, it.top, it.about(it.top)) }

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
