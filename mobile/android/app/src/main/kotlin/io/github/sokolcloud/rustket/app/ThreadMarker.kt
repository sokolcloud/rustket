package io.github.sokolcloud.rustket.app

/**
 * The app's own rule for marking a thread read, until the facade has one (`docs/mobile.md`,
 * Rooms: "A thread is not marked read by the facade yet"); delete it whole then.
 *
 * A thread is marked (`mark_read` on its handle) when all of [Conditions] hold, once per newest
 * row and listing: again only when a newer row is the newest and laid out, or the thread left
 * the room's unread threads and came back. A failed call is retried by the next trigger, not
 * before [retryMs] after the failure.
 */
class ThreadMarker(private val retryMs: Long = RETRY_MS) {
    /** What [due] is judged on. */
    data class Conditions(
        /** The thread screen is on screen (resumed, on top, uncovered) and its handle open. */
        val onScreen: Boolean,
        val firstPageLoaded: Boolean,
        /** A jump to a reply (or the bottom) is under way. */
        val jumping: Boolean,
        /** `header.unread_threads` contains the thread's id. */
        val listed: Boolean,
        /** The snapshot's newest row (the last reply, else the parent); null when there is none. */
        val newest: String?,
        /** [newest] is laid out on screen. */
        val newestLaidOut: Boolean,
    )

    private var listing = 0
    private var wasListed = false
    private var done: Pair<String, Int>? = null
    private var asking: Pair<String, Int>? = null
    private var failedAtMs: Long? = null

    /** Whether to call `mark_read` now; when true, the call's end goes to [answered]. */
    fun due(c: Conditions, nowMs: Long): Boolean {
        if (c.listed && !wasListed) listing++
        wasListed = c.listed
        val newest = c.newest ?: return false
        if (!c.onScreen || !c.firstPageLoaded || c.jumping || !c.listed || !c.newestLaidOut) return false
        val key = newest to listing
        if (key == done || asking != null) return false
        failedAtMs?.let { if (nowMs - it < retryMs) return false }
        asking = key
        return true
    }

    /** The call [due] asked for ended ([ok]: the server marked it). */
    fun answered(ok: Boolean, nowMs: Long) {
        val key = asking ?: return
        asking = null
        if (ok) {
            done = key
            failedAtMs = null
        } else {
            failedAtMs = nowMs
        }
    }

    companion object {
        const val RETRY_MS = 5_000L
    }
}
