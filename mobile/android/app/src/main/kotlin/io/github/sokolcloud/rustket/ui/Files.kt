package io.github.sokolcloud.rustket.ui

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ComponentName
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContract
import androidx.annotation.VisibleForTesting
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.FileProvider
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.ShareActivity
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.FileTypes
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.PickedRules
import io.github.sokolcloud.rustket.app.SaveRules
import io.github.sokolcloud.rustket.app.SaveStep
import io.github.sokolcloud.rustket.app.TapRules
import io.github.sokolcloud.rustket.app.WaitingFile
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What the system's "create document" picker is asked for: a file [name] of [type]. */
data class SaveRequest(val name: String, val type: String)

/** `ACTION_CREATE_DOCUMENT` with the name and the type of the file to save (as `CreateDocument`, with the type per call). */
class SaveDocument : ActivityResultContract<SaveRequest, Uri?>() {
    override fun createIntent(context: Context, input: SaveRequest): Intent =
        Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(input.type)
            .putExtra(Intent.EXTRA_TITLE, input.name)

    override fun parseResult(resultCode: Int, intent: Intent?): Uri? =
        intent.takeIf { resultCode == Activity.RESULT_OK }?.data
}

/**
 * The platform side of a downloaded file's actions: open, "Open with", share (each through the
 * provider `<package>.files`, a `content://` address with a read grant for the one receiver)
 * and save (the system's picker, then a copy off the main thread).
 */
class FileHost(
    private val context: Context,
    private val core: AppCore,
    private val launchSave: (SaveRequest) -> Unit,
    private val noApp: (FileRef) -> Unit,
) {
    /** The type another app gets: the download's, else the extension's ([FileTypes.forOtherApp]). */
    fun type(file: LocalFile, ref: FileRef): String =
        FileTypes.forOtherApp(file.contentType, ref.name) { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }

    private fun uri(file: LocalFile): Uri? = try {
        FileProvider.getUriForFile(context, context.packageName + ".files", File(file.path))
    } catch (_: IllegalArgumentException) {
        // Not under the provider's paths: never handed out.
        null
    }

    fun perform(action: FileAction, file: LocalFile, ref: FileRef) {
        when (action) {
            FileAction.OPEN -> open(file, ref, chooser = false)
            FileAction.OPEN_WITH -> open(file, ref, chooser = true)
            FileAction.SHARE -> share(file, ref)
            FileAction.SAVE -> save(file, ref)
        }
    }

    /**
     * `ACTION_VIEW` on the file: the system picks the app (or asks, as it does); [chooser]
     * always asks. No app at all: [noApp] says so and offers to save it.
     */
    private fun open(file: LocalFile, ref: FileRef, chooser: Boolean) {
        val uri = uri(file) ?: return core.post(text("room_timeline.open_failed"))
        val view = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, type(file, ref))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val intent = if (chooser) Intent.createChooser(view, context.getString(R.string.mobile_files_open_with)) else view
        try {
            context.startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            noApp(ref)
        }
    }

    private fun share(file: LocalFile, ref: FileRef) {
        val uri = uri(file) ?: return core.post(text("room_timeline.open_failed"))
        val send = Intent(Intent.ACTION_SEND)
            .setType(type(file, ref))
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = ClipData.newRawUri(null, uri)
        try {
            // Not to Rustket itself, which reads no file of its own provider.
            val chooser = Intent.createChooser(send, context.getString(R.string.mobile_files_share))
                .putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, ShareActivity::class.java)))
            context.startActivity(chooser)
        } catch (_: ActivityNotFoundException) {
            noApp(ref)
        }
    }

    private fun save(file: LocalFile, ref: FileRef) {
        core.pendingSave.set(ref)
        try {
            launchSave(SaveRequest(ref.name ?: File(file.path).name, type(file, ref)))
        } catch (_: ActivityNotFoundException) {
            core.pendingSave.set(null)
            core.post(SaveRules.failed(ref.name))
        }
    }

    /**
     * The picker answered [target] (null: the user cancelled): the pending file is copied there
     * off the main thread ([SaveRules]). The picker made the document before it answered: when
     * there is nothing to copy into it (the process died meanwhile, the download went) or the
     * copy fails, it is deleted and the user told, as when it was saved; never left empty or partial without a word.
     * The picker also hands back an existing file the user chose to overwrite: one the copy did
     * not open is left as it was ([SaveRules.deletes]).
     */
    fun saved(target: Uri?) {
        val ref = core.pendingSave.getAndSet(null)
        target ?: return
        val file = ref?.let { (core.downloads(it.serverId)?.state(it.url)?.value as? DownloadState.Done)?.file }
        core.background { keep(ref != null, file?.path?.let(::File), target, ref?.name)?.let(core::post) }
    }

    /**
     * The work of [saved] on the document at [target], and what the user is told. Only an address
     * of another app's provider is written to or deleted: a `file://` one, or one of this app's
     * own provider, could name the app's private files.
     */
    @VisibleForTesting
    internal fun keep(pending: Boolean, file: File?, target: Uri, name: String? = null): LocalizedText? {
        val resolver = context.applicationContext.contentResolver
        val own = context.packageName + ".files"
        val foreign = PickedRules.readable(target.scheme, target.authority, own) && !target.host.equals(own, ignoreCase = true)
        val step = SaveRules.answer(target = true, foreign = foreign, pending = pending, fileThere = file != null && file.isFile)
        // Whether the copy opened the document, and so may have cut or half written it.
        var written = false
        val after = if (step == SaveStep.COPY && file != null) {
            SaveRules.afterCopy(copy(resolver, file, target) { written = true })
        } else {
            step
        }
        if (after == SaveStep.DISCARD && SaveRules.deletes(written = written, empty = !written && isEmpty(resolver, target))) {
            try {
                DocumentsContract.deleteDocument(resolver, target)
            } catch (_: Exception) {
                // Not deletable (another provider's rules): the sentence still says it failed.
            }
        }
        return SaveRules.sentence(step, after, name)
    }

    /** Whether [target] holds no byte (the document the picker just made); unknown: not empty. */
    private fun isEmpty(resolver: ContentResolver, target: Uri): Boolean = try {
        resolver.query(target, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            c.moveToFirst() && !c.isNull(0) && c.getLong(0) == 0L
        } ?: false
    } catch (_: Exception) {
        false
    }

    /** Copies [file] into [target]; [opened] is called once the document is open for writing. */
    private fun copy(resolver: ContentResolver, file: File, target: Uri, opened: () -> Unit): Boolean = try {
        // "wt" truncates a file the user chose to overwrite ("w" does not on every provider, which
        // would keep the old file's tail); a provider without "wt" gets "w".
        val out = (
            try {
                resolver.openOutputStream(target, "wt")
            } catch (_: IOException) {
                null
            } catch (_: IllegalArgumentException) {
                null
            }
            ) ?: resolver.openOutputStream(target, "w")
        out?.use { o ->
            opened()
            FileInputStream(file).use { it.copyTo(o) }
            true
        } ?: false
    } catch (_: IOException) {
        false
    } catch (_: SecurityException) {
        false
    } catch (_: IllegalArgumentException) {
        false
    }
}

