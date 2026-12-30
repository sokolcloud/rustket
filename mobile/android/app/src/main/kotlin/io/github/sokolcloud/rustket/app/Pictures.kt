package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.CompletableDeferred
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

    /** The process that decodes pictures cannot be had: asked again once it can ([PictureLoader.decoderChanged]). */
    NO_DECODER,

    /**
     * That process ended over the picture, nobody knows why: a tap runs it again (an avatar has none, its
     * letter stays), or the end of its rest ([PictureLoader.restEnded]).
     */
    RESTING,
}

/** A decode that failed for a reason of its own; [file] names the one that rests. */
class PictureFailed(val failure: PictureFailure, val file: String? = null) : Exception()

/** What a download brought: the bytes and the server's content type (`Asset`, lower case, no parameters). */
class Fetched(val bytes: ByteArray, val contentType: String?) {
    /** What the bytes themselves say of the picture; read once, off the main thread. */
    val header: PictureHeader by lazy { PictureHeader.read(PictureBytes.of(bytes)) }

    /** A person tapped for it ([PictureLoader.retryNow]). */
    var asked: Boolean = false
        internal set

    /**
     * Whether a decoder sees it at all. Not an SVG, a letter avatar, no image at all, or one that
     * holds too much ([PictureHeader.opens]): what becomes of those is known at once.
     */
    val decoded: Boolean by lazy {
        PictureRoutes.of(contentType) == PictureRoute.RASTER && header.opens() && LetterAvatars.parse(bytes) == null
    }

    /** Decoded one at a time ([PictureHeader.heavy]). */
    val heavy: Boolean by lazy { decoded && header.heavy }
}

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
 * ([decode], called on [scope]), and kept in one memory cache bounded by
 * [maxBytes]. One download per picture however many rows wait for it; a download nobody
 * waits for any more is cancelled; a failed avatar is tried again only after a pause that
 * grows ([retryDelayMs]), never on every request, and a failed message picture only when the
 * user asks ([retryNow]) or when its account signed in or came back online ([retry]).
 *
 * Pictures belong to their account ([Key.serverId]): two accounts on one server, or two servers
 * with the same path, never share one. [dropAccount] forgets an account's pictures and cancels
 * its downloads (sign-out, removal); [invalidate] forgets the avatars an `AvatarChanged` notice
 * names. Nothing here logs a URL or a name.
 *
 * While the app's screens are hidden ([hidden] to [shown]) only avatars are kept, up to
 * [HIDDEN_BYTES] of all accounts together: a list that is drawn anew then has its faces from the start.
 *
 * The [maxParallel] places are for downloads, and for what needs no decoder (a letter, a file that
 * is no picture). A picture for the decoder leaves its place and waits outside with its bytes, at
 * most [QUEUED] of them (those of [SMALL] bytes not counted) with [QUEUED_BYTES], [HEAVY_HELD] of those [heavy] to decode; the bytes of a
 * further one are let go, and it is downloaded again once it is among them. In which order they are
 * decoded, and how many at once, [decode] says.
 *
 * While no decoder can be had ([available]) a message's picture fails without a download, and
 * whatever waits for the decoder fails too ([PictureFailure.NO_DECODER]); [decoderChanged] says when to
 * ask again.
 */
