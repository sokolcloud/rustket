package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import java.io.File
import java.io.IOException
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** One file of the "Send files" sheet. */
data class SheetItem(
    val key: Long,
    /** The name it is sent under; empty while its provider has not said. */
    val name: String = "",
    val mime: String? = null,
    val size: Long? = null,
    /** The staged copy; null while copying, or when it was refused before it was copied. */
    val copy: StagedCopy? = null,
    val copying: Boolean = true,
    /** Its `send_file` call is under way. */
    val sending: Boolean = false,
    val problem: FileProblem? = null,
) {
    val kind: SendKind get() = Staging.kind(mime)

    /** How its name line reads: its name; "Preparing…" only while it is copied without one; else a neutral "File". */
    val label: SheetLabel get() = when {
        name.isNotEmpty() -> SheetLabel.NAME
        copying -> SheetLabel.PREPARING
        else -> SheetLabel.FILE
    }

    override fun toString(): String = "SheetItem(key=$key, copying=$copying, sending=$sending, problem=${problem != null})"
}

/** What a sheet item's name line says. */
enum class SheetLabel { NAME, PREPARING, FILE }

/** What the sheet shows: the files in order, the message field, whether a send is under way. */
data class SheetState(
    val items: List<SheetItem> = emptyList(),
    val text: String = "",
    val sending: Boolean = false,
    /** Why the message's text was refused (too long, a slash command); it stays in its field. */
    val textProblem: FileProblem? = null,
) {
    /** The sheet is open while it holds a file. */
    val open: Boolean get() = items.isNotEmpty()

    /** Send is possible: nothing still copying, nothing under way, at least one copy to send. */
    val canSend: Boolean get() = !sending && items.none { it.copying } && items.any { it.copy != null }

    /** Whether a gesture may close the sheet ([SheetRules.closesByGesture]). */
    val closesByGesture: Boolean get() = SheetRules.closesByGesture(sending, text)

    override fun toString(): String = "SheetState(items=$items, text=${text.length}, sending=$sending)"
}

/**
 * The "Send files" sheet of one room or thread screen (kept by its [RoomSession], so a rotation
 * keeps the list and the text). Picked items are staged off the main thread ([stage]); Send
 * calls [send] once per staged copy, in order, the text with the first one sent; a copy the
 * facade took is handed to [taken] (the account's [StagedFiles] deletes it once its row has
 * left the uploads) and leaves the sheet; a refused one stays with its sentence. A copy removed
 * from the sheet, or left in it when the sheet ends ([close]), is deleted ([delete]).
 *
 * [scope] runs the copies (ended with the session); [sendScope] runs a send, which outlives the
 * session so that a `send_file` under way is never lost (its copy is then registered or deleted).
 */