val LocalFileHost = staticCompositionLocalOf<FileHost?> { null }

/** Provides [LocalFileHost] to [content], with the picker's launcher and the "no app" dialog. */
@Composable
fun FileActionsHost(core: AppCore, content: @Composable () -> Unit) {
    val context = LocalContext.current
    var noApp by rememberSaveable(stateSaver = FileRefSaver) { mutableStateOf<FileRef?>(null) }
    val holder = remember { arrayOfNulls<FileHost>(1) }
    val launcher = rememberLauncherForActivityResult(SaveDocument()) { uri -> holder[0]?.saved(uri) }
    val made = remember(context, core, launcher) { FileHost(context, core, launcher::launch) { noApp = it } }
    holder[0] = made
    CompositionLocalProvider(LocalFileHost provides made) { content() }
    val age by core.age.collectAsStateWithLifecycle()
    // Nothing over the screen of the closed app.
    noApp?.takeIf { age.closed == null }?.let { ref ->
        AlertDialog(
            onDismissRequest = { noApp = null },
            text = { DialogText { Text(str(R.string.mobile_files_no_app)) } },
            confirmButton = {
                TextButton(onClick = {
                    noApp = null
                    val file = (core.downloads(ref.serverId)?.state(ref.url)?.value as? DownloadState.Done)?.file
                    if (file != null) made.perform(FileAction.SAVE, file, ref)
                }) { Text(str(R.string.mobile_files_save)) }
            },
            dismissButton = { TextButton(onClick = { noApp = null }) { Text(str(R.string.app_close)) } },
        )
    }
}

