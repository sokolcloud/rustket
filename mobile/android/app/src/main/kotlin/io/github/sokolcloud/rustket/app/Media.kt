package io.github.sokolcloud.rustket.app

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.io.FileNotFoundException
import java.io.IOException
import java.io.RandomAccessFile
import java.util.Locale
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.withContext

/** What a media screen shows. */
enum class MediaKind { PICTURE, VIDEO }

/**
 * A picture or a video on its own screen, over the room or thread it was opened from ([room],
 * [thread]): [url] is the file's address (a picture's `full_url`), [name] its shown name;
 * a picture's [thumb] and [box] are the timeline's, shown at once; [card] is the message it was tapped in ([LastMedia]), or
 * the file of the files list; [from]: which pictures it goes on to ([PictureRows]). Of a picture the
 * saved state keeps only its place ([SavedPicture]), of a video nothing.
 */
data class OpenMedia(
    val room: OpenRoom,
    val thread: OpenThread?,
    val kind: MediaKind,
    val url: String,
    val name: String?,
    val thumb: String? = null,
    val box: ImageBox? = null,
    val card: String? = null,
    val from: PictureFrom = PictureFrom.MESSAGES,
) {
    val serverId: String get() = room.serverId

    override fun toString(): String = "OpenMedia(kind=$kind)"
}

/** A file of account [serverId] at download address [url], shown as [name]. */
data class FileRef(val serverId: String, val url: String, val name: String?) {
    override fun toString(): String = "FileRef"
}

/** What the user does with a downloaded file (the card's menu, the viewer's and player's bars). */
enum class FileAction { OPEN, OPEN_WITH, SAVE, SHARE }

/** Where a picture, file or sound was tapped: the room screen, or a thread screen over it, or the room's files ([files]). */
data class MediaPlace(val room: OpenRoom, val thread: OpenThread?, val files: Boolean = false) {
    /**
     * Whether this place is still on screen, or under what is ([nav]): a room or thread not left
     * for good; the room's files while they are on the navigation (a sound of them stops when
     * they are left).
     */
    fun kept(nav: NavState): Boolean = when {
        files -> nav.room == room && PanelKey(room, PanelKind.FILES) in PanelRules.liveKeys(nav)
        else -> nav.room == room && (thread == null || ScreenRules.thread(nav) == thread)
    }
}

/** The type handed to another app with a file: never a text of the message. */
object FileTypes {
    const val OCTET = "application/octet-stream"

    private val TYPE = Regex("^[a-z0-9][a-z0-9!#$&^_.+-]{0,62}/[a-z0-9][a-z0-9!#$&^_.+-]{0,62}$")

    /**
     * The download's [contentType]; when that is missing or [OCTET], the type [byExtension]
     * (the platform's `MimeTypeMap`) gives for [name]'s extension; else [OCTET].
     */
    fun forOtherApp(contentType: String?, name: String?, byExtension: (String) -> String?): String {
        contentType?.lowercase(Locale.ROOT)?.takeIf { it != OCTET && TYPE.matches(it) }?.let { return it }
        val ext = extension(name) ?: return OCTET
        return byExtension(ext)?.lowercase(Locale.ROOT)?.takeIf { TYPE.matches(it) } ?: OCTET
    }

    /** [name]'s extension in lower case, as `MimeTypeMap` takes it; null without a short one. */
    fun extension(name: String?): String? {
        val dot = name?.lastIndexOf('.') ?: return null
        if (dot <= 0 || dot == name.length - 1) return null
        return name.substring(dot + 1).takeIf { e -> e.length <= 16 && e.all { it.isLetterOrDigit() } }?.lowercase(Locale.ROOT)
    }
}

/** What a tap on a file card does. */
enum class CardTap {
    /** Nothing: the card has no address. */
    NONE,

    /** Download it, then open it (a video: on its screen). */
    DOWNLOAD,

    /** Stop the download that runs. */
    CANCEL,

    /** Open the downloaded file in another app. */
    OPEN_FILE,

