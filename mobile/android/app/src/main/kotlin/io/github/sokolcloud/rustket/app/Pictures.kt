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
enum class PictureFailure {
    /** The network, a timeout, the server: may pass. */
    TRANSIENT,

    /** The file cannot be shown (not an image this app decodes, too large, refused). */
    LASTING,

    /** The account cannot load assets (signed out, removed): never retried by itself. */
    FINAL,
}

/** What a download brought: the bytes and the server's content type (`Asset`, lower case, no parameters). */
class Fetched(val bytes: ByteArray, val contentType: String?)

/** What a picture is for: decoded differently (an avatar may be a letter SVG, a message's picture never is). */
enum class PictureKind {
    /** A user's or room's avatar: retried by itself after a pause that grows. */
    AVATAR,

    /** A message's picture or a custom emoji: a failure is tried again only on demand ([PictureLoader.retryNow]). */
    IMAGE,
}

/**
 * The app's pictures: avatars, a message's pictures and custom emoji, downloaded through the
 * account ([fetch], which is `Account.fetch_asset`), decoded at the size they are shown
 * ([decode], off the main thread, on [scope]), and kept in one memory cache bounded by
 * [maxBytes]. One download per picture however many rows wait for it; a download nobody
 * waits for any more is cancelled; a failed avatar is tried again only after a pause that
 * grows ([retryDelayMs]), never on every request, and a failed message picture only when the
 * user asks ([retryNow]) or when its account signed in or came back online ([retry]).
 *
 * Pictures belong to their account ([Key.serverId]): two accounts on one server, or two servers
 * with the same path, never share one. [dropAccount] forgets an account's pictures and cancels
 * its downloads (sign-out, removal); [invalidate] forgets the avatars an `AvatarChanged` notice
 * names. Nothing here logs a URL or a name.
 */