class PictureLoader<T : Any>(
    private val scope: CoroutineScope,
    private val fetch: suspend (serverId: String, url: String) -> Fetched,
    private val decode: suspend (fetched: Fetched, key: Key) -> T?,
    private val sizeOf: (T) -> Int,
    private val classify: (Throwable) -> PictureFailure,
    private val maxBytes: Long,
    private val clock: () -> Long,
    private val retryDelayMs: (failure: PictureFailure, attempt: Int) -> Long = ::defaultRetryDelay,
    maxParallel: Int = 4,
    private val heavy: (Fetched) -> Boolean = Fetched::heavy,
    /** Whether the decoder sees it, rather than being answered at once. */
    private val decoded: (Fetched) -> Boolean = Fetched::decoded,
    /** Whether a decoder can be had now. */
    private val available: () -> Boolean = { true },
    /** A message's picture is being downloaded and will want the decoder. */
    private val expect: () -> Unit = {},
    /** A person tapped for a picture while no decoder can be had. */
    private val wanted: () -> Unit = {},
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

    private class Failure(val attempts: Int, val retryAtMs: Long?, val kind: PictureFailure, val file: String?)

    private val lock = Any()
    private val cache = LinkedHashMap<Key, T>(64, 0.75f, true)
    private var cachedBytes = 0L
    private var isHidden = false
    private val failures = HashMap<Key, Failure>()
    private val flights = HashMap<Key, Flight<T>>()
    private val epochs = HashMap<String, Long>()

    /** How often each account came back ([retry]). */
    private val returns = HashMap<String, Long>()
    private val permits = Semaphore(maxParallel)
    private val queue = PictureQueue(QUEUED, SMALL, QUEUED_BYTES, HEAVY_HELD)

    /** What a person asked for, until it was run for that: a [load] given up, or without a decoder or an answer, leaves it asked for. */
    private val tapped = HashSet<Key>()
    private val changesFlow = MutableStateFlow(0L)

    /** Grows whenever images were forgotten: views that show one ask again. */
    val changes: StateFlow<Long> = changesFlow.asStateFlow()

    private val started = AtomicInteger()

    /** Downloads started (tests). */
    val downloads: Int get() = started.get()

    /** Pictures that wait for the decoder without their bytes (tests). */
    internal val outside: Int get() = queue.waiting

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
        val (asked, back) = synchronized(lock) { (key in tapped) to (returns[key.serverId] ?: 0L) }
        var file: String? = null
        val failure = try {
            val image = fetchAndDecode(key, asked)
            if (image != null) {
                store(key, epoch, self, image)
                return@async image
            }
            PictureFailure.LASTING
        } catch (e: CancellationException) {
            throw e
        } catch (e: PictureFailed) {
            file = e.file
            e.failure
        } catch (e: Exception) {
            classify(e)
        } catch (_: OutOfMemoryError) {
            // A decode that could not get its memory: a failure, never the end of the process.
            PictureFailure.LASTING
        }
        fail(key, epoch, self, failure, file, asked)
        // The decoder may have come back before this failure was written down.
        if (failure == PictureFailure.NO_DECODER) decoderChanged()
        // The account came back while this one was under way: a connection from before may fail only now.
        val cameBack = synchronized(lock) { (returns[key.serverId] ?: 0L) != back }
        if (cameBack) forget { k, f -> k == key && f.kind.passesWithAReturn }
        null
    }

    private suspend fun fetchAndDecode(key: Key, asked: Boolean): T? {
        if (key.kind == PictureKind.IMAGE) {
            if (!available()) {
                if (asked) wanted()
                throw PictureFailed(PictureFailure.NO_DECODER)
            }
            expect()
        }
        // Nothing under a download's place waits for the queue.
        val (first, mine) = permits.withPermit {
            val fetched = download(key, asked)
            if (!decoded(fetched) && !heavy(fetched)) return decode(fetched, key)
            fetched to queue.enter(fetched.bytes.size, heavy(fetched))
        }
        var held: Fetched? = first.takeIf { mine.entered }
        try {
            if (held == null) {
                // Behind the lock of the queue: one that became unavailable meanwhile empties it.
                if (!available()) throw PictureFailed(PictureFailure.NO_DECODER)
                mine.await()
            }
            val fetched = held ?: permits.withPermit { download(key, asked) }
            held = null
            return decode(fetched, key)
        } finally {
            queue.leave(mine)
        }
    }

    private suspend fun download(key: Key, asked: Boolean): Fetched {
        started.incrementAndGet()
        return fetch(key.serverId, key.url).also { it.asked = asked }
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
        tapped -= key
        if (isHidden && key.kind != PictureKind.AVATAR) return@synchronized
        cache.put(key, image)?.let { cachedBytes -= sizeOf(it) }
        cachedBytes += sizeOf(image)
        val most = if (isHidden) minOf(maxBytes, HIDDEN_BYTES) else maxBytes
        val it = cache.entries.iterator()
        while (cachedBytes > most && it.hasNext()) {
            val eldest = it.next()
            if (eldest.key == key) continue
            cachedBytes -= sizeOf(eldest.value)
            it.remove()
        }
    }

    private fun fail(key: Key, epoch: Long, self: Job?, failure: PictureFailure, file: String?, asked: Boolean) = synchronized(lock) {
        if (!current(key, epoch, self)) return@synchronized
        // Whoever asks from now on, because this failure was forgotten, asks anew.
        flights.remove(key)
        if (asked && (failure == PictureFailure.LASTING || failure == PictureFailure.RESTING)) tapped -= key
        val attempts = (failures[key]?.attempts ?: 0) + 1
        val byItself = failure != PictureFailure.FINAL && failure != PictureFailure.NO_DECODER && failure != PictureFailure.RESTING
        val retryAt = if (!byItself || key.kind == PictureKind.IMAGE) {
            null
        } else {
            clock() + retryDelayMs(failure, attempts)
        }
        failures[key] = Failure(attempts, retryAt, failure, file)
    }

    /**
     * Account [serverId] signed in or came back online: the failures that may have passed with
     * that (the network, signed out) are forgotten, so the views showing them ask again now
     * instead of after their pause; so is that of a download that is still under way, once it has failed.
     * An image that cannot be shown keeps its pause, and one that rests its rest.
     */
    fun retry(serverId: String) {
        synchronized(lock) { returns[serverId] = (returns[serverId] ?: 0L) + 1 }
        forget { key, f -> key.serverId == serverId && f.kind.passesWithAReturn }
    }

    private val PictureFailure.passesWithAReturn: Boolean
        get() = this != PictureFailure.LASTING && this != PictureFailure.RESTING

    /** [available] changed: what waits for the decoder fails, or what failed for want of one is asked for again, once. */
    fun decoderChanged() {
        if (available()) forget { _, f -> f.kind == PictureFailure.NO_DECODER } else queue.fail()
    }

    /** The file [PictureFailed.file] no longer rests. */
    fun restEnded(file: String) = forget { _, f -> f.kind == PictureFailure.RESTING && f.file == file }

    private fun forget(match: (Key, Failure) -> Boolean) {
        val forgot = synchronized(lock) { failures.entries.removeAll { (key, f) -> match(key, f) } }
        if (forgot) changesFlow.update { it + 1 }
    }

    /** The user asks for [key] again (a failed picture tapped): its failure is forgotten, the next [load] downloads it. */
    fun retryNow(key: Key) {
        synchronized(lock) {
            failures.remove(key)
            tapped += key
        }
    }

    /**
     * Keeps at most [bytes] of decoded pictures, the least recently used go first (0 when the system
     * asks for memory). Views keep what they show; one that comes on screen again loads it again.
     */
    fun trimTo(bytes: Long) = synchronized(lock) { trim(bytes) }

    private fun trim(bytes: Long) {
        val it = cache.entries.iterator()
        while (cachedBytes > bytes && it.hasNext()) {
            cachedBytes -= sizeOf(it.next().value)
            it.remove()
        }
    }

    /**
     * The app's screens are hidden: every message's picture goes, those of encrypted rooms among
     * them, and avatars stay up to [HIDDEN_BYTES]. What a download still brings is held to the same
     * until [shown].
     */
    fun hidden() = synchronized(lock) {
        isHidden = true
        dropWhere { it.kind != PictureKind.AVATAR }
        trim(HIDDEN_BYTES)
    }

    /** The app's screens are back. */
    fun shown() = synchronized(lock) { isHidden = false }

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

    /** Removes the matching images. */
    private fun dropWhere(match: (Key) -> Boolean) {
        val it = cache.entries.iterator()
        while (it.hasNext()) {
            val e = it.next()
            if (match(e.key)) {
                cachedBytes -= sizeOf(e.value)
                it.remove()
            }
        }
    }

    /** Removes matching entries; returns the downloads to cancel (outside the lock). */
    private fun removeWhere(match: (Key) -> Boolean): List<Deferred<T?>> {
        dropWhere(match)
        failures.keys.removeAll { match(it) }
        tapped.removeAll { match(it) }
        val gone = flights.filterKeys(match)
        gone.keys.forEach { flights.remove(it) }
        return gone.values.map { it.deferred }
    }

    companion object {
        /** The avatars kept while the app's screens are hidden: some 150 of an ordinary phone's lists, letters hardly count. */
        const val HIDDEN_BYTES = 8L shl 20

        /** The pictures whose bytes are kept while they are decoded or wait for it, and how many bytes. */
        const val QUEUED = 12

        /** One of at most so many bytes counts by them alone: a screen full of avatars is downloaded once. */
        const val SMALL = 256 shl 10
        const val QUEUED_BYTES = 32L shl 20

        /** The heavy ones among them: the one being decoded and the next. */
        const val HEAVY_HELD = 2

        /** 15 s, doubling, at most 10 min for what may pass; an hour for what will not. */
        fun defaultRetryDelay(failure: PictureFailure, attempt: Int): Long = when (failure) {
            PictureFailure.TRANSIENT -> (15_000L shl (attempt - 1).coerceIn(0, 6)).coerceAtMost(600_000L)
            PictureFailure.LASTING -> 3_600_000L
            PictureFailure.FINAL, PictureFailure.NO_DECODER, PictureFailure.RESTING -> Long.MAX_VALUE
        }
    }
}