    /** Show the downloaded video on its screen. */
    OPEN_VIDEO,

    /** Play or pause the sound (the player downloads it first). */
    AUDIO,
}

/** How a message's picture is drawn in its place. */
enum class PictureShown { LOADING, BITMAP, FILE, FAILED }

/** What a tap on a message's picture does. */
enum class PictureTap {
    VIEWER,
    RETRY,
    NONE,

    /** A picture shown as a file in its place: what a tap on a file card does ([TapRules.card]). */
    FILE,
}

/** The file menu (the three-dot button) of a file card and of a picture shown as a file. */
object FileMenu {
    val actions: List<FileAction> = listOf(FileAction.SAVE, FileAction.SHARE, FileAction.OPEN_WITH)
}

object TapRules {
    /**
     * A file card of [kind] with download address [url] (null: none), its download [state];
     * [fileThere]: a done download's file is still on the disk.
     */
    fun card(kind: FileKind, url: String?, state: DownloadState, fileThere: Boolean): CardTap = when {
        url == null -> CardTap.NONE
        kind == FileKind.AUDIO -> CardTap.AUDIO
        state is DownloadState.Running -> CardTap.CANCEL
        state is DownloadState.Done && fileThere -> if (kind == FileKind.VIDEO) CardTap.OPEN_VIDEO else CardTap.OPEN_FILE
        else -> CardTap.DOWNLOAD
    }

    /**
     * A message's picture: loading or shown opens the viewer; a failed one is tried again (as
     * before); one shown as a file in its place (an SVG, not an image) is a file card: a tap
     * downloads it and opens it with another app, never decoded by this app.
     */
    fun picture(shown: PictureShown, hasOriginal: Boolean): PictureTap = when (shown) {
        PictureShown.LOADING, PictureShown.BITMAP -> if (hasOriginal) PictureTap.VIEWER else PictureTap.NONE
        PictureShown.FAILED -> PictureTap.RETRY
        PictureShown.FILE -> PictureTap.FILE
    }

    /**
     * What a tap on a file card of [kind] does, in words ([tap]: [card]'s answer; [phase]: the
     * sound's, null when it is not the one played); null: nothing, the card then takes no tap.
     */
    fun label(kind: FileKind, state: DownloadState, tap: CardTap, phase: AudioPhase?): LocalizedText? = when {
        tap == CardTap.NONE -> null
        state is DownloadState.Running -> text("mobile.files.cancel_download")
        tap == CardTap.AUDIO -> when (phase) {
            AudioPhase.Downloading, AudioPhase.Preparing -> text("mobile.audio.stop_loading")
            AudioPhase.Playing -> text("mobile.audio.pause")
            is AudioPhase.Failed -> if (phase.retry) text("room_render.play") else null
            AudioPhase.Paused, null -> text("room_render.play")
        }
        kind == FileKind.VIDEO -> text("room_render.play")
        else -> text("room_render.open_file")
    }

    /** Whether a tap on a card in this state stops what is loading: nothing else on it would say so. */
    fun stops(state: DownloadState, phase: AudioPhase?): Boolean =
        state is DownloadState.Running || phase == AudioPhase.Downloading || phase == AudioPhase.Preparing

    /** A pending "open when downloaded" is carried out once the download is done. */
    fun openWhenDone(pending: Boolean, state: DownloadState): Boolean = pending && state is DownloadState.Done
}

/** How the viewer treats a downloaded file, by its content type and then its bounds. */
sealed interface ViewerDecode {
    /** Not a raster picture (an SVG, a document, a picture too large): the file's actions instead. */
    data object FileActions : ViewerDecode

    /** Decode it with [sample] as `inSampleSize`. */
    data class Decode(val sample: Int) : ViewerDecode
}

object ViewerRules {
    /** The longest side the viewer decodes to. */
    const val MAX_DECODED = 4096

    /** The most bytes of a bitmap that is drawn: the system ends an app that draws one over 100 MiB. Only a 16-bit PNG gets there. */
    const val MAX_DRAWN = 96L shl 20

