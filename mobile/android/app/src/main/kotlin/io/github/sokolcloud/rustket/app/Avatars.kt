package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit

/** Why a download or decode failed: how long until it may be tried again. */
enum class AvatarFailure {
    /** The network, a timeout, the server: may pass. */
    TRANSIENT,

    /** The file cannot be shown (not an image this app decodes, too large, refused). */
    LASTING,

    /** The account cannot load assets (signed out, removed): never retried by itself. */
    FINAL,
}

/**
 * The avatars of the room list: downloaded through the account ([fetch], which is
 * `Account.fetch_asset`), decoded at the size they are shown ([decode], off the main thread),
 * and kept in a memory cache bounded by [maxBytes]. One download per image however many rows
 * wait for it; a download nobody waits for any more is cancelled; a failure is tried again only
 * after a pause that grows ([retryDelayMs]), never on every request.
 *
 * Images belong to their account ([Key.serverId]): two accounts on one server, or two servers
 * with the same path, never share one. [dropAccount] forgets an account's images and cancels its
 * downloads (sign-out, removal); [invalidate] forgets the images an `AvatarChanged` notice names.
 * Nothing here logs a URL or a name.
 */
class AvatarLoader<T : Any>(
    private val scope: CoroutineScope,
    private val fetch: suspend (serverId: String, url: String) -> ByteArray,
    private val decode: (bytes: ByteArray, sizePx: Int) -> T?,
    private val sizeOf: (T) -> Int,
    private val classify: (Throwable) -> AvatarFailure,
    private val maxBytes: Long,
    private val clock: () -> Long,
    private val retryDelayMs: (failure: AvatarFailure, attempt: Int) -> Long = ::defaultRetryDelay,
    maxParallel: Int = 4,
) {
    data class Key(val serverId: String, val url: String, val sizePx: Int)

    sealed interface Result<out T> {
        data class Loaded<T>(val image: T) : Result<T>

        /** [retryAtMs] (on [clock]) when it may be tried again; null: not by itself. */
        data class Failed(val retryAtMs: Long?) : Result<Nothing>
    }

    private class Flight<T>(val deferred: Deferred<T?>, var waiters: Int)

    private class Failure(val attempts: Int, val retryAtMs: Long?, val kind: AvatarFailure)

    private val lock = Any()
    private val cache = LinkedHashMap<Key, T>(64, 0.75f, true)
    private var cachedBytes = 0L
    private val failures = HashMap<Key, Failure>()
    private val flights = HashMap<Key, Flight<T>>()
    private val epochs = HashMap<String, Long>()
    private val permits = Semaphore(maxParallel)
    private val changesFlow = MutableStateFlow(0L)

    /** Grows whenever images were forgotten: views that show one ask again. */
    val changes: StateFlow<Long> = changesFlow.asStateFlow()

    private val started = AtomicInteger()

    /** Downloads started (tests). */
    val downloads: Int get() = started.get()

    /** The cached image, without loading. */
    fun cached(key: Key): T? = synchronized(lock) { cache[key] }

    /** Bytes held by the cache (tests). */
    val bytes: Long get() = synchronized(lock) { cachedBytes }

    /**
     * The image of [key]: from the cache, or after the one download of it (joined when one
     * runs). Cancelling the caller stops waiting; the download stops once nobody waits.
     */
    suspend fun load(key: Key): Result<T> {
        val flight: Flight<T>
        val epoch: Long
        synchronized(lock) {
            cache[key]?.let { return Result.Loaded(it) }
            failures[key]?.let { f ->
                val at = f.retryAtMs
                if (at == null || clock() < at) return Result.Failed(at)
            }
            epoch = epochs[key.serverId] ?: 0L
            flight = flights.getOrPut(key) { Flight(start(key, epoch), 0) }
            flight.waiters++
        }
        try {
            val image = try {
                flight.deferred.await()
            } catch (e: CancellationException) {
                // The download was dropped (sign-out, a changed avatar); [changes] tells.
                if (currentCoroutineContext().isActive) return Result.Failed(null) else throw e
            }
            if (image != null) return Result.Loaded(image)
            return synchronized(lock) { Result.Failed(failures[key]?.retryAtMs) }
        } finally {
            synchronized(lock) {
                flight.waiters--
                if (flight.waiters == 0 && flights[key] === flight) {
                    flights.remove(key)
                    if (!flight.deferred.isCompleted) flight.deferred.cancel()
                }
            }
        }
    }

    private fun start(key: Key, epoch: Long): Deferred<T?> = scope.async {
        val self = currentCoroutineContext()[Job]
        permits.withPermit {
            started.incrementAndGet()
            val failure = try {
                val image = decode(fetch(key.serverId, key.url), key.sizePx)
                if (image != null) {
                    store(key, epoch, self, image)
                    return@withPermit image
                }
                AvatarFailure.LASTING
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                classify(e)
            }
            fail(key, epoch, self, failure)
            null
        }
    }

    /**
     * Whether the download [self] of [key] may still record its outcome: not when its account
     * signed out or was removed meanwhile ([epoch]), nor when it was dropped ([invalidate] after
     * an `AvatarChanged` notice, [dropAccount]): a download past its last cancellation point
     * must not put the old picture back. Called under [lock].
     */
    private fun current(key: Key, epoch: Long, self: Job?): Boolean =
        (epochs[key.serverId] ?: 0L) == epoch && flights[key]?.deferred === self

    private fun store(key: Key, epoch: Long, self: Job?, image: T) = synchronized(lock) {
        if (!current(key, epoch, self)) return@synchronized
        failures.remove(key)
        cache.put(key, image)?.let { cachedBytes -= sizeOf(it) }
        cachedBytes += sizeOf(image)
        val it = cache.entries.iterator()
        while (cachedBytes > maxBytes && it.hasNext()) {
            val eldest = it.next()
            if (eldest.key == key) continue
            cachedBytes -= sizeOf(eldest.value)
            it.remove()
        }
    }

    private fun fail(key: Key, epoch: Long, self: Job?, failure: AvatarFailure) = synchronized(lock) {
        if (!current(key, epoch, self)) return@synchronized
        val attempts = (failures[key]?.attempts ?: 0) + 1
        val retryAt = if (failure == AvatarFailure.FINAL) null else clock() + retryDelayMs(failure, attempts)
        failures[key] = Failure(attempts, retryAt, failure)
    }

    /**
     * Account [serverId] signed in or came back online: the failures that may have passed with
     * that (the network, signed out) are forgotten, so the views showing them ask again now
     * instead of after their pause. An image that cannot be shown keeps its pause.
     */
    fun retry(serverId: String) {
        val forgot = synchronized(lock) {
            failures.entries.removeAll { (key, f) -> key.serverId == serverId && f.kind != AvatarFailure.LASTING }
        }
        if (forgot) changesFlow.update { it + 1 }
    }

    /** Forgets everything of account [serverId] and cancels its downloads. */
    fun dropAccount(serverId: String) {
        val cancelled = synchronized(lock) {
            epochs[serverId] = (epochs[serverId] ?: 0L) + 1
            removeWhere { it.serverId == serverId }
        }
        cancelled.forEach { it.cancel() }
        changesFlow.update { it + 1 }
    }

    /**
     * Forgets the images of account [serverId] that an `AvatarChanged` notice names: a user's
     * avatar by name or id, a room's by id (their failures too, so they are asked again).
     */
    fun invalidate(serverId: String, username: String?, userId: String?, rid: String?) {
        val cancelled = synchronized(lock) {
            removeWhere { it.serverId == serverId && AvatarUrls.names(it.url, username, userId, rid) }
        }
        cancelled.forEach { it.cancel() }
        changesFlow.update { it + 1 }
    }

    /** Removes matching entries; returns the downloads to cancel (outside the lock). */
    private fun removeWhere(match: (Key) -> Boolean): List<Deferred<T?>> {
        val it = cache.entries.iterator()
        while (it.hasNext()) {
            val e = it.next()
            if (match(e.key)) {
                cachedBytes -= sizeOf(e.value)
                it.remove()
            }
        }
        failures.keys.removeAll { match(it) }
        val gone = flights.filterKeys(match)
        gone.keys.forEach { flights.remove(it) }
        return gone.values.map { it.deferred }
    }

    companion object {
        /** 15 s, doubling, at most 10 min for what may pass; an hour for what will not. */
        fun defaultRetryDelay(failure: AvatarFailure, attempt: Int): Long = when (failure) {
            AvatarFailure.TRANSIENT -> (15_000L shl (attempt - 1).coerceIn(0, 6)).coerceAtMost(600_000L)
            AvatarFailure.LASTING -> 3_600_000L
            AvatarFailure.FINAL -> Long.MAX_VALUE
        }
    }
}