/**
 * The pictures that wait for the decoder with their bytes or are in it: at most [most] of more than
 * [small] bytes and all with [mostBytes], [mostHeavy] of them heavy. The others wait without their bytes, in the order they
 * came; one that does not fit yet lets those behind it pass.
 */
internal class PictureQueue(private val most: Int, private val small: Int, private val mostBytes: Long, private val mostHeavy: Int) {
    class Place(val bytes: Int, val heavy: Boolean) {
        internal val turn = CompletableDeferred<Unit>()

        val entered: Boolean get() = turn.isCompleted

        /** Until there is room; throws [PictureFailed] when the queue was emptied ([fail]). */
        suspend fun await() = turn.await()
    }

    private val inside = ArrayList<Place>()
    private val outside = ArrayList<Place>()

    val waiting: Int @Synchronized get() = outside.size

    @Synchronized
    fun enter(bytes: Int, heavy: Boolean): Place = Place(bytes, heavy).also {
        outside += it
        admit()
    }

    /** [place] is done, or nobody waits for it any more. */
    @Synchronized
    fun leave(place: Place) {
        inside -= place
        outside -= place
        admit()
    }

    /** No decoder can be had: what waits outside fails. What is inside hears it from the decoder. */
    @Synchronized
    fun fail() {
        outside.forEach { it.turn.completeExceptionally(PictureFailed(PictureFailure.NO_DECODER)) }
        outside.clear()
    }