    /** The original the viewer downloads to decode is at most this large. */
    const val MAX_BYTES = 64L shl 20

    /**
     * The most a download of the viewer may bring: [MAX_BYTES] for the one it decodes ([action]
     * null); none for Save, Share and "Open with", which want the original whatever its size.
     */
    fun cap(action: FileAction?): Long? = if (action == null) MAX_BYTES else null

    /**
     * [contentType]'s file decoded for the viewer through [decoder]: by its type first (never an
     * SVG, never what is not a picture), then by its header ([PictureHeader.opens]) and its bounds ([plan]). One the decoder cannot
     * read, too large, or that runs out of memory is [fileOnly] (its actions); a file no longer
     * on the disk is [gone]. One that is not decoded for now is what [decoder] answers then ([ViewedPicture]).
     * Nothing of it ends the process.
     */
    suspend fun <T : Any> decode(contentType: String?, decoder: ViewerDecoder<T>, fileOnly: T, gone: T): T {
        if (!decodable(contentType)) return fileOnly
        return try {
            if (!decoder.exists()) return gone
            val header = decoder.header() ?: PictureHeader.ofType(contentType)
            if (!header.opens()) return fileOnly
            decoder.decode { w, h -> plan(contentType, w, h, header) as? ViewerDecode.Decode } ?: fileOnly
        } catch (_: FileNotFoundException) {
            gone
        } catch (_: IOException) {
            fileOnly
        } catch (_: OutOfMemoryError) {
            fileOnly
        }
    }

    /** Whether a [contentType] may go to a decoder at all ([PictureRoutes]: never an SVG, never a non-image). */
    fun decodable(contentType: String?): Boolean = PictureRoutes.of(contentType) == PictureRoute.RASTER

    /**
     * Whether it may move, by its type and by what its bytes say ([header]): played where the platform can,
     * still below. Whatever else goes by such a type is a still picture like any other.
     */
    fun moves(contentType: String?, header: PictureHeader): Boolean =
        (contentType == "image/gif" || contentType == "image/webp") && header.moving

    /**
     * What to do with a picture of [contentType] whose header claims [width]×[height] (as the
     * platform reads it) and whose bytes say [header]: one that is not within
     * [PictureFrames]' limits, or has no size at all, is not decoded; otherwise sampled down by
     * powers of two until neither side passes [MAX_DECODED].
     */
    fun plan(
        contentType: String?,
        width: Int,
        height: Int,
        header: PictureHeader = PictureHeader.ofType(contentType),
        limit: Long = PictureFrames.limit(),
    ): ViewerDecode {
        if (!decodable(contentType)) return ViewerDecode.FileActions
        if (!header.fits(width, height, limit)) return ViewerDecode.FileActions
        return ViewerDecode.Decode(sample(width, height, header.output))
    }

    /**
     * The smallest power of two that brings both sides (rounded up, as decoders do) to [MAX_DECODED]
     * or less, and a bitmap of [perPixel] bytes a pixel to [MAX_DRAWN].
     */
    fun sample(width: Int, height: Int, perPixel: Int = 4): Int {
        fun side(side: Int, s: Int) = (side.toLong() + s - 1) / s
        var s = 1
        while (side(max(width, height), s) > MAX_DECODED || side(width, s) * side(height, s) * perPixel > MAX_DRAWN) s *= 2
        return s
    }
}

/** The platform's decoder of one downloaded file for [ViewerRules.decode] (a fake in tests). */
interface ViewerDecoder<T : Any> {
    /** Whether the file is still on the disk. */
    fun exists(): Boolean

    /** What its bytes say of the memory a decode holds; null: judged by its type. */
    fun header(): PictureHeader? = null

    /** The picture decoded as [plan] says of its size (null: not decoded); null when it cannot be. */
    suspend fun decode(plan: (width: Int, height: Int) -> ViewerDecode.Decode?): T?
}

/** The bytes of a file on the disk, read a window at a time. */
class FileBytes(private val file: RandomAccessFile) : PictureBytes {
    private val window = ByteArray(64 shl 10)
    private var from = 0L
    private var held = 0

