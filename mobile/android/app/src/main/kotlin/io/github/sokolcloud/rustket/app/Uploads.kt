package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.util.UUID
import kotlin.coroutines.cancellation.CancellationException

/** Whether the composer draws the attach button. */
object AttachRules {
    /**
     * Only where the header says files may be sent ([UploadAvailability.ALLOWED]: the desktop
     * draws no upload button otherwise), the user may write ([send]; the composer is a line
     * otherwise), and no message is being edited. In a held field ([EncryptionRules.held]) it stays
     * but is off ([takesTap]).
     */
    fun shown(upload: UploadAvailability, send: SendAvailability, editing: Boolean): Boolean = !editing &&
        (takesTap(upload, send) || upload == UploadAvailability.BLOCKED && EncryptionRules.held(send))

    fun takesTap(upload: UploadAvailability, send: SendAvailability): Boolean =
        upload == UploadAvailability.ALLOWED && send == SendAvailability.Allowed
}

/** How a file sent into the room now would go, as the room's header says ([of]). */
sealed interface FileRoute {
    /** No file goes: [reason] says why. */
    data class Refused(val reason: LocalizedText) : FileRoute

    /** Encrypted on this device (`RoomEncryption.files_encrypted`). */
    data object Encrypted : FileRoute

    /** As it is, in a room that is not end-to-end encrypted: nothing to say. */
    data object Plain : FileRoute

    /** As it is, in an end-to-end encrypted room: said before a file is picked and beside each file to send. */
    data object PlainInEncryptedRoom : FileRoute

    companion object {
        /** From the header's [upload], [send] (a blocked upload's reason) and [encryption]. */
        fun of(upload: UploadAvailability, send: SendAvailability, encryption: RoomEncryption): FileRoute = when (upload) {
            UploadAvailability.OFF, UploadAvailability.OFF_IN_DIRECT_MESSAGES -> Refused(text("room_composer.upload.disabled"))
            UploadAvailability.BLOCKED -> Refused(SendText.blocked(send) ?: text("mobile.refusal.room_not_writable"))
            UploadAvailability.ENCRYPTED -> Refused(text("e2e.files_unencrypted_refused"))
            UploadAvailability.ALLOWED -> when {
                encryption.filesEncrypted -> Encrypted
                encryption.encrypted || EncryptionRules.unencrypted(encryption.sending) -> PlainInEncryptedRoom
                else -> Plain
            }
        }

        fun of(header: RoomHeader): FileRoute = of(header.upload, header.send, header.encryption)

        /**
         * What Send says yes to: the open question ([why]), or this file going out readable
         * although the room is encrypted. Null: a plain "Send". Where it is not null the button
         * says "Send unencrypted", counts a tap only once it was in sight ([QuestionArming],
         * anew for another value), and it alone sends with `FileOptions.readable`.
         */
        fun agreedBySend(route: FileRoute?, why: UnencryptedReason?): Any? =
            why ?: PlainInEncryptedRoom.takeIf { route == it }

        /**
         * `FileOptions.readable` of that button, [why] the question it answers, [sending] the
         * room's: only where the room is encrypted all the same. A yes to a switched-off encryption
         * ends when that is back, the one given now and the one given before ([SendEncryption.AGREED]).
         */
        fun readableBySend(why: UnencryptedReason?, sending: SendEncryption?): Boolean =
            if (why == null) sending != SendEncryption.AGREED else why == UnencryptedReason.NO_KEY

        /** The line where the person chooses to attach and beside each file of the send sheet: only a file that goes unencrypted in an encrypted room. */
        fun warning(route: FileRoute?): LocalizedText? =
            if (route == PlainInEncryptedRoom) text("mobile.e2e.files_unencrypted") else null

        /** The warning beside one file of the send sheet: every file a Send may still send (a staged copy, or one being made), also under a refusal's line. */
        fun lineWarning(route: FileRoute?, item: SheetItem): LocalizedText? =
            warning(route)?.takeIf { item.copy != null || item.copying }

        /** The send sheet's line over its files: the refusal when the room takes no file now (the header changed under it). */
        fun sheetRefusal(route: FileRoute?): LocalizedText? = (route as? Refused)?.reason
    }
}

