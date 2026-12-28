package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * A file `Account.download` wrote: its [path] is private to the app (read it, share it through
 * the provider, copy it to save; never write to it, never keep it: ask again), [contentType]
 * the server's, which decides how it is shown, [size] in bytes.
 */
data class LocalFile(val path: String, val contentType: String?, val size: Long) {
    override fun toString(): String = "LocalFile(contentType=$contentType, size=$size)"
}

/** Where the download of one address stands. */
sealed interface DownloadState {
    data object Idle : DownloadState

    /** [done] bytes of [total] (null: the server did not say). */
    data class Running(val done: Long, val total: Long?) : DownloadState {
        /** The share done, 0 to 1; null when the total is not known. */
        val fraction: Float? get() = total?.takeIf { it > 0 }?.let { (done.toFloat() / it).coerceIn(0f, 1f) }
    }

    data class Done(val file: LocalFile) : DownloadState

    /** It failed with [error]; tried again only on a tap ([Downloads.start]). */
    data class Failed(val error: LocalizedText) : DownloadState
}

/** What [Downloads] asks the account for: `Account.download`, its progress handed to [progress]. */
fun interface Fetcher {
    suspend fun download(url: String, name: String?, maxBytes: Long?, progress: (done: Long, total: Long?) -> Unit): LocalFile
}

/** A download ended without a file: [error] is its sentence, null when it was cancelled or dropped. */
class DownloadFailed(val error: LocalizedText?) : Exception()

/**
 * The downloads of one account (owned by [AppCore], so they outlive a rotation): one download
 * per address at a time whoever asks, its state as a flow the screens draw ([state]), a cancel,
 * a failure tried again only when asked ([start] again, a tap). [drop] (sign-out, the account
 * removed) cancels every download and forgets every file. The facade's progress calls arrive on
 * its callback thread: they only set a flow's value, and only while their download is the
 * current one of its address. Nothing here logs an address, a name or a path.
 */
class Downloads(
    private val scope: CoroutineScope,
    private val fetch: Fetcher,
    /** Whether a downloaded file is still on the disk (the facade removes unused files). */
    private val exists: (path: String) -> Boolean,
) {
    /** [loose]: only the viewer looks at it ([look]), so that [giveUp] may end it. */
    private class Run(val job: Job, var loose: Boolean)

    private val lock = Any()
    private val states = HashMap<String, MutableStateFlow<DownloadState>>()
    private val runs = HashMap<String, Run>()
    @Volatile private var started = 0

    /** Downloads started (tests). */
    val requests: Int get() = started

    private fun flow(url: String): MutableStateFlow<DownloadState> = synchronized(lock) {
        states.getOrPut(url) { MutableStateFlow(DownloadState.Idle) }
    }

    /** The state of [url]'s download, for as long as the account lives. */
    fun state(url: String): StateFlow<DownloadState> = flow(url).asStateFlow()

    /**
     * Starts the download of [url] (an attachment's address, with its [name] and at most
     * [maxBytes]) unless it runs or its file is here; a failed one starts again. Returns false
     * when nothing new started.
     */
    fun start(url: String, name: String?, maxBytes: Long? = null): Boolean = begin(url, name, maxBytes, loose = false)

    /** As [start], for a picture somebody looks at or may look at next: [giveUp] ends it as long as nobody called [start] for it. */
    fun look(url: String, name: String?, maxBytes: Long?): Boolean = begin(url, name, maxBytes, loose = true)

    /** Stops the download of [url] that only [look] asked for. */
    fun giveUp(url: String) {
        val run = synchronized(lock) {
            val run = runs[url]?.takeIf { it.loose } ?: return
            runs.remove(url)
            states[url]?.value = DownloadState.Idle
            run
        }
        run.job.cancel()
    }

    private fun begin(url: String, name: String?, maxBytes: Long?, loose: Boolean): Boolean {
        val run: Run
        synchronized(lock) {
            val state = flow(url)
            when (val s = state.value) {
                is DownloadState.Running -> {
                    if (!loose) runs[url]?.loose = false
                    return false
                }
                is DownloadState.Done -> if (exists(s.file.path)) return false
                DownloadState.Idle, is DownloadState.Failed -> Unit
            }
            state.value = DownloadState.Running(0, null)
            val job = scope.launch(start = CoroutineStart.LAZY) { transfer(url, name, maxBytes, state) }
            run = Run(job, loose)
            runs[url] = run
            started++
        }
        run.job.start()
        return true
    }

    private suspend fun transfer(url: String, name: String?, maxBytes: Long?, state: MutableStateFlow<DownloadState>) {
        val self = currentCoroutineContext()[Job]
        val outcome: DownloadState = try {
            val file = fetch.download(url, name, maxBytes) { done, total ->
                synchronized(lock) {
                    if (runs[url]?.job === self && state.value is DownloadState.Running) {
                        state.value = DownloadState.Running(done, total)
                    }
                }
            }
            DownloadState.Done(file)
        } catch (e: CancellationException) {
            synchronized(lock) {
                if (runs[url]?.job === self) {
                    runs.remove(url)
                    state.value = DownloadState.Idle
                }
            }
            throw e
        } catch (e: Exception) {
            DownloadErrors.state(e)
        }
        synchronized(lock) {
            if (runs[url]?.job !== self) return
            runs.remove(url)
            state.value = outcome
        }
    }

    /** Stops the download of [url]; its state goes back to idle. */
    fun cancel(url: String) {
        val run = synchronized(lock) {
            val run = runs.remove(url) ?: return
            states[url]?.value = DownloadState.Idle
            run
        }
        run.job.cancel()
    }

    /**
     * The file of [url]: from the disk when it is here, else after the download (started now
     * when none runs, joined when one does). Throws [DownloadFailed] when it fails, is
     * cancelled or dropped; cancelling the caller only stops the wait, not the download.
     */
    suspend fun await(url: String, name: String?, maxBytes: Long? = null): LocalFile {
        start(url, name, maxBytes)
        return when (val s = state(url).first { it !is DownloadState.Running }) {
            is DownloadState.Done -> s.file
            is DownloadState.Failed -> throw DownloadFailed(s.error)
            DownloadState.Idle -> throw DownloadFailed(null)
            is DownloadState.Running -> throw DownloadFailed(null)
        }
    }

    /** Sign-out, the account removed: every download stops and every file is forgotten. */
    fun drop() {
        val jobs = synchronized(lock) {
            val jobs = runs.values.map { it.job }
            runs.clear()
            states.values.forEach { it.value = DownloadState.Idle }
            jobs
        }
        jobs.forEach { it.cancel() }
    }
}