    private fun admit() {
        val waiting = outside.iterator()
        while (waiting.hasNext()) {
            val next = waiting.next()
            val room = next.bytes <= small || inside.count { it.bytes > small } < most
            val fits = inside.isEmpty() || room && inside.sumOf { it.bytes.toLong() } + next.bytes <= mostBytes
            if (!fits || next.heavy && inside.count { it.heavy } >= mostHeavy) continue
            waiting.remove()
            inside += next
            next.turn.complete(Unit)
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
        // A certificate that does not fit is often the network's (a sign-in page before it): the
        // connection's return asks again.
        is FfiException.NotConnected, is FfiException.Tls,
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
     * at all, or one Android cannot decode (or not within its memory, [PictureFrames]) is
     * [notRaster], shown as the file it is: trying it again would bring the same answer. So is
     * one whose decode runs out of memory: it never ends the process.
     */
    suspend fun <T> image(fetched: Fetched, notRaster: T, raster: suspend (Fetched) -> T?): T {
        if (PictureRoutes.of(fetched.contentType) != PictureRoute.RASTER) return notRaster
        return try {
            raster(fetched) ?: notRaster
        } catch (_: OutOfMemoryError) {
            notRaster
        }
    }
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

    /** The largest side of an avatar that is decoded (the desktop decodes nothing larger). */
    const val MAX_SIDE = 10_000
}

/** The bytes of a picture, wherever they are. */
interface PictureBytes {
    val size: Long

    /** The byte at [at], 0 to 255; -1 past the end. */
    fun at(at: Long): Int

    /** Where the first 0xFF from [from] on stands; [size] when there is none. */
    fun marker(from: Long): Long {
        var at = from
        while (at < size && at(at) != 0xFF) at++
        return at
    }

    companion object {
        fun of(bytes: ByteArray) = object : PictureBytes {
            override val size = bytes.size.toLong()

            override fun at(at: Long): Int = if (at in 0 until size) bytes[at.toInt()].toInt() and 0xFF else -1
        }

        /** The [length] bytes of [whole] from [from] on, a picture inside a picture. */
        fun part(whole: PictureBytes, from: Long, length: Long) = object : PictureBytes {
            override val size = length

            override fun at(at: Long): Int = if (at in 0 until size) whole.at(from + at) else -1
        }
    }
}

/**
 * What a picture's bytes say of the memory its decoding holds, besides the small picture that
 * comes out. A plain JPEG or PNG, and a WebP with loss and without transparency, are read a few
 * rows at a time and shrunk on the way ([perPixel] and [scans] 0); any other needs its whole frame.
 * The texts and the colour profile of a PNG are held besides ([beside]).
 *
 * The platform also opens a picture inside the picture (an HDR photo's gain map), so whatever it
 * may open there counts as well, and a file that holds something this does not read is refused.
 */
class PictureHeader private constructor(
    /** The size the header claims, 0 when this reads none (the platform's decoder may). */
    val width: Int,
    val height: Int,
    /** Bytes held for each pixel of the frame. */
    private val perPixel: Int,
    /** Bytes held for the coefficients of a JPEG that comes in several scans. */
    private val scans: Long = 0,
    /** The most pixels it is decoded with, whatever it holds. */
    private val mostPixels: Long = PictureFrames.MAX_PIXELS,
    /** Bytes held whatever its size, from the reading of its header on. */
    private val beside: Long = 0,
    /** The pixels of the largest picture inside this one, and the most bytes one inside is written out to ([written]). */
    private val inside: Long = 0,
    private val insideBytes: Long = inside * FRAME,
    /** Its header alone takes the platform long. */
    private val slow: Boolean = false,
    /** Bytes a pixel of the bitmap that comes out. */
    val output: Int = FRAME,
    /** It may be a moving picture: a GIF, or a WebP that says so. */
    val moving: Boolean = false,
) {
    /**
     * Whether the platform's decoder may see it at all, be it only for its size: reading the
     * header of a PNG unpacks its texts already, and a format not listed in [read] is never decoded.
     */
    fun opens(limit: Long = PictureFrames.limit()): Boolean = held(width, height) <= limit + LISTS

    /** Whether it is decoded when the platform reads its size as [w]×[h], on a phone that gives a decode [limit] bytes. */
    fun fits(w: Int, h: Int, limit: Long): Boolean =
        w > 0 && h > 0 && PictureFrames.pixels(w, h) <= mostPixels && held(w, h) <= limit + LISTS

    /** The bytes a decoding holds when the platform reads the picture's size as [w]×[h]. */
    fun held(w: Int, h: Int): Long =
        max(scans, max(PictureFrames.pixels(w, h), PictureFrames.pixels(width, height)) * perPixel) + beside + written(PictureFrames.pixels(w, h))

    /**
     * The platform shrinks a picture inside by as much as the outer one of [pixels], never by its
     * own size: one with more pixels may be written out whole.
     */
    private fun written(pixels: Long): Long = if (inside > pixels) insideBytes else 0

    /** Decoded one at a time: a large frame, a long decode, or a format this does not read. */
    val heavy: Boolean
        get() = slow || width == 0 || PictureFrames.pixels(width, height) > HEAVY_PIXELS || held(width, height) > HEAVY_BYTES

    companion object {
        private const val HEAVY_PIXELS = 16_000_000L
        private const val HEAVY_BYTES = 32L shl 20

        /** Beside a frame that fills the limit: what the lists of an ordinary picture take. */
        private const val LISTS = 8L shl 20

        /** A frame of four bytes a pixel. */
        private const val FRAME = 4

        /** A transparent WebP: its alpha as a frame of its own beside the bytes it is unpacked from. */
        private const val ALPHA = 5

        private const val MAX_CHUNKS = 64
        private const val MAX_SEGMENTS = 64
        private const val MAX_FILL = 16

        /** More pictures inside one JPEG than any camera writes: it is not decoded. */
        private const val MAX_FRAMES = 16

        /** What an element or an attribute of a JPEG's XMP text takes in the tree the platform reads it into, at most. */
        private const val NODE = 256L

        private const val XMP = "http://ns.adobe.com/xap/1.0/\u0000"

        /** The head of a part of a longer text: this, 32 digits, then the length of the whole. */
        private const val LONG_XMP = "http://ns.adobe.com/xmp/extension/\u0000"

        /** More than any phone gives a decode ([beside]). */
        private const val NEVER = 1L shl 50

        /** The most the platform's PNG library unpacks of one chunk. */
        private const val MAX_UNPACKED = 8_000_000L

        /** The most a byte of deflate unpacks to. */
        private const val DEFLATE = 1032L

        /**
         * A longer chunk that is not pixels, and the picture is not decoded: the library collects
         * one piece by piece and copies all it has at each, so its time grows with the square of the length.
         */
        private const val MAX_COLLECTED = 2L shl 20

        /**
         * The same of a PNG's gain map, a whole picture of its own: more is allowed, for that of a
         * screenshot is as large as the screen, but such a PNG is decoded alone.
         */
        private const val MAX_COLLECTED_MAP = 4L shl 20

        /** More composed pictures (or lists of them) in one HEIF than any camera writes: it is not decoded. */
        private const val MAX_ITEMS = 16

        /** More items in one list of a HEIF than any camera writes (a tile is one): it is not decoded. */
        private const val MAX_LISTED = 10_000

        /** What the platform keeps for an item of a list, and for a piece of its bytes, at most. */
        private const val ITEM = 512L
        private const val EXTENT = 64L

        /** A PNG's keyword and the zero after it. */
        private const val MAX_KEYWORD = 80

        private val PNG = intArrayOf(0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)

        private const val IDAT = 0x49444154
        private const val IEND = 0x49454E44
        private const val TEXT = 0x74455874
        private const val ZTXT = 0x7A545874
        private const val ITXT = 0x69545874
        private const val ICCP = 0x69434350
        private const val SPLT = 0x73504C54

        /** A PNG's gain map. */
        private const val GDAT = 0x67644154

        /** The boxes of a HEIF or AVIF: those that list its pictures, a picture's size, kind and place, and the bytes beside. */
        private const val META = 0x6D657461
        private const val MOOV = 0x6D6F6F76
        private const val ISPE = 0x69737065
        private const val INFE = 0x696E6665
        private const val ILOC = 0x696C6F63
        private const val IDAT_BOX = 0x69646174
        private const val IPCO = 0x6970636F
        private const val IPMA = 0x69706D61
        private const val IREF = 0x69726566

        /** A picture put together from others, with a size of its own among its bytes. */
        private const val GRID = 0x67726964
        private const val IOVL = 0x696F766C

        /** By the [contentType] alone, where the bytes were not read. */
        fun ofType(contentType: String?): PictureHeader = when (contentType) {
            "image/jpeg" -> PictureHeader(0, 0, 0, mostPixels = PictureFrames.MAX_REDUCED)
            "image/png" -> PictureHeader(0, 0, 0)
            "image/gif", "image/webp" -> PictureHeader(0, 0, FRAME, moving = true)
            else -> PictureHeader(0, 0, FRAME)
        }

        /**
         * By the bytes, never by the content type: the platform's decoder goes by them too. Of the
         * other formats it knows only HEIF, AVIF and BMP are decoded, by the size it reads: not a
         * raw photo, which holds far more than its pixels, nor an icon, which has pictures of its own inside.
         */
        fun read(b: PictureBytes): PictureHeader = when {
            b.is8(0, *PNG) -> png(b)
            b.is8(0, 0xFF, 0xD8, 0xFF) -> jpeg(b)
            // "RIFF", then "WEBPVP" as the platform asks for it.
            b.is8(0, 0x52, 0x49, 0x46, 0x46) && b.is8(8, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50) -> webp(b)
            // "GIF87a" or "GIF89a".
            b.is8(0, 0x47, 0x49, 0x46, 0x38, 0x37, 0x61) || b.is8(0, 0x47, 0x49, 0x46, 0x38, 0x39, 0x61) ->
                PictureHeader(b.le(6, 2), b.le(8, 2), FRAME, moving = true)
            // Its first box is short; an icon could have the same word there.
            b.is8(0, 0, 0, 0) && b.is8(4, 0x66, 0x74, 0x79, 0x70) -> heif(b)
            b.is8(0, 0x42, 0x4D) -> PictureHeader(0, 0, FRAME)
            else -> refused()
        }

        private fun refused(w: Int = 0, h: Int = 0) = PictureHeader(w, h, FRAME, beside = NEVER)

        private fun PictureBytes.is8(from: Long, vararg bytes: Int) = bytes.withIndex().all { (i, v) -> at(from + i) == v }

        private fun PictureBytes.isText(from: Long, text: String) = text.indices.all { at(from + it) == text[it].code }

        private fun PictureBytes.be(from: Long, bytes: Int): Int =
            (0 until bytes).fold(0) { n, i -> n shl 8 or (at(from + i) and 0xFF) }

        private fun PictureBytes.le(from: Long, bytes: Int): Int =
            (bytes - 1 downTo 0).fold(0) { n, i -> n shl 8 or (at(from + i) and 0xFF) }

        /** A width or height of [bytes] bytes; one past an Int is as large as an Int can say, never small. */
        private fun PictureBytes.side(from: Long, bytes: Int): Int = be(from, bytes).let { if (it < 0) Int.MAX_VALUE else it }

        private fun PictureBytes.long(from: Long, bytes: Int): Long =
            (0 until bytes).fold(0L) { n, i -> n shl 8 or (at(from + i) and 0xFF).toLong() }

        /** An interlaced one comes in passes over the whole frame. One [within] a PNG has none inside that is opened. */
        private fun png(b: PictureBytes, within: Boolean = false): PictureHeader {
            val interlaced = b.at(28) != 0
            // The platform writes such a one out with twice the bytes a pixel.
            val bytes = if (b.at(24) == 16) 2 * FRAME else FRAME
            val maps = mutableListOf<PictureHeader>()
            var slow = false
            val beside = pngBeside(b) { from, length ->
                slow = slow || length > MAX_COLLECTED
                val map = PictureBytes.part(b, from, length)
                if (!within && map.is8(0, *PNG)) maps += png(map, within = true)
            }
            return PictureHeader(
                b.be(16, 4).coerceAtLeast(0),
                b.be(20, 4).coerceAtLeast(0),
                if (interlaced) bytes else 0,
                beside = (beside + maps.sumOf { it.held(it.width, it.height) }).coerceAtMost(NEVER),
                inside = maps.maxOfOrNull { PictureFrames.pixels(it.width, it.height) } ?: 0,
                insideBytes = maps.maxOfOrNull { PictureFrames.pixels(it.width, it.height) * it.output } ?: 0,
                slow = slow,
                output = bytes,
            )
        }

        /**
         * What the chunks of a PNG hold besides its pixels, at most: the library keeps every text
         * unpacked until the picture is done. Those after the pixels count as well, for a decode
         * reads on to the end. One pass over the chunks' heads, whatever their number. A gain map,
         * which Android opens from version 16 on, goes to [map] and counts here only its bytes, which
         * are kept in three copies.
         */
        private fun pngBeside(b: PictureBytes, map: (from: Long, length: Long) -> Unit): Long {
            var sum = 0L
            var at = 8L
            while (at + 8 <= b.size) {
                val claimed = b.be(at, 4)
                val type = b.be(at + 4, 4)
                // The library stops at a length below zero, and at the end.
                if (claimed < 0 || type == IEND) break
                val data = at + 8
                val length = claimed.toLong().coerceAtMost(b.size - data)
                if (type != IDAT && length > (if (type == GDAT) MAX_COLLECTED_MAP else MAX_COLLECTED)) return NEVER
                sum += when (type) {
                    ZTXT, ICCP -> unpacked(length)
                    ITXT -> if (packedText(b, data, length)) unpacked(length) else length
                    TEXT -> length
                    // Six bytes of a palette entry become ten.
                    SPLT -> 2 * length
                    GDAT -> {
                        map(data, length)
                        3 * length
                    }
                    else -> 0
                }
                at = data + claimed + 4
            }
            return sum.coerceAtMost(NEVER)
        }

        private fun unpacked(length: Long): Long = (length * DEFLATE).coerceAtMost(MAX_UNPACKED)

        /** Whether the iTXt of [length] bytes at [data] says after its keyword that its text is compressed. */
        private fun packedText(b: PictureBytes, data: Long, length: Long): Boolean {
            for (i in 0 until length.coerceAtMost(MAX_KEYWORD.toLong())) {
                if (b.at(data + i) == 0) return i + 1 < length && b.at(data + i + 1) != 0
            }
            return false
        }

        /** It has one frame, or frames no larger than itself: the platform refuses any other, and opens nothing else inside. */
        private fun webp(b: PictureBytes): PictureHeader {
            var at = 12L
            var w = 0
            var h = 0
            var moving = false
            repeat(MAX_CHUNKS) {
                val data = at + 8
                when (String(CharArray(4) { i -> (b.at(at + i) and 0xFF).toChar() })) {
                    "VP8X" -> {
                        w = b.le(data + 4, 3) + 1
                        h = b.le(data + 7, 3) + 1
                        moving = b.at(data) and 0x02 != 0
                    }
                    "VP8 " -> return if (w > 0) PictureHeader(w, h, 0) else PictureHeader(b.le(data + 6, 2) and 0x3FFF, b.le(data + 8, 2) and 0x3FFF, 0)
                    "VP8L" -> {
                        val size = b.le(data + 1, 4)
                        return if (w > 0) PictureHeader(w, h, FRAME) else PictureHeader((size and 0x3FFF) + 1, (size shr 14 and 0x3FFF) + 1, FRAME)
                    }
                    "ALPH" -> return PictureHeader(w, h, ALPHA)
                    "ANIM", "ANMF" -> return PictureHeader(w, h, FRAME, moving = moving)
                }
                val size = b.le(at + 4, 4).toLong() and 0xFFFFFFFFL
                at = data + size + size % 2
            }
            return PictureHeader(w, h, FRAME)
        }

        /**
         * Every frame header of the file, so a picture inside the picture (an HDR photo's gain
         * map, which Android decodes with it from version 14 on) counts as well. A progressive frame, or one
         * whose first scan has not all its components, is kept whole as coefficients, those of the outer
         * picture beside those of the one inside. The search
         * ends at [MAX_FRAMES] of them, for each may lead far through the file ([oneScan]).
         *
         * From Android 14 on the platform also reads the XMP texts into a tree, those of the picture
         * and of every one its list names: [NODE] for each element and attribute, and twice the
         * length a longer text claims, which is taken before its parts are looked at.
         */
        private fun jpeg(b: PictureBytes): PictureHeader {
            val (w, h) = outerFrame(b)
            var inside = 0L
            var most = 0L
            var second = 0L
            var lists = 0
            var frames = 0
            var nodes = 0L
            var longest = 0L
            var textEnd = 0L
            var at = 2L
            while (at < b.size) {
                // Outside a text only a marker says anything.
                if (at >= textEnd) at = b.marker(at)
                val byte = b.at(at)
                // Once each, however the segments lie over one another.
                if (at < textEnd && (byte == '<'.code || byte == '='.code)) nodes++
                // A text with a declaration is not read: what it is read into cannot be told from its length, and no camera writes one.
                if (at < textEnd && byte == '!'.code && (b.at(at - 1) == '<'.code || b.at(at - 1) == 0 && b.at(at - 2) == '<'.code)) return refused(w, h)
                if (byte == 0xFF) {
                    val marker = b.at(at + 1)
                    val parts = b.at(at + 9)
                    val length = b.be(at + 2, 2)
                    if (isFrame(marker) && parts in 1..10 && length == 8 + 3 * parts) {
                        if (++frames > MAX_FRAMES) return refused(w, h)
                        val high = b.be(at + 5, 2)
                        val wide = b.be(at + 7, 2)
                        inside = max(inside, PictureFrames.pixels(wide, high))
                        val held = coefficients(b, at + 10, parts, wide, high)
                        if (held > second && (marker > 0xC1 || !oneScan(b, at + 2 + length, parts))) {
                            second = min(most, held)
                            most = max(most, held)
                        }
                    }
                    // A gain map cut into segments: it need not even be a JPEG.
                    if (marker == 0xEF && b.isText(at + 4, "HDR_GAIN_MAP")) return refused(w, h)
                    if (marker == 0xE2 && b.isText(at + 4, "MPF\u0000")) {
                        // Each picture has one of its own at most, and each may lead away from here.
                        if (++lists > MAX_FRAMES || listedPictures(b, at + 8) > MAX_FRAMES) return refused(w, h)
                    }
                    if (marker == 0xE1) {
                        val long = b.isText(at + 4, LONG_XMP)
                        if (long) longest = max(longest, b.long(at + 4 + LONG_XMP.length + 32, 4))
                        if (longest > b.size) return refused(w, h)
                        // The same, cut between its first two characters.
                        val text = at + 4 + LONG_XMP.length + 40
                        if (long && (b.at(text) == '!'.code || b.at(text) == 0 && b.at(text + 1) == '!'.code)) return refused(w, h)
                        if (long || b.isText(at + 4, XMP)) textEnd = max(textEnd, at + 2 + length)
                    }
                }
                at++
            }
            // A list of the file's pictures may name the outer one once more.
            val scans = if (lists > 0) 2 * most else most + second
            val texts = (nodes * NODE + 2 * longest) * if (lists > 0) 2 else 1
            return PictureHeader(w, h, 0, scans, PictureFrames.MAX_REDUCED, beside = texts, inside = inside)
        }

        /** How many pictures the list at [from] says it names (a small TIFF directory, CIPA DC-007); 0 when it does not say. */
        private fun listedPictures(b: PictureBytes, from: Long): Long {
            val little = b.at(from) == 0x49
            fun number(at: Long, bytes: Int): Long = if (little) b.le(at, bytes).toLong() and 0xFFFFFFFFL else b.long(at, bytes)
            val directory = from + number(from + 4, 4)
            // The platform knows five entries, in the order of their numbers, and refuses a list with any other.
            for (i in 0 until number(directory, 2).coerceAtMost(5)) {
                val entry = directory + 2 + 12 * i
                if (number(entry, 2) == 0xB001L) return number(entry + 8, 4)
            }
            return 0
        }

        private fun isFrame(marker: Int) = marker in 0xC0..0xCF && marker != 0xC4 && marker != 0xC8 && marker != 0xCC

        /** The size of the JPEG itself, by the first frame header outside its segments; 0 when there is none. */
        private fun outerFrame(b: PictureBytes): Pair<Int, Int> {
            var at = 2L
            while (at < b.size) {
                while (at < b.size && b.at(at) != 0xFF) at++
                while (b.at(at) == 0xFF) at++
                val marker = b.at(at++)
                when {
                    isFrame(marker) -> return b.be(at + 5, 2) to b.be(at + 3, 2)
                    marker == 0xDA || marker == 0xD9 -> break
                    // These have no length.
                    marker <= 0x01 || marker in 0xD0..0xD8 -> {}
                    else -> at += b.be(at, 2)
                }
            }
            return 0 to 0
        }

        /**
         * The largest picture of a HEIF or AVIF, whichever it is, by the boxes that list them: Android 16
         * opens the gain map as well. The size of one that is put together from others stands once
         * more among its own bytes, and need not be the same.
         */
        private fun heif(b: PictureBytes): PictureHeader {
            var most = 0 to 0
            fun picture(w: Int, h: Int) {
                if (PictureFrames.pixels(w, h) > PictureFrames.pixels(most.first, most.second)) most = w to h
            }
            var beside = 0L
            var at = 0L
            while (at + 8 <= b.size) {
                val claimed = b.long(at, 4)
                val length = if (claimed == 1L) b.long(at + 8, 8) else if (claimed == 0L) b.size - at else claimed
                // The platform reads no further either, and a phone's maker may put bytes of its own behind the boxes.
                if (length < (if (claimed == 1L) 16 else 8)) break
                val end = at + length.coerceAtMost(b.size - at)
                val type = b.be(at + 4, 4)
                if (type == META || type == MOOV) beside += listed(b, at + 8, end, ::picture)
                if (beside >= NEVER) return refused()
                at = end
            }
            val (w, h) = most
            return PictureHeader(w, h, FRAME, beside = beside, inside = PictureFrames.pixels(w, h))
        }

        /**
         * Gives [picture] every size from [from] to [end], wherever its box stands, so that no order
         * or nesting hides one. Returns what the platform holds for the lists: each item, for each
         * whose place is in the box of bytes beside a copy of that whole box, and a copy of a property
         * for each item that has it (Android 16, from the reading of the size on); [NEVER] when there is
         * more than this reads.
         */
        private fun listed(b: PictureBytes, from: Long, end: Long, picture: (Int, Int) -> Unit): Long {
            val composed = HashSet<Pair<Long, Int>>()
            val places = mutableListOf<Long>()
            val beside = mutableListOf<Long>()
            var longest = 0L
            var properties = 0L
            // The bytes of the lists that say which item has which property, and which items belong together.
            var owners = 0L
            var links = 0L
            var items = 0
            var type = 0
            for (at in from until end) {
                type = type shl 8 or b.at(at)
                if (type != ISPE && type != INFE && type != ILOC && type != IDAT_BOX && type != IPCO && type != IPMA && type != IREF) continue
                // After the type, or the long form of the length.
                val body = at + if (b.be(at - 7, 4) == 1) 9 else 1
                when (type) {
                    ISPE -> picture(b.side(body + 4, 4), b.side(body + 8, 4))
                    INFE -> {
                        items++
                        val wide = if (b.at(body) > 2) 4 else 2
                        val kind = b.be(body + 4 + wide + 2, 4)
                        if (kind == GRID || kind == IOVL) composed += b.long(body + 4, wide) to (if (kind == GRID) 4 else 10)
                    }
                    ILOC -> places += body
                    IDAT_BOX, IPCO, IPMA, IREF -> {
                        val claimed = b.long(at - 7, 4)
                        val last = if (claimed == 1L) at - 7 + b.long(at + 1, 8) else at - 7 + claimed
                        val size = ((if (claimed == 0L || last !in 0..end) end else last) - body).coerceAtLeast(0)
                        when (type) {
                            IDAT_BOX -> {
                                beside += body
                                longest = max(longest, size)
                            }
                            IPCO -> properties = max(properties, size)
                            IPMA -> owners += size
                            else -> links += size
                        }
                    }
                }
                if (composed.size > MAX_ITEMS || places.size > MAX_ITEMS || beside.size > MAX_ITEMS || items > MAX_LISTED) return NEVER
            }
            val named = items * ITEM + owners * properties + (owners + links) * (ITEM / 4)
            return places.fold(named) { sum, it -> (sum + placed(b, it, end, longest, composed, beside, picture)).coerceAtMost(NEVER) }
        }

        /**
         * Gives [picture] the sizes of the [composed] pictures (an id, and where in its bytes the size
         * stands), by the list of places at [from]. Returns what the platform holds for that list, with
         * a copy of [longest] bytes for each item in the box beside.
         */
        private fun placed(
            b: PictureBytes,
            from: Long,
            end: Long,
            longest: Long,
            composed: Set<Pair<Long, Int>>,
            beside: List<Long>,
            picture: (Int, Int) -> Unit,
        ): Long {
            val version = b.at(from)
            val sizes = b.be(from + 4, 2)
            val offset = sizes shr 12
            val length = sizes shr 8 and 0xF
            val base = sizes shr 4 and 0xF
            val index = if (version > 0) sizes and 0xF else 0
            val wide = if (version > 1) 4 else 2
            if (listOf(offset, length, base, index).any { it != 0 && it != 4 && it != 8 }) return NEVER
            var at = from + 6 + wide
            var left = b.long(from + 6, wide)
            if (left > MAX_LISTED) return NEVER
            var held = 0L
            var reads = 0
            while (left-- > 0 && at < end) {
                val id = b.long(at, wide)
                val wheres = composed.filter { it.first == id }
                at += wide
                val method = if (version > 0) b.be(at, 2) and 0xF else 0
                at += if (version > 0) 4 else 2
                val start = b.long(at, base)
                at += base
                val extents = b.be(at, 2)
                at += 2
                held += ITEM + extents * EXTENT + if (method == 1) longest else 0
                if (wheres.isNotEmpty()) {
                    if (extents != 1 || method > 1 || ++reads > MAX_ITEMS) return NEVER
                    val first = start + b.long(at + index, offset)
                    for (body in if (method == 0) listOf(first) else beside.map { it + first }) {
                        val side = if (b.at(body + 1) and 1 != 0) 4 else 2
                        for ((_, where) in wheres) picture(b.side(body + where, side), b.side(body + where + side, side))
                    }
                }
                at += extents.toLong() * (index + offset + length)
            }
            return held
        }

        /** Two bytes for each sample of each of the [parts] components, by their sampling factors from [at] on. */
        private fun coefficients(b: PictureBytes, at: Long, parts: Int, w: Int, h: Int): Long {
            val factors = List(parts) { i -> b.at(at + 3 * i + 1) and 0xFF }.map { (it shr 4) to (it and 0xF) }
            val across = factors.maxOf { it.first }.coerceAtLeast(1)
            val down = factors.maxOf { it.second }.coerceAtLeast(1)
            return factors.sumOf { (x, y) -> 2 * ((w.toLong() * x + across - 1) / across) * ((h.toLong() * y + down - 1) / down) }
        }

        /** Whether the first scan after [from] has all [parts] components; false also when none is found near. */
        private fun oneScan(b: PictureBytes, from: Long, parts: Int): Boolean {
            var at = from
            repeat(MAX_SEGMENTS) {
                if (b.at(at) != 0xFF) return false
                var fill = 0
                while (b.at(at + 1) == 0xFF) {
                    at++
                    if (++fill > MAX_FILL) return false
                }
                val marker = b.at(at + 1)
                if (marker == 0xDA) return b.at(at + 4) == parts
                // These have no length to go by, and no camera writes one here.
                if (marker <= 0x01 || marker in 0xD0..0xD9) return false
                at += 2 + b.be(at + 2, 2)
            }
            return false
        }
    }
}

/**
 * Which pictures are decoded, by their header alone and before any of their pixels. One read a
 * few rows at a time is shown up to [MAX_PIXELS] or, a JPEG, [MAX_REDUCED] (a decode cannot be
 * stopped); one that needs its whole frame in memory, or holds more besides its pixels, only when
 * that fits [limit]. The others are shown as the file they are.
 */
object PictureFrames {
    /** Of a format whose every pixel is unpacked, however small the picture is shown. */
    const val MAX_PIXELS = 100_000_000L

    /** Of a JPEG, which is shrunk while it is read: twice what the largest phone cameras take. */
    const val MAX_REDUCED = 400_000_000L

    private const val LEAST = 64L shl 20

    /** The desktop's limit for one decode. */
    private const val MOST = 256L shl 20

    /** What one decode may hold on this phone: as much as the system lets an app's own [heap] grow, which follows the phone's memory. */
    fun limit(heap: Long = Runtime.getRuntime().maxMemory()): Long = heap.coerceIn(LEAST, MOST)

    fun pixels(w: Int, h: Int): Long = (w.toLong().coerceAtLeast(0) * h.coerceAtLeast(0)).coerceAtMost(1L shl 40)

    /** The `inSampleSize` that brings the longer side of a [w]×[h] picture near [sizePx], never below it; null: not decoded. */
    fun sample(header: PictureHeader, w: Int, h: Int, sizePx: Int, limit: Long = limit()): Int? {
        if (sizePx <= 0 || !header.fits(w, h, limit)) return null
        var sample = 1
        while (max(w, h) / (sample * 2) >= sizePx) sample *= 2
        return sample
    }

    /** As [sample] by the shorter side, which fills an avatar; none with a side over [PictureRoutes.MAX_SIDE]. */
    fun avatarSample(header: PictureHeader, w: Int, h: Int, sizePx: Int, limit: Long = limit()): Int? {
        if (sizePx <= 0 || max(w, h) > PictureRoutes.MAX_SIDE || !header.fits(w, h, limit)) return null
        var sample = 1
        while (min(w, h) / (sample * 2) >= sizePx) sample *= 2
        return sample
    }
}