/** What is wrong with a file to send: a sentence, or "too large" with the limit in the user's units (drawn by the screen). */
sealed interface FileProblem {
    data class Said(val text: LocalizedText) : FileProblem

    /** Over the server's limit of [maxBytes]. */
    data class TooLarge(val maxBytes: Long) : FileProblem

    /** The sentence, with [sizeText] writing a size in the user's units. */
    fun sentence(sizeText: (Long) -> String): LocalizedText = when (this) {
        is Said -> text
        is TooLarge -> text("room_composer.upload.too_large", "max" to sizeText(maxBytes))
    }
}

/** The sentences of sending a file. */
object UploadText {
    /** A file that could not be read (a picked document, a staged copy gone). */
    fun unreadable(): FileProblem = FileProblem.Said(text("mobile.send_files.read_failed"))

    /**
     * Why `send_file` refused, or why an upload failed ([UploadState.Failed]): over the limit
     * with the limit when the header names it ([maxBytes]); a file that is not readable any
     * more ([ErrorKind.InvalidArgument]); a file accepted encrypted that could no longer be
     * encrypted ([ErrorKind.EncryptionRequired]: it never goes plain, a retry sends it encrypted
     * or fails again); otherwise as a message's send ([SendText.failure]).
     */
    fun of(error: ErrorInfo, send: SendAvailability?, maxBytes: Long?): FileProblem {
        val kind = error.kind
        return when {
            kind is ErrorKind.Refused && kind.refusal == Refusal.FILE_TOO_LARGE && maxBytes != null -> FileProblem.TooLarge(maxBytes)
            kind == ErrorKind.InvalidArgument -> unreadable()
            kind == ErrorKind.EncryptionRequired -> FileProblem.Said(notEncryptable())
            else -> FileProblem.Said(SendText.failure(error, send))
        }
    }

    /** A file accepted encrypted was not sent: it could no longer be encrypted. */
    fun notEncryptable(): LocalizedText = text("mobile.e2e.file_not_encrypted")

    /**
     * Why "Retry" or "Cancel" of an upload was refused: as a message's send, but a file that could
     * no longer be encrypted says so. [asks]: only the question stops it ([UploadRow.asks]).
     */
    fun callRefusal(e: FfiException, send: SendAvailability?, asks: Boolean = false): LocalizedText =
        if (e is FfiException.EncryptionRequired && !asks) notEncryptable() else SendText.failure(e, send)

    /** Whether a refusal of `send_file` is about the message's text, not the file: the text then waits in its field. */
    fun aboutText(error: ErrorInfo): Boolean {
        val kind = error.kind
        return kind is ErrorKind.MessageTooLong || kind is ErrorKind.Refused && kind.refusal == Refusal.COMMAND_NOT_SENT
    }
}

/** The kind of a file to send, for its mark and whether a small picture is drawn. */
enum class SendKind { IMAGE, VIDEO, AUDIO, OTHER }

/** What the system says about a picked item; none of it is trusted. */
class PickedMeta(val displayName: String?, val type: String?, val size: Long?) {
    override fun toString(): String = "PickedMeta(size=$size)"
}

/** One item the user picked (a photo, a document): what its provider says, and its bytes. Read off the main thread. */
interface PickedItem {
    fun describe(): PickedMeta

    /** Its bytes; throws [IOException] (or [SecurityException]) when they cannot be read. */
    fun open(): InputStream

    /** It goes out as it is: the person chose a file. Of a photo or video the place where it was taken goes ([PhotoPlace]). */
    val asIs: Boolean get() = false

    /** The sheet that took it does not want it any more, maybe before it began to copy. */
    fun left() = Unit
}

/** A picked item copied into the app's outgoing directory, ready to send. */
class StagedCopy(val file: File, val name: String, val mime: String?, val size: Long) {
    /** The sides of a picture as it is shown, once its small picture was made ([Staging.sides]): the members of an encrypted room get them. */
    @Volatile
    var sides: Pair<Int, Int>? = null

    /** The copy's own directory (`outgoing/<random>`), removed as a whole. */
    val dir: File get() = file.parentFile ?: file

    override fun toString(): String = "StagedCopy(size=$size)"
}

/** A copy that passed the limit of [maxBytes] (or a size known to): refused, nothing kept. [name]: the item's, once known. */
class TooLargeException(val maxBytes: Long, val name: String? = null) : IOException("too large")