private val FileRefSaver = androidx.compose.runtime.saveable.listSaver<FileRef?, String>(
    save = { ref -> if (ref == null) emptyList() else listOf(ref.serverId, ref.url, ref.name ?: "") },
    restore = { list -> if (list.size < 3) null else FileRef(list[0], list[1], list[2].ifEmpty { null }) },
)

/** A file's download as the screens use it: its state, and actions that download first when needed. */
class FileActor(
    val ref: FileRef,
    val state: State<DownloadState>,
    /** How often a download was started here, so that a card tells a new failure from the last one. */
    val tries: State<Int>,
    private val run: (String) -> Unit,
) {
    /** Does [action] with the file, downloading it first when it is not here. */
    fun act(action: FileAction) = run(action.name)

    /** Shows the file on the caller's own screen (a video's), downloading it first when it is not here. */
    fun play() = run(PLAY)
}

private val IDLE: StateFlow<DownloadState> = MutableStateFlow(DownloadState.Idle)

/** The value of [flow]: of the one given now from the first composition with it on, never the last one's. */
@Composable
internal fun downloadState(flow: StateFlow<DownloadState>): State<DownloadState> = key(flow) { flow.collectAsStateWithLifecycle() }

/**
 * [ref]'s download (at most [maxBytes]) and what waits for it: an action asked for before the
 * file was here is carried out once the download is done (kept across a rotation), and
 * forgotten when it fails or is cancelled. [play] is [FileActor.play]'s own action. With [waiting]
 * the action waits there instead, for a screen that goes on to other files ([ServeWaitingFile]).
 */
@Composable
fun rememberFileActor(core: AppCore, ref: FileRef, maxBytes: Long? = null, waiting: WaitingFile? = null, play: (() -> Unit)? = null): FileActor {
    val downloads = remember(core, ref.serverId) { core.downloads(ref.serverId) }
    val flow = remember(downloads, ref.url) { downloads?.state(ref.url) ?: IDLE }
    val state = downloadState(flow)
    val host = LocalFileHost.current
    val onPlay by rememberUpdatedState(play)
    // An action name, "play" for [play], or null.
    var pending by rememberSaveable(ref.url) { mutableStateOf<String?>(null) }
    LaunchedEffect(pending, state.value) {
        val p = pending ?: return@LaunchedEffect
        // The flow's own value: the collected one may lag a frame behind a start.
        val s = flow.value
        if (TapRules.openWhenDone(true, s)) {
            pending = null
            val file = (s as DownloadState.Done).file
            if (p == PLAY) onPlay?.invoke() else host?.perform(FileAction.valueOf(p), file, ref)
        } else if (s !is DownloadState.Running) {
            pending = null
        }
    }
    val scope = rememberCoroutineScope()
    val tries = remember(ref) { mutableIntStateOf(0) }
    return remember(ref, flow, downloads, host, tries, waiting) {
        FileActor(ref, state, tries) { action ->
            // Whether the file is still here, and a start (which looks too), off the main thread;
            // the action itself back on it.
            val ask = waiting?.ask()
            scope.launch {
                val s = flow.value
                val there = s is DownloadState.Done && withContext(Dispatchers.IO) { File(s.file.path).isFile }
                if (there) {
                    val file = (s as DownloadState.Done).file
                    if (action == PLAY) onPlay?.invoke() else host?.perform(FileAction.valueOf(action), file, ref)
                } else {
                    // Before the start: a failure seen after it belongs to this try.
                    tries.intValue++
                    withContext(Dispatchers.IO) { downloads?.start(ref.url, ref.name, maxBytes) }
                    if (waiting != null && ask != null) waiting.wait(ask, ref, FileAction.valueOf(action)) else pending = action
                }
            }
        }
    }
}

/** Carries out what waits in the viewer's [AppCore.viewerFile] while the screen is started; [shown]: the file whose own failure is on the screen. */
@Composable
fun ServeWaitingFile(core: AppCore, shown: FileRef?) {
    val host = LocalFileHost.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val onScreen by rememberUpdatedState(shown)
    LaunchedEffect(core, host, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            core.viewerFile.serve(
                { core.downloads(it.serverId)?.state(it.url) },
                ready = { ref, action, file -> host?.perform(action, file, ref) },
                ended = { ref, end -> WaitingFile.sentence(end, ref, ref == onScreen)?.let { core.post(it) } },
            )
        }
    }
}

private const val PLAY = "play"