    override val size: Long = file.length()

    override fun at(at: Long): Int {
        if (at !in 0 until size) return -1
        if (at < from || at >= from + held) {
            from = at - at % window.size
            file.seek(from)
            held = 0
            while (held < window.size) {
                val n = file.read(window, held, window.size - held)
                if (n <= 0) break
                held += n
            }
            // Shorter than it was.
            if (at >= from + held) return -1
        }
        return window[(at - from).toInt()].toInt() and 0xFF
    }

    override fun marker(from: Long): Long {
        var at = from
        // Each turn has another window; -1 is the end.
        while (at(at) >= 0) {
            var i = (at - this.from).toInt()
            while (i < held && window[i] != 0xFF.toByte()) i++
            at = this.from + i
            if (i < held) return at
        }
        return size
    }

    companion object {
        fun header(path: String): PictureHeader = RandomAccessFile(path, "r").use { PictureHeader.read(FileBytes(it)) }
    }
}

/**
 * The viewer's picture over the stops of its screen: a [full]-size one is given back ([free]) when
 * the screen stops or is left, and decoded again when it is back; what was [decoded] otherwise (a
 * moving picture, "not a picture", "gone") stays. The screen draws nothing while it is stopped and
 * may draw once more before it composes again, so whoever draws reads [dropped] as it draws. A
 * repeated decode that [failed] (memory is short just then) changes nothing: the next start tries again.
 *
 * An answer with which the decode is put off changes nothing either, but for [putOff], which the screen
 * says: [later] gives what it waits for, and then it is asked again.
 */
class ViewedPicture<T : Any>(
    private val full: (T) -> Boolean,
    private val free: (T) -> Unit,
    private val failed: (T) -> Boolean = { false },
    private val later: (T) -> (suspend () -> Unit)? = { null },
) {
    /** The last answer; given back already while [dropped]. */
    var decoded by mutableStateOf<T?>(null)
        private set

    var dropped by mutableStateOf(false)
        private set

    /** No picture for now; false again while it is asked for. */
    var putOff by mutableStateOf(false)
        private set

    /** One stretch of the screen being started: [decode] when there is no picture, then until the caller's cancel. */
    suspend fun whileStarted(decode: suspend () -> T) {
        try {
            while (decoded == null || dropped) {
                val answer = decode()
                val wait = later(answer)
                if (wait != null) {
                    putOff = true
                    wait()
                    putOff = false
                    continue
                }
                if (!dropped || !failed(answer)) {
                    decoded = answer
                    dropped = false
                }
                break
            }
            awaitCancellation()
        } finally {
            putOff = false
            decoded?.takeIf { !dropped && full(it) }?.let {
                // First: nobody draws it from here on.
                dropped = true
                free(it)
            }
        }
    }
}

/**
 * When the viewer asks again for a picture that was put off: at a person's tap, or once pictures can be
 * decoded again ([available]).
 */
class ViewerRetry(private val available: Flow<Boolean>) {
    private val taps = Channel<Unit>(Channel.CONFLATED)

    /** A person tapped, and nothing was decoded for it yet. */
    @Volatile
    var asked = false
        private set

    fun tap() {
        asked = true
        taps.trySend(Unit)
    }

    /** The picture was decoded, or refused, for that tap. */
    fun ran() {
        asked = false
    }

    /** [now]: none could be decoded at all; otherwise it was this picture, and what is available already is nothing new. */
    suspend fun wait(now: Boolean) {
        val again = (if (now) available else available.dropWhile { it }).filter { it }
        merge(taps.receiveAsFlow(), again.map {}).first()
    }
}

object Decoding {
    /**
     * [decode] run on [context]: its result is returned, or, when the caller
     * was cancelled meanwhile (the screen left), handed to [free] (a bitmap recycled) instead of
     * being dropped to the garbage collector.
     */
    suspend fun <T : Any> keepOrFree(context: CoroutineContext, free: (T) -> Unit, decode: suspend () -> T): T {
        val made = AtomicReference<T?>(null)
        try {
            return withContext(context) { decode().also { made.set(it) } }
        } catch (e: CancellationException) {
            made.getAndSet(null)?.let(free)
            throw e
        }
    }
}