/** An item whose bytes could not be read (its provider failed or refused): [name] is the one it would have been sent under. */
class UnreadableException(val name: String, cause: Throwable) : IOException("unreadable", cause)

/**
 * The rules for staging a picked item: its name and type from what the system says (never
 * trusted: a name with separators, `..`, control characters or of any length; a type of any
 * shape), the limit, and the copy into `<outgoing>/<random>/<name>`, which never writes
 * anywhere else nor more than the limit.
 */
object Staging {
    /** At most this many items are taken from one pick. */
    const val MAX_PICKED = 10

    /** The most a copy writes when the server names no limit. */
    const val HARD_CAP = 2L shl 30

    /** A file name's most UTF-8 bytes (the facade cleans the name it sends and cuts it to 200 characters). */
    const val MAX_NAME_BYTES = 200

    /** The start of the name of a directory that holds a picture for `set_avatar` (one call's copy, never an upload's). */
    const val AVATAR_PREFIX = "avatar-"

    /** The start of the name of a directory that holds a file another app shared ([Shared]). */
    const val SHARE_PREFIX = "share-"

    private const val MAX_EXTENSION = 16
    private val TYPE = Regex("^[a-z0-9][a-z0-9!#$&^_.+-]{0,62}/[a-z0-9][a-z0-9!#$&^_.+-]{0,62}$")
    private val EXTENSION = Regex("^[A-Za-z0-9]{1,$MAX_EXTENSION}$")

    /** The type to pass on: a well-formed one, lower case, without parameters; null for none or `application/octet-stream` (the facade then goes by the name's extension). */
    fun mime(type: String?): String? {
        val t = type?.substringBefore(';')?.trim()?.lowercase() ?: return null
        if (t.length > 127 || !TYPE.matches(t) || t == "application/octet-stream") return null
        return t
    }

    fun kind(mime: String?): SendKind = when {
        mime == null -> SendKind.OTHER
        mime.startsWith("image/") -> SendKind.IMAGE
        mime.startsWith("video/") -> SendKind.VIDEO
        mime.startsWith("audio/") -> SendKind.AUDIO
        else -> SendKind.OTHER
    }

    /** A picture whose file says [width]×[height], turned when its small picture ([shownWidth]×[shownHeight]) stands the other way. */
    fun sides(width: Int, height: Int, shownWidth: Int, shownHeight: Int): Pair<Int, Int> {
        val turned = if (width > height) shownWidth < shownHeight else width < height && shownWidth > shownHeight
        return if (turned) height to width else width to height
    }

    /** Whether a small picture of a file of [mime] may be decoded ([PictureRoutes]: never an SVG). */
    fun thumbnail(mime: String?): Boolean = mime != null && mime.startsWith("image/") && PictureRoutes.of(mime) == PictureRoute.RASTER

    /**
     * The name a picked item is staged and sent under: the last part of [display] (after any
     * `/` or `\`), without control and direction characters, trimmed, at most [MAX_NAME_BYTES]
     * bytes with its extension kept; a missing or empty one (or `.`, `..`) becomes one from the
     * type ("image.jpg"; [extensionOf] gives a type's extension).
     */
    fun name(display: String?, mime: String?, extensionOf: (String) -> String?): String {
        val last = display.orEmpty().substringAfterLast('/').substringAfterLast('\\')
        val clean = buildString {
            var i = 0
            while (i < last.length) {
                val cp = last.codePointAt(i)
                i += Character.charCount(cp)
                if (Character.isISOControl(cp) || Character.getType(cp) == Character.FORMAT.toInt()) continue
                appendCodePoint(cp)
            }
        }.trim()
        if (clean.isEmpty() || clean.all { it == '.' }) return fallback(mime, extensionOf)
        return fit(clean)
    }

    private fun fallback(mime: String?, extensionOf: (String) -> String?): String {
        val base = when (kind(mime)) {
            SendKind.IMAGE -> "image"
            SendKind.VIDEO -> "video"
            SendKind.AUDIO -> "audio"
            SendKind.OTHER -> "file"
        }
        val ext = mime?.let(extensionOf)?.takeIf { EXTENSION.matches(it) }
        return if (ext != null) "$base.${ext.lowercase()}" else base
    }

