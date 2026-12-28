package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.io.File
import java.io.IOException
import java.io.InputStream
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * What another app handed over ([ShareRules.read]): the message, whether it was [cut], the files the
 * app may read, how many of them were beyond [Staging.MAX_PICKED], whether an address was [refused] and whether the
 * title in front of the message lost its end ([titleCut]).
 */
class SharedContent<F>(
    val text: String?,
    val cut: Boolean,
    val files: List<F>,
    val beyond: Int,
    val refused: Boolean,
    val titleCut: Boolean = false,
) {
    val isEmpty: Boolean get() = text == null && files.isEmpty()

    fun <T> map(change: (F) -> T): SharedContent<T> = SharedContent(text, cut, files.map(change), beyond, refused, titleCut)

    // Another app's text: never in a log line through toString.
    override fun toString(): String = "SharedContent(files=${files.size}, cut=$cut)"
}

/** The rules of the way in from other apps' "Share" (`ShareActivity`). */
object ShareRules {
    const val SEND = "android.intent.action.SEND"
    const val SEND_MULTIPLE = "android.intent.action.SEND_MULTIPLE"
    const val EXTRA_TEXT = "android.intent.extra.TEXT"
    const val EXTRA_SUBJECT = "android.intent.extra.SUBJECT"
    const val EXTRA_STREAM = "android.intent.extra.STREAM"

    /** The longest text taken (UTF-16 units): what the composer's draft keeps whole over the activity's end. */
    const val MAX_TEXT = DraftRules.MAX_SAVED

    /** The room on the disk that the copies of one share leave free. */
    const val KEEP_FREE = 256L shl 20

    /** The longest title of a shared page or note that is taken. */
    const val MAX_SUBJECT = 1_000

    /** Whether the intent shares something now: not one of an activity made again ([restored]) or replayed from Recents. */
    fun takes(action: String?, flags: Int, restored: Boolean): Boolean =
        (action == SEND || action == SEND_MULTIPLE) && !restored && flags and LinkGate.FLAG_FROM_HISTORY == 0

    /**
     * The content of an intent whose extras [extra] reads, of any type and none trusted: [address]
     * gives an address for a value that is one, [readable] says whether the app may read it.
     */
    fun <F : Any> read(extra: (String) -> Any?, address: (Any?) -> F?, readable: (F) -> Boolean): SharedContent<F> {
        // Cut before one is searched in the other: another app may send any length.
        val words = words(extra(EXTRA_TEXT))
        val body = words?.let { cut(it, MAX_TEXT) }
        val subject = words(extra(EXTRA_SUBJECT))
        val title = subject?.let { cut(it, MAX_SUBJECT) }
        val whole = message(body, title)
        val text = whole?.let { cut(it, MAX_TEXT) }
        val named = values(extra(EXTRA_STREAM)).mapNotNull(address).distinct()
        val files = named.filter(readable)
        return SharedContent(
            text,
            cut = text != whole || body != words,
            files = files.take(Staging.MAX_PICKED),
            beyond = (files.size - Staging.MAX_PICKED).coerceAtLeast(0),
            refused = files.size < named.size,
            titleCut = title != subject && !holds(body, subject.orEmpty(), title.orEmpty()),
        )
    }

    /** Whether the [text] has the whole [subject] where it has its beginning, the [title]. */
    private fun holds(text: String?, subject: String, title: String): Boolean {
        val at = text?.indexOf(title) ?: -1
        return at >= 0 && text!!.startsWith(subject, at)
    }

    private fun values(value: Any?): List<Any?> = if (value is List<*>) value else listOf(value)

    /** Styled text as plain; a list's texts as lines; null for anything else. */
    private fun words(value: Any?): String? =
        values(value).filterIsInstance<CharSequence>().joinToString("\n") { it.toString() }.trim().takeIf { it.isNotEmpty() }

    /** [text] with the [subject] as its first line, unless the text holds it already. */
    fun message(text: String?, subject: String?): String? {
        val title = subject?.split(LINES)?.filter { it.isNotBlank() }?.joinToString(" ") { it.trim() }?.takeIf { it.isNotEmpty() }
        return when {
            text == null -> title
            title == null || title in text -> text
            else -> "$title\n$text"
        }
    }

    private fun cut(text: String, max: Int): String {
        if (text.length <= max) return text
        return text.substring(0, if (Character.isHighSurrogate(text[max - 1])) max - 1 else max)
    }

    /**
     * [shared] behind the text that is there ([before]), on a line of its own. Where it is the start
     * of the message and would be read as a slash command, a character of no width stands before it: the
     * person did not type a command.
     */
    fun behind(before: String, shared: String): String = when {
        before.isNotBlank() -> before.trimEnd('\n') + "\n" + shared
        COMMAND.containsMatchIn(shared) -> NO_COMMAND + shared
        else -> shared
    }

    /** Whether [authority] is a provider of this app ([packageName]): its own name or one that begins with it, as `PickedRules` compares them. */
    fun own(authority: String?, packageName: String): Boolean {
        val host = authority?.substringAfterLast('@')?.substringBefore(':') ?: return true
        return host.equals(packageName, ignoreCase = true) || host.startsWith("$packageName.", ignoreCase = true)
    }