/** Which avatar an avatar URL of the facade is (`/avatar/<username>`, `/avatar/uid/<id>`, `/avatar/room/<rid>`). */
object AvatarUrls {
    /** Whether [url] is the avatar of the user [username] or [userId], or of the room [rid]. */
    fun names(url: String, username: String?, userId: String?, rid: String?): Boolean {
        val path = try {
            java.net.URI(url).rawPath
        } catch (_: java.net.URISyntaxException) {
            null
        } ?: return false
        val segments = path.split('/').filter { it.isNotEmpty() }.map(::percentDecode)
        val at = segments.lastIndexOf("avatar")
        if (at < 0) return false
        val rest = segments.subList(at + 1, segments.size)
        return when {
            rest.size == 2 && rest[0] == "room" -> rid != null && rest[1] == rid
            rest.size == 2 && rest[0] == "uid" -> userId != null && rest[1] == userId
            rest.size == 1 -> username != null && rest[0] == username
            else -> false
        }
    }
}

/** How long a failed avatar waits before it is asked again, by the facade's error. */
object AvatarErrors {
    fun classify(e: Throwable): AvatarFailure = when (e) {
        is FfiException.Network, is FfiException.Timeout, is FfiException.Server, is FfiException.RateLimited,
        is FfiException.NotConnected,
        -> AvatarFailure.TRANSIENT
        is FfiException.NotSignedIn, is FfiException.AccountStopped, is FfiException.CleartextNotAllowed,
        is AppCore.AccountGone,
        -> AvatarFailure.FINAL
        else -> AvatarFailure.LASTING
    }
}