    /** [name] cut to [MAX_NAME_BYTES] UTF-8 bytes, a short extension kept, never between a surrogate pair. */
    private fun fit(name: String): String {
        if (name.toByteArray(Charsets.UTF_8).size <= MAX_NAME_BYTES) return name
        val dot = name.lastIndexOf('.')
        val ext = if (dot > 0 && EXTENSION.matches(name.substring(dot + 1))) name.substring(dot) else ""
        val budget = MAX_NAME_BYTES - ext.length
        val base = StringBuilder()
        var used = 0
        var i = 0
        val stem = name.substring(0, name.length - ext.length)
        while (i < stem.length) {
            val cp = stem.codePointAt(i)
            val bytes = String(Character.toChars(cp)).toByteArray(Charsets.UTF_8).size
            if (used + bytes > budget) break
            base.appendCodePoint(cp)
            used += bytes
            i += Character.charCount(cp)
        }
        return base.toString().trim().ifEmpty { "file" } + ext
    }

    /** The most a copy may write: the server's limit ([maxBytes]) when it names one, never more than [HARD_CAP]. */
    fun limit(maxBytes: Long?): Long = maxBytes?.takeIf { it >= 0 }?.coerceAtMost(HARD_CAP) ?: HARD_CAP

    /** Whether a size the system claims ([size]) is already over [maxBytes]: refused before any copy. */
    fun tooLarge(size: Long?, maxBytes: Long?): Boolean = size != null && maxBytes != null && maxBytes >= 0 && size > maxBytes

    /** A new directory of its own under [root] (`<root>/<prefix><random>`). */
    fun newDir(root: File, prefix: String = ""): File {
        if (!root.isDirectory && !root.mkdirs() && !root.isDirectory) throw IOException("no outgoing directory")
        repeat(4) {
            val dir = File(root, prefix + UUID.randomUUID().toString())
            if (dir.mkdir()) return dir
        }
        throw IOException("no staging directory")
    }

    /** [name] inside [dir], checked to be a direct child of it. */
    fun fileIn(dir: File, name: String): File {
        val file = File(dir, name)
        if (file.canonicalFile.parentFile != dir.canonicalFile) throw IOException("bad name")
        return file
    }

    /**
     * Copies [input] into `<root>/<random>/<name>` and returns the file, writing at most
     * [limit] bytes: one more byte stops the copy, removes it and throws [TooLargeException]
     * with [reportedMax] (the server's limit). [active] false (the item removed, the room left)
     * stops it and removes it too. Any failure removes what was written. [input] is closed.
     * [prefix]: the start of the directory's name.
     */
    fun copy(root: File, name: String, input: InputStream, limit: Long, reportedMax: Long, active: () -> Boolean): File =
        copy(root, name, input, limit, reportedMax, active, prefix = "")

    fun copy(root: File, name: String, input: InputStream, limit: Long, reportedMax: Long, active: () -> Boolean, prefix: String): File = input.use { from ->
        val dir = newDir(root, prefix)
        try {
            val file = fileIn(dir, name)
            run {
                FileOutputStream(file).use { out ->
                    val buf = ByteArray(64 * 1024)
                    var total = 0L
                    while (true) {
                        if (!active()) throw CancellationException("staging stopped")
                        val want = minOf(buf.size.toLong(), limit - total + 1).toInt()
                        val n = from.read(buf, 0, want)
                        if (n < 0) break
                        total += n
                        if (total > limit) throw TooLargeException(reportedMax, name)
                        out.write(buf, 0, n)
                    }
                }
            }
            file
        } catch (e: Throwable) {
            dir.deleteRecursively()
            throw e
        }
    }

    /**
     * Stages [item] (off the main thread): what its provider says, refused before the copy when
     * its claimed size is over [maxBytes], then copied with the limit ([limit]), a photo or video
     * without its place ([PickedItem.asIs]). Throws [TooLargeException] (with the item's name), [UnreadableException] for what fails once its
     * name is known (any failure of its provider, a runtime one too), what [PickedItem.describe]
     * throws, or a cancellation; nothing stays then. [prefix]: the start of the copy's directory name.
     */
    fun stage(root: File, item: PickedItem, maxBytes: Long?, extensionOf: (String) -> String?, active: () -> Boolean): StagedCopy =
        stage(root, item, maxBytes, extensionOf, active, prefix = "")