class PictureLoader<T : Any>(
    private val scope: CoroutineScope,
    private val fetch: suspend (serverId: String, url: String) -> Fetched,
    private val decode: (fetched: Fetched, key: Key) -> T?,
    private val sizeOf: (T) -> Int,
    private val classify: (Throwable) -> PictureFailure,
    private val maxBytes: Long,
    private val clock: () -> Long,
    private val retryDelayMs: (failure: PictureFailure, attempt: Int) -> Long = ::defaultRetryDelay,
    maxParallel: Int = 4,
) {
    data class Key(val serverId: String, val url: String, val sizePx: Int, val kind: PictureKind = PictureKind.AVATAR)

    sealed interface Result<out T> {
        data class Loaded<T>(val image: T) : Result<T>

        /**
         * [retryAtMs] (on [clock]) when it may be tried again; null: not by itself. [lasting]:
         * the picture cannot be shown (too large, refused, not an image): a retry would fail again.
         */
        data class Failed(val retryAtMs: Long?, val lasting: Boolean = false) : Result<Nothing>
    }

    private class Flight<T>(val deferred: Deferred<T?>, var waiters: Int)

    private class Failure(val attempts: Int, val retryAtMs: Long?, val kind: PictureFailure)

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
                if (at == null || clock() < at) return Result.Failed(at, f.kind == PictureFailure.LASTING)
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
            return synchronized(lock) {
                val f = failures[key]
                Result.Failed(f?.retryAtMs, f?.kind == PictureFailure.LASTING)
            }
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
                val image = decode(fetch(key.serverId, key.url), key)
                if (image != null) {
                    store(key, epoch, self, image)
                    return@withPermit image
                }
                PictureFailure.LASTING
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

    private fun fail(key: Key, epoch: Long, self: Job?, failure: PictureFailure) = synchronized(lock) {
        if (!current(key, epoch, self)) return@synchronized
        val attempts = (failures[key]?.attempts ?: 0) + 1
        val retryAt = if (failure == PictureFailure.FINAL || key.kind == PictureKind.IMAGE) {
            null
        } else {
            clock() + retryDelayMs(failure, attempts)
        }
        failures[key] = Failure(attempts, retryAt, failure)
    }

    /**
     * Account [serverId] signed in or came back online: the failures that may have passed with
     * that (the network, signed out) are forgotten, so the views showing them ask again now
     * instead of after their pause. An image that cannot be shown keeps its pause.
     */
    fun retry(serverId: String) {
        val forgot = synchronized(lock) {
            failures.entries.removeAll { (key, f) -> key.serverId == serverId && f.kind != PictureFailure.LASTING }
        }
        if (forgot) changesFlow.update { it + 1 }
    }

    /** The user asks for [key] again (a failed picture tapped): its failure is forgotten, the next [load] downloads it. */
    fun retryNow(key: Key) {
        synchronized(lock) { failures.remove(key) }
    }

    /**
     * Keeps at most [bytes] of decoded pictures, the least recently used go first (the system
     * asks for memory, the app went to the background). Views keep what they show; one that
     * comes on screen again loads it again.
     */
    fun trimTo(bytes: Long) {
        synchronized(lock) {
            val it = cache.entries.iterator()
            while (cachedBytes > bytes && it.hasNext()) {
                cachedBytes -= sizeOf(it.next().value)
                it.remove()
            }
        }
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
     * Forgets the avatars of account [serverId] that an `AvatarChanged` notice names: a user's
     * avatar by name or id, a room's by id (their failures too, so they are asked again).
     */
    fun invalidate(serverId: String, username: String?, userId: String?, rid: String?) {
        val cancelled = synchronized(lock) {
            removeWhere {
                it.serverId == serverId && it.kind == PictureKind.AVATAR && AvatarUrls.names(it.url, username, userId, rid)
            }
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
        fun defaultRetryDelay(failure: PictureFailure, attempt: Int): Long = when (failure) {
            PictureFailure.TRANSIENT -> (15_000L shl (attempt - 1).coerceIn(0, 6)).coerceAtMost(600_000L)
            PictureFailure.LASTING -> 3_600_000L
            PictureFailure.FINAL -> Long.MAX_VALUE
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

/** How long a failed picture waits before it is asked again, by the facade's error. */
object PictureErrors {
    fun classify(e: Throwable): PictureFailure = when (e) {
        is FfiException.Network, is FfiException.Timeout, is FfiException.Server, is FfiException.RateLimited,
        is FfiException.NotConnected,
        -> PictureFailure.TRANSIENT
        is FfiException.NotSignedIn, is FfiException.AccountStopped, is FfiException.CleartextNotAllowed,
        is AppCore.AccountGone,
        -> PictureFailure.FINAL
        else -> PictureFailure.LASTING
    }
}

/** How an answer of `fetch_asset` may be decoded, by its content type alone. */
enum class PictureRoute {
    /** A raster image, or unknown (null): only a raster decoder that cannot render SVG sees it. */
    RASTER,

    /** SVG: never handed to a decoder (an avatar may still be Rocket.Chat's letter SVG, parsed as text). */
    SVG,

    /** Not an image at all (an error page, a document): shown as a file. */
    NOT_IMAGE,
}

object PictureDecoding {
    /**
     * A message's picture of [fetched]: only a raster answer goes to [raster]; an SVG, no image
     * at all, or one Android cannot decode (or larger than [PictureRoutes.MAX_SIDE]) is
     * [notRaster], shown as the file it is: trying it again would bring the same answer.
     */
    fun <T> image(fetched: Fetched, notRaster: T, raster: (Fetched) -> T?): T =
        if (PictureRoutes.of(fetched.contentType) != PictureRoute.RASTER) notRaster else raster(fetched) ?: notRaster
}

object PictureRoutes {
    const val SVG = "image/svg+xml"

    /** [contentType] as the facade gives it: lower case, without parameters, null when unknown. */
    fun of(contentType: String?): PictureRoute = when {
        contentType == null -> PictureRoute.RASTER
        contentType == SVG -> PictureRoute.SVG
        contentType.startsWith("image/") -> PictureRoute.RASTER
        else -> PictureRoute.NOT_IMAGE
    }

    /** The largest side a decoded picture may claim (the desktop decodes nothing larger). */
    const val MAX_SIDE = 10_000
}