class SendSheet(
    private val scope: CoroutineScope,
    private val sendScope: CoroutineScope,
    /** Stages one picked item (off the main thread), within the server's limit [maxBytes]; [active] false stops it. */
    private val stage: suspend (item: PickedItem, maxBytes: Long?, active: () -> Boolean) -> StagedCopy,
    /** `send_file` of [copy] with the message [text] (null: none), [readable] as `FileOptions.readable`; the upload's id. Throws the facade's refusal. */
    private val send: suspend (copy: StagedCopy, text: String?, readable: Boolean) -> String,
    /** A copy the facade took as upload [id]. */
    private val taken: (id: String, copy: StagedCopy) -> Unit,
    /** The server's limit now ([io.github.sokolcloud.rustket.ffi.RoomHeader.uploadMaxBytes]) and the room's send state, for a refusal's sentence. */
    private val problemOf: (FfiException) -> FileProblem,
    private val delete: (File) -> Unit,
    private val log: (String) -> Unit,
    /** How often everything being sent was cancelled ([UploadKeeper.cancels]). */
    private val cancels: () -> Int = { 0 },
    /** Cancels upload [id], accepted after such a cancel had taken the others. */
    private val withdraw: suspend (id: String) -> Unit = {},
    /** The app is closed by the age check ([UploadKeeper.closed]): the files not handed over stay in the sheet. */
    private val appClosed: () -> Boolean = { false },
) {
    private val lock = Any()
    private val flow = MutableStateFlow(SheetState())
    private val jobs = HashMap<Long, Job>()
    private var next = 1L
    private var closed = false

    val state: StateFlow<SheetState> = flow.asStateFlow()

    /**
     * The user picked [items] (at most [Staging.MAX_PICKED] are taken); each is staged within
     * [maxBytes]. Returns how many were not taken.
     */
    fun add(items: List<PickedItem>, maxBytes: Long?): Int {
        val taken = items.take(Staging.MAX_PICKED)
        synchronized(lock) {
            if (closed) return items.size
            for (item in taken) {
                val key = next++
                flow.value = flow.value.copy(items = flow.value.items + SheetItem(key))
                // On an I/O thread, the staging included: its result always comes back here.
                val job = scope.launch(Dispatchers.IO) {
                    val result = try {
                        Result.success(stage(item, maxBytes) { isActive && present(key) })
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: TooLargeException) {
                        Result.failure(e)
                    } catch (e: IOException) {
                        Result.failure(e)
                    } catch (e: SecurityException) {
                        Result.failure(e)
                    } catch (e: RuntimeException) {
                        // Another app's provider across the binder ("Unknown URI" and the like).
                        Result.failure(e)
                    }
                    staged(key, result)
                }
                jobs[key] = job
                job.invokeOnCompletion { e ->
                    synchronized(lock) { jobs.remove(key) }
                    if (e != null) item.left()
                }
            }
        }
        return items.size - taken.size
    }

    /** A copy made elsewhere (the camera's picture in its own staging directory) joins the sheet, within [maxBytes]. */
    fun addCopy(copy: StagedCopy, maxBytes: Long?) {
        val refused = Staging.tooLarge(copy.size, maxBytes)
        val keep = synchronized(lock) {
            if (closed) return@synchronized false
            val item = SheetItem(
                next++,
                name = copy.name,
                mime = copy.mime,
                size = copy.size,
                copy = copy.takeUnless { refused },
                copying = false,
                problem = if (refused) FileProblem.TooLarge(maxBytes ?: 0) else null,
            )
            flow.value = flow.value.copy(items = flow.value.items + item)
            !refused
        }
        if (!keep) delete(copy.dir)
    }

    private fun present(key: Long): Boolean = synchronized(lock) { !closed && flow.value.items.any { it.key == key } }

    private fun staged(key: Long, result: Result<StagedCopy>) {
        val copy = result.getOrNull()
        val kept = synchronized(lock) {
            val items = flow.value.items
            val at = items.indexOfFirst { it.key == key }
            if (closed || at < 0) return@synchronized false
            val item = when (val e = result.exceptionOrNull()) {
                null -> items[at].copy(name = copy!!.name, mime = copy.mime, size = copy.size, copy = copy, copying = false)
                is TooLargeException -> items[at].copy(name = e.name.orEmpty(), copying = false, problem = FileProblem.TooLarge(e.maxBytes))
                else -> {
                    val cause = (e as? UnreadableException)?.cause ?: e
                    log("staging failed: ${cause.javaClass.simpleName}")
                    items[at].copy(name = (e as? UnreadableException)?.name.orEmpty(), copying = false, problem = UploadText.unreadable())
                }
            }
            flow.value = flow.value.copy(items = items.toMutableList().also { it[at] = item })
            true
        }
        // Removed (or the sheet ended) while it was copied: nothing of it stays.
        if (!kept && copy != null) delete(copy.dir)
    }

    /**
     * The message field holds [text] (not while a send is under way: the field is read-only then;
     * nor once the sheet is closed: its field writes a last time as it leaves).
     */
    fun setText(text: String) = synchronized(lock) {
        if (flow.value.open && !flow.value.sending) flow.value = flow.value.copy(text = text, textProblem = null)
    }

    /** A text another app shared with the files, behind the message that is there; false when the sheet takes none now. */
    fun addText(text: String): Boolean = synchronized(lock) {
        val s = flow.value
        if (closed || !s.open || s.sending) return false
        flow.value = s.copy(text = ShareRules.behind(s.text, text), textProblem = null)
        true
    }

    /** The remove button of item [key]: its copy (or its copying) goes. Not while it is being sent. */
    fun remove(key: Long) {
        val (copy, job) = synchronized(lock) {
            val item = flow.value.items.firstOrNull { it.key == key } ?: return
            if (item.sending) return
            flow.value = flow.value.copy(items = flow.value.items.filterNot { it.key == key })
            item.copy to jobs.remove(key)
        }
        job?.cancel()
        copy?.let { delete(it.dir) }
    }

    /**
     * Send: `send_file` once per staged copy, in order, one at a time; the text goes with the
     * first file the facade takes. A taken file leaves the sheet; a refused one stays with its
     * sentence and the others go on; a refusal of the text (too long, a slash command) stops
     * there with the text kept. The sheet closes by itself once every file went. A cancel of
     * everything being sent ([cancels]) ends it too: the files not handed over stay in the sheet.
     * [readable]: the person tapped "Send unencrypted"; without it a file that would go out
     * readable in an encrypted room is refused and stays.
     */
    fun send(readable: Boolean = false) {
        val began = cancels()
        synchronized(lock) {
            if (closed || !flow.value.canSend) return
            flow.value = flow.value.copy(sending = true, textProblem = null)
        }
        sendScope.launch {
            try {
                var message: String? = flow.value.text.takeIf { it.isNotBlank() }
                val keys = flow.value.items.filter { it.copy != null }.map { it.key }
                for (key in keys) {
                    if (cancels() != began || appClosed()) break
                    val copy = synchronized(lock) {
                        if (closed) return@launch
                        val item = flow.value.items.firstOrNull { it.key == key } ?: return@synchronized null
                        mark(key) { it.copy(sending = true, problem = null) }
                        item.copy
                    } ?: continue
                    val outcome = try {
                        Result.success(send(copy, message, readable))
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: FfiException) {
                        Result.failure(e)
                    } catch (e: Exception) {
                        log("send file failed: ${e.javaClass.simpleName}")
                        Result.failure(e)
                    }
                    val id = outcome.getOrNull()
                    if (id != null) {
                        taken(id, copy)
                        val hadText = message != null
                        message = null
                        synchronized(lock) {
                            flow.value = flow.value.copy(
                                items = flow.value.items.filterNot { it.key == key },
                                text = if (hadText) "" else flow.value.text,
                            )
                        }
                        // The cancel spares a file that was still being checked.
                        if (cancels() != began) withdraw(id)
                        continue
                    }
                    val e = outcome.exceptionOrNull()
                    val ffi = e as? FfiException
                    log("send file refused: ${e?.javaClass?.simpleName}")
                    if (ffi != null && message != null && UploadText.aboutText(ErrorText.info(ffi))) {
                        synchronized(lock) {
                            mark(key) { it.copy(sending = false) }
                            flow.value = flow.value.copy(textProblem = problemOf(ffi))
                        }
                        break
                    }
                    val problem = if (ffi != null) problemOf(ffi) else FileProblem.Said(text("room_timeline.not_sent"))
                    synchronized(lock) { mark(key) { it.copy(sending = false, problem = problem) } }
                }
            } finally {
                val left = synchronized(lock) {
                    flow.value = flow.value.copy(sending = false)
                    if (closed) flow.value.items.mapNotNull { it.copy }.also { flow.value = SheetState() } else emptyList()
                }
                left.forEach { delete(it.dir) }
            }
        }
    }

    /** Under [lock]: item [key] changed by [change]. */
    private fun mark(key: Long, change: (SheetItem) -> SheetItem) {
        flow.value = flow.value.copy(items = flow.value.items.map { if (it.key == key) change(it) else it })
    }

    /** Files wait in it that no send has taken: they go when it closes. */
    val holdsFiles: Boolean get() = synchronized(lock) { !closed && flow.value.items.any { !it.sending } }

    /** The user closes the sheet: every file in it goes. Not while a send is under way. */
    fun dismiss() {
        val (copies, cancelled) = synchronized(lock) {
            if (flow.value.sending) return
            val copies = flow.value.items.mapNotNull { it.copy }
            flow.value = SheetState()
            copies to jobs.values.toList().also { jobs.clear() }
        }
        cancelled.forEach { it.cancel() }
        copies.forEach { delete(it.dir) }
    }

    /**
     * The room or thread screen is left for good: the sheet ends, and every copy it holds goes,
     * at once or, for one whose `send_file` is under way, once that answered (taken, it stays
     * for its upload).
     */
    fun close() {
        val (copies, cancelled) = synchronized(lock) {
            if (closed) return
            closed = true
            val sending = flow.value.sending
            val copies = flow.value.items.filter { !it.sending }.mapNotNull { it.copy }
            if (!sending) flow.value = SheetState() else flow.value = flow.value.copy(items = flow.value.items.filter { it.sending })
            copies to jobs.values.toList().also { jobs.clear() }
        }
        cancelled.forEach { it.cancel() }
        copies.forEach { delete(it.dir) }
    }
}