/**
 * The viewer's file action that waits for its picture's download, whichever picture is shown by now:
 * one at a time, a newer one takes its place. It lasts as long as the viewer is open (a rotation too)
 * and is never saved. [asked]: called for each action a person asks for.
 */
class WaitingFile(private val asked: () -> Unit = {}) {
    private data class Waiting(val ref: FileRef, val action: FileAction)

    private val lock = Any()
    private var last = 0
    private val flow = MutableStateFlow<Waiting?>(null)

    /** A person asks for an action: the one that waited is forgotten. The answer is for [wait]. */
    fun ask(): Int {
        asked()
        return next()
    }

    /** The viewer is left: nothing waits any more. */
    fun clear() {
        next()
    }

    private fun next(): Int = synchronized(lock) {
        flow.value = null
        ++last
    }

    /** [action] waits for [ref]'s download, which was started, unless something newer was asked for than [ask]. */
    fun wait(ask: Int, ref: FileRef, action: FileAction) = synchronized(lock) {
        if (ask == last) flow.value = Waiting(ref, action)
    }

    /**
     * Hands each action to [ready] once its file is there, or to [ended] what its download ended in
     * instead; each once. Runs until cancelled.
     */
    suspend fun serve(
        state: (FileRef) -> StateFlow<DownloadState>?,
        ready: (FileRef, FileAction, LocalFile) -> Unit,
        ended: (FileRef, DownloadState) -> Unit,
    ) {
        flow.collectLatest { w ->
            w ?: return@collectLatest
            val end = state(w.ref)?.first { it !is DownloadState.Running } ?: DownloadState.Idle
            if (!flow.compareAndSet(w, null)) return@collectLatest
            if (end is DownloadState.Done) ready(w.ref, w.action, end.file) else ended(w.ref, end)
        }
    }

    companion object {
        /**
         * What is said when the download of [ref] ended in [end] without its file; null when the viewer shows it
         * itself ([onScreen]). Over another picture it names the file.
         */
        fun sentence(end: DownloadState, ref: FileRef, onScreen: Boolean): LocalizedText? = when {
            end is DownloadState.Failed -> if (onScreen) null else FileNotices.named(end.error, ref.name)
            else -> text("room_render.download_failed", "error" to text("mobile.error.cancelled")).let { if (onScreen) it else FileNotices.named(it, ref.name) }
        }
    }
}

/** A sentence about a file as a notice, which may stand over another file. */
object FileNotices {
    /** [line] with the file's [name], a long one cut in its middle; as it is without a name. */
    fun named(line: LocalizedText, name: String?): LocalizedText {
        val file = name?.takeIf { it.isNotBlank() } ?: return line
        return text("mobile.files.notice", "name" to TextLimits.middle(file, TextLimits.FILE_NAME), "text" to line)
    }
}

/** A download's error as the screens say it. */
object DownloadErrors {
    /** The state a failed download ends in: idle for a cancel, else the sentence. */
    fun state(e: Throwable): DownloadState {
        val text = text(e) ?: return DownloadState.Idle
        return DownloadState.Failed(text)
    }

    /** The sentence of [e]; null for a cancel (the user's own doing, or a sign-out). */
    fun text(e: Throwable): LocalizedText? {
        if (e !is FfiException) return text("room_render.download_failed", "error" to text("mobile.error.internal"))
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            ErrorKind.Cancelled -> null
            // These have their own sentence (an encrypted file's: the desktop's); the rest says
            // the download failed and why.
            is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.FILE_TOO_LARGE -> text("mobile.refusal.file_too_large")
                Refusal.FILE_HASH_MISMATCH, Refusal.FILE_KEY_MISSING, Refusal.IMAGE_TOO_LARGE -> ErrorText.refusal(kind.refusal, null)
                else -> text("room_render.download_failed", "error" to ErrorText.room(info))
            }
            is ErrorKind.Storage -> ErrorText.storage(kind.failure)
            else -> text("room_render.download_failed", "error" to ErrorText.room(info))
        }
    }
}