/** What happens to the document the system's "create document" screen made for a "Save to phone". */
enum class SaveStep {
    /** No document (the user cancelled), or the copy went through: nothing more. */
    NONE,

    /** Copy the downloaded file into it. */
    COPY,

    /** Delete the document and say the file could not be saved: never an empty file left without a word. */
    DISCARD,

    /** Leave the address alone and say the file could not be saved. */
    REFUSE,
}

object SaveRules {
    /**
     * The screen answered: [target] whether it made a document; [foreign] whether its address is
     * one of another app's provider ([PickedRules]), the only kind written to or deleted;
     * [pending] whether this process still knows which file to copy (a process death forgets it);
     * [fileThere] whether that file is still downloaded and on the disk.
     */
    fun answer(target: Boolean, foreign: Boolean, pending: Boolean, fileThere: Boolean): SaveStep = when {
        !target -> SaveStep.NONE
        !foreign -> SaveStep.REFUSE
        pending && fileThere -> SaveStep.COPY
        else -> SaveStep.DISCARD
    }

    /** After the copy: one that failed (halfway, too) leaves no partial document. */
    fun afterCopy(copied: Boolean): SaveStep = if (copied) SaveStep.NONE else SaveStep.DISCARD

    /** That the file [name] was not saved. */
    fun failed(name: String?): LocalizedText = FileNotices.named(text("mobile.files.save_failed"), name)

    /** What the user is told: that the file was saved, or that [name] was not; nothing where nothing was asked. */
    fun sentence(step: SaveStep, after: SaveStep, name: String?): LocalizedText? = when {
        after == SaveStep.DISCARD || after == SaveStep.REFUSE -> failed(name)
        step == SaveStep.COPY -> text("mobile.files.saved")
        else -> null
    }

    /**
     * Whether a document that is not kept is deleted: one the copy opened ([written]: cut or
     * half written) and one that is [empty] (the picker just made it). A file the user chose to
     * overwrite that nothing was written into stays as it was.
     */
    fun deletes(written: Boolean, empty: Boolean): Boolean = written || empty
}

/** Which picked addresses the app reads, and which it writes a saved file to. */
object PickedRules {
    /**
     * Only a `content://` address of another app: not a `file://` one, nor one of the app's own
     * provider [own] (which could name its private files), also when its authority carries a
     * user id (`content://0@<own>/…`: the resolver strips it). Compared by host, case ignored.
     */
    fun readable(scheme: String?, authority: String?, own: String): Boolean {
        if (scheme != "content") return false
        val host = authority?.substringAfterLast('@')?.substringBefore(':') ?: return false
        return host.isNotEmpty() && !host.equals(own, ignoreCase = true)
    }
}

/**
 * A zoom of the viewer: [scale] times the fitted size, moved by [x], [y] (pixels, from the
 * centre, as a graphics layer's translation with its origin at the centre).
 */
data class Zoom(val scale: Float = 1f, val x: Float = 0f, val y: Float = 0f) {
    val zoomed: Boolean get() = scale > 1.001f
}

/** What a key does to the viewer's picture. */
enum class ViewerKey { IN, OUT, LEFT, RIGHT, UP, DOWN }

/** The viewer's zoom arithmetic: pinch from the fitted size up to [MAX]×, a double tap to [DOUBLE]×, the pan inside the edges. */
object ZoomRules {
    const val MAX = 8f
    const val DOUBLE = 2.5f

    /** One press of + or −. */
    const val STEP = 0.5f

    /** The picture of [w]×[h] fitted into a box of [boxW]×[boxH] (never grown past the box), as width and height. */
    fun fitted(w: Float, h: Float, boxW: Float, boxH: Float): Pair<Float, Float> {
        if (w <= 0f || h <= 0f || boxW <= 0f || boxH <= 0f) return 0f to 0f
        val s = min(boxW / w, boxH / h)
        return w * s to h * s
    }