    fun stage(root: File, item: PickedItem, maxBytes: Long?, extensionOf: (String) -> String?, active: () -> Boolean, prefix: String): StagedCopy {
        val meta = item.describe()
        val mime = mime(meta.type)
        val name = name(meta.displayName, mime, extensionOf)
        val limit = limit(maxBytes)
        if (tooLarge(meta.size, maxBytes)) throw TooLargeException(maxBytes ?: limit, name)
        val file = try {
            copy(root, name, item.open(), limit, maxBytes ?: limit, active, prefix).also { if (!item.asIs) withoutPlace(it) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: TooLargeException) {
            throw e
        } catch (e: IOException) {
            throw UnreadableException(name, e)
        } catch (e: SecurityException) {
            throw UnreadableException(name, e)
        } catch (e: RuntimeException) {
            throw UnreadableException(name, e)
        }
        return StagedCopy(file, name, mime, file.length())
    }

    /** Takes the place out of the copy [file]; one that cannot be read again for it does not stay. */
    fun withoutPlace(file: File) {
        try {
            PhotoPlace.remove(file)
        } catch (e: IOException) {
            file.parentFile?.deleteRecursively()
            throw e
        }
    }

    /**
     * Removes what is under [root] that is not in [keep] (directories of uploads still listed,
     * by path) and was last changed more than [maxAgeMs] before [nowMs]: the copies an earlier
     * process left. An avatar's copy ([AVATAR_PREFIX]) and a shared file's ([SHARE_PREFIX]) last
     * changed before [avatarsBefore] (this process's start) go whatever their age: no upload of this
     * process lists them, and what they were made for has ended. Returns how many went.
     */
    fun sweep(root: File, keep: Set<File>, nowMs: Long, maxAgeMs: Long = DAY_MS, avatarsBefore: Long = Long.MIN_VALUE): Int {
        val kept = keep.mapTo(HashSet()) { it.absoluteFile }
        var removed = 0
        for (child in root.listFiles().orEmpty()) {
            if (child.absoluteFile in kept) continue
            val newest = maxOf(child.lastModified(), child.listFiles()?.maxOfOrNull { it.lastModified() } ?: 0L)
            val earlier = (child.name.startsWith(AVATAR_PREFIX) || child.name.startsWith(SHARE_PREFIX)) && newest < avatarsBefore
            if (!earlier && nowMs - newest <= maxAgeMs) continue
            if (child.deleteRecursively()) removed++
        }
        return removed
    }

    /** Removes the directories [names] under [root], but those in [keep] (as in [sweep]). Returns how many went. */
    fun sweepNamed(root: File, names: Set<String>, keep: Set<File>): Int {
        val kept = keep.mapTo(HashSet()) { it.absoluteFile }
        return names.map { File(root, it) }.count { it.absoluteFile !in kept && it.exists() && it.deleteRecursively() }
    }

    const val DAY_MS = 24L * 60 * 60 * 1000
}

/** A room ([tmid] null) or a thread whose uploads a handle lists. */
data class UploadPlace(val rid: String, val tmid: String?)

/**
 * The staged copies of an account's uploads, by upload id: a copy is deleted once its row has
 * left the list of its room or thread (sent, cancelled, discarded, gone with the room) and
 * never before (a retry reads it again), and all of them at a sign-out (the facade drops the
 * uploads).
 *
 * Whether a row left is judged on the facade's list as last published (`Room.uploads()`), read
 * after a [mark] taken when a handle's list arrives: it holds every row registered before the
 * mark that is still there (`send_file` published its row before it answered the id), so a
 * copy registered before the mark and absent from it is gone. A list delivered late, or
 * conflated away, cannot delete a copy that is still listed.
 */
class StagedFiles(private val remove: (File) -> Unit) {
    private class Entry(val dir: File, val place: UploadPlace, val since: Long)

    private val entries = HashMap<String, Entry>()
    private var seq = 0L

    /** Taken before the facade's list is read: only copies registered up to here are judged by it. */
    @Synchronized
    fun mark(): Long = seq

    /** `send_file` answered [id] for the copy in [dir] of [place]. */
    @Synchronized
    fun sent(id: String, place: UploadPlace, dir: File) {
        entries[id] = Entry(dir, place, ++seq)
    }