    /** The most the next copy may write: [taken] by the share's others, [usable] left on the disk. */
    fun limit(taken: Long, usable: Long): Long = minOf(Staging.HARD_CAP - taken, usable - KEEP_FREE).coerceAtLeast(0)

    fun signedIn(phase: AccountPhase): Boolean = phase == AccountPhase.SignedIn || phase == AccountPhase.Suspended

    fun title(): LocalizedText = text("mobile.share_in.title")

    /** Nobody is signed in, or the [terms] are not accepted: nothing is kept, so it has to be shared again. */
    fun again(terms: Boolean = false): LocalizedText = text(if (terms) "mobile.share_in.terms" else "mobile.share_in.again")

    /** What the person is told of [content] that was not taken as it came. */
    fun notices(content: SharedContent<*>): List<LocalizedText> = listOfNotNull(
        text("mobile.share_in.cut").takeIf { content.cut },
        text("mobile.share_in.title_cut").takeIf { content.titleCut },
        text("mobile.send_files.only_first", "count" to Staging.MAX_PICKED).takeIf { content.beyond > 0 },
        text("mobile.send_files.read_failed").takeIf { content.refused },
        text("mobile.share_in.nothing").takeIf { content.isEmpty && !content.refused },
    )

    /** `rustket_core::compose::parse_slash`, on the trimmed text. */
    private val COMMAND = Regex("""^\s*/[^\s/]+(\s|$)""")
    private val LINES = Regex("""[\r\n\u2028\u2029]+""")
    const val NO_COMMAND = "\u200B"
}

/**
 * One file of a share: copied before the room is chosen, while the other app's permission holds. The room's "Send
 * files" sheet then takes the copy as a picked item's ([take]), once; a copy nobody took is deleted ([drop]).
 */
class SharedFile(private val source: PickedItem, private val delete: (File) -> Unit) : PickedItem {
    private val ready = CompletableDeferred<Result<StagedCopy>>()
    private var dropped = false
    private var given = false

    val wanted: Boolean get() = synchronized(this) { !dropped }

    /** Copies it with [stage] within [limit]; the bytes written. */
    internal suspend fun copy(limit: Long, stage: suspend (PickedItem, Long, () -> Boolean) -> StagedCopy, active: () -> Boolean): Long {
        // Another app's provider: whatever it throws fails this file alone.
        val result = runCatching {
            if (limit == 0L) throw IOException("no room")
            stage(source, limit) { wanted && active() }
        }
        ready.complete(result)
        val copy = result.getOrNull() ?: return 0
        if (!wanted) delete(copy.dir)
        return copy.size
    }

    /** The copy, once made, within the server's limit [maxBytes] ([Staging.stage]'s errors). */
    suspend fun take(maxBytes: Long?): StagedCopy {
        val result = ready.await()
        synchronized(this) {
            if (dropped || given) throw IOException("gone")
            given = true
        }
        val copy = result.getOrElse {
            throw when (it) {
                is TooLargeException -> TooLargeException(minOf(it.maxBytes, Staging.limit(maxBytes)), it.name)
                is IOException -> it
                else -> IOException("not copied", it)
            }
        }
        if (Staging.tooLarge(copy.size, maxBytes)) {
            delete(copy.dir)
            throw TooLargeException(maxBytes ?: 0, copy.name)
        }
        return copy
    }

    fun drop() {
        synchronized(this) {
            if (dropped || given) return
            dropped = true
        }
        // One still being copied is deleted by [copy].
        if (ready.isCompleted) ready.getCompletedOrNull()?.let { delete(it.dir) } else ready.complete(Result.failure(IOException("gone")))
    }

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private fun CompletableDeferred<Result<StagedCopy>>.getCompletedOrNull(): StagedCopy? = getCompleted().getOrNull()

    override fun left() = drop()

    override fun describe(): PickedMeta = throw IOException("taken as a copy")

    override fun open(): InputStream = throw IOException("taken as a copy")

    override fun toString(): String = "SharedFile"
}

/** What waits for the choice of a room: the [text] and the [files], in memory and in the staging place only. */
class Shared(
    val text: String?,
    val files: List<SharedFile>,
    /** It was shared from an app that runs in the app's own task: Back on the page stays here. */
    val within: Boolean = false,
) {
    /** The page that asks for the room was shown: leaving it ends the share. */
    @Volatile
    internal var shown = false

    /** Copies the files one after the other on an I/O thread of [scope]; [usable]: the room left on the disk. */
    fun start(scope: CoroutineScope, usable: () -> Long, stage: suspend (PickedItem, Long, () -> Boolean) -> StagedCopy): Job = scope.launch(Dispatchers.IO) {
        var taken = 0L
        for (file in files) if (file.wanted) taken += file.copy(ShareRules.limit(taken, usable()), stage) { isActive }
    }

    /** Nobody wants it any more: every copy that no sheet took goes. */
    fun end() = files.forEach(SharedFile::drop)

    override fun toString(): String = "Shared(files=${files.size})"
}