    /** The furthest a picture of fitted size [fitW]×[fitH] at [scale] may move from the centre, per axis. */
    fun limits(scale: Float, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Pair<Float, Float> =
        max(0f, (fitW * scale - boxW) / 2f) to max(0f, (fitH * scale - boxH) / 2f)

    /** [z] moved back inside the edges: no empty band beside a picture wider than the box, a smaller one centred. */
    fun clamp(z: Zoom, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Zoom {
        val (lx, ly) = limits(z.scale, fitW, fitH, boxW, boxH)
        // + 0f: no negative zero.
        return z.copy(x = z.x.coerceIn(-lx, lx) + 0f, y = z.y.coerceIn(-ly, ly) + 0f)
    }

    /**
     * A pinch and pan: [factor] around the fingers' centre ([cx], [cy], in the box's pixels from
     * its top left), then moved by [panX], [panY]; the scale stays within 1 and [MAX] and the
     * picture inside its edges.
     */
    fun gesture(
        z: Zoom,
        factor: Float,
        panX: Float,
        panY: Float,
        cx: Float,
        cy: Float,
        fitW: Float,
        fitH: Float,
        boxW: Float,
        boxH: Float,
    ): Zoom {
        val scale = (z.scale * factor).coerceIn(1f, MAX)
        val k = scale / z.scale
        // The point under the fingers stays under them: q - c = k * (q - c - t) + t'.
        val qx = cx - boxW / 2f
        val qy = cy - boxH / 2f
        val x = qx - k * (qx - z.x) + panX
        val y = qy - k * (qy - z.y) + panY
        return clamp(Zoom(scale, x, y), fitW, fitH, boxW, boxH)
    }

    /** A double tap at [cx], [cy]: back to the fitted size when zoomed, else [DOUBLE]× around the tap. */
    fun doubleTap(z: Zoom, cx: Float, cy: Float, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Zoom {
        if (z.zoomed) return Zoom()
        return gesture(Zoom(), DOUBLE, 0f, 0f, cx, cy, fitW, fitH, boxW, boxH)
    }

    /** [by] more (or less) zoom around the middle of the box, between fitted and [MAX]. */
    fun step(z: Zoom, by: Float, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Zoom =
        gesture(z, (z.scale + by) / z.scale, 0f, 0f, boxW / 2f, boxH / 2f, fitW, fitH, boxW, boxH)

    /**
     * Half a box further to the [side] named, whose part of the picture comes into view (the
     * picture itself moves the other way); null when there is no more of it on that side.
     */
    fun move(z: Zoom, side: ViewerKey, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Zoom? {
        val (dx, dy) = when (side) {
            ViewerKey.LEFT -> boxW / 2f to 0f
            ViewerKey.RIGHT -> -boxW / 2f to 0f
            ViewerKey.UP -> 0f to boxH / 2f
            ViewerKey.DOWN -> 0f to -boxH / 2f
            ViewerKey.IN, ViewerKey.OUT -> return null
        }
        if (!z.zoomed) return null
        return clamp(z.copy(x = z.x + dx, y = z.y + dy), fitW, fitH, boxW, boxH).takeIf { it != z }
    }

    /** What [key] makes of [z]; null: not taken (an arrow while nothing is zoomed, which moves the focus). */
    fun key(z: Zoom, key: ViewerKey, fitW: Float, fitH: Float, boxW: Float, boxH: Float): Zoom? = when (key) {
        ViewerKey.IN -> step(z, STEP, fitW, fitH, boxW, boxH)
        ViewerKey.OUT -> step(z, -STEP, fitW, fitH, boxW, boxH)
        else -> if (z.zoomed) move(z, key, fitW, fitH, boxW, boxH) ?: z else null
    }

    /** The zoom as it is said: to a half. */
    fun times(scale: Float): Double = (scale * 2f).roundToInt() / 2.0
}