    /** The facade's list of [place], read after [mark], holds [ids]: the copies of rows that left go. */
    fun listed(place: UploadPlace, mark: Long, ids: Collection<String>) {
        val gone = synchronized(this) {
            val out = ArrayList<File>()
            val it = entries.entries.iterator()
            while (it.hasNext()) {
                val (id, e) = it.next()
                if (e.place != place || id in ids || e.since > mark) continue
                it.remove()
                out += e.dir
            }
            out
        }
        gone.forEach(remove)
    }

    /** Every copy goes (a sign-out, the account removed: the facade dropped the uploads). */
    fun dropAll() {
        val all = synchronized(this) { entries.values.map { it.dir }.also { entries.clear() } }
        all.forEach(remove)
    }

    /** The directories of the copies still registered. */
    @Synchronized
    fun dirs(): Set<File> = entries.values.mapTo(HashSet()) { it.dir }

    /** Whether the copy of upload [id] is still kept (for tests). */
    @Synchronized
    internal fun holds(id: String): Boolean = id in entries
}

/** One line of the uploads strip. */
data class UploadLine(
    val id: String,
    val name: String,
    val size: Long,
    /** 0 to 1 while uploading with a size; null while waiting (an indeterminate bar). */
    val progress: Float?,
    /** Waiting for its turn. */
    val waiting: Boolean,
    /** Failed: why; it offers Retry and Discard. Null otherwise (it offers Cancel). */
    val failed: FileProblem?,
    /** Behind [failed]: it may have been sent all the same. */
    val maybe: LocalizedText? = null,
) {
    override fun toString(): String = "UploadLine(id=$id, waiting=$waiting, failed=${failed != null})"
}

/** The uploads strip from the facade's list, as it says, nothing before it does. */
object UploadStrip {
    fun lines(rows: List<UploadRow>?, send: SendAvailability?, maxBytes: Long?): List<UploadLine> =
        rows.orEmpty().map { row ->
            val size = row.size.toSafeLong()
            when (val s = row.state) {
                UploadState.Waiting -> UploadLine(row.id, row.name, size, null, waiting = true, failed = null)
                UploadState.Uploading -> UploadLine(
                    row.id,
                    row.name,
                    size,
                    if (size > 0) (row.sent.toSafeLong().toFloat() / size).coerceIn(0f, 1f) else null,
                    waiting = false,
                    failed = null,
                )
                is UploadState.Failed -> UploadLine(
                    row.id,
                    row.name,
                    size,
                    null,
                    waiting = false,
                    failed = if (row.asks) FileProblem.Said(text("cache.waiting_ask")) else UploadText.of(s.error, send, maxBytes),
                    maybe = if (row.maybeSent) text("room_composer.upload.maybe_there") else null,
                )
            }
        }
}

/** The words of the notifications about files being sent: numbers only. */
object UploadTexts {
    fun sending(count: Int): LocalizedText = text("mobile.uploads.sending", "count" to count)

    /** [count] null: a process died while it sent, how it ended is not known. */
    fun failed(count: Int?): LocalizedText =
        if (count != null) text("mobile.uploads.not_sent", "count" to count) else text("mobile.uploads.maybe_not_sent")

    /**
     * The files that the end of an earlier process cut off, in one sentence; null for none. The
     * message of one may have been posted all the same just then. A file's name only where the
     * facade gives it, the rooms by their names, the first [CUT_ROOMS] of them.
     */
    fun cut(files: List<CutUpload>): LocalizedText? {
        val rooms = files.mapNotNull { it.roomName }.distinct()
        val one = files.singleOrNull()
        val name = one?.file
        return when {
            files.isEmpty() -> null
            rooms.isEmpty() -> text("mobile.uploads.cut_unknown", "count" to files.size)
            name != null -> text("mobile.uploads.cut_file", "file" to name, "room" to rooms.first())
            else -> {
                val named = rooms.take(CUT_ROOMS).joinToString(", ") + if (rooms.size > CUT_ROOMS) ", …" else ""
                text("mobile.uploads.cut", "count" to files.size, "rooms" to named)
            }
        }
    }

    private const val CUT_ROOMS = 3
}
