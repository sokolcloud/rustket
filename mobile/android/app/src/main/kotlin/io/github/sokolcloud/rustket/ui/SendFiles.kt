package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalLocale
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Decoding
import io.github.sokolcloud.rustket.app.EncryptionQuestion
import io.github.sokolcloud.rustket.app.FileBytes
import io.github.sokolcloud.rustket.app.FileProblem
import io.github.sokolcloud.rustket.app.FileRoute
import io.github.sokolcloud.rustket.app.FileSizes
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.PickedItem
import io.github.sokolcloud.rustket.app.PickedMeta
import io.github.sokolcloud.rustket.app.PickedRules
import io.github.sokolcloud.rustket.app.PictureFrames
import io.github.sokolcloud.rustket.app.PictureHeader
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.SendKind
import io.github.sokolcloud.rustket.app.SendSheet
import io.github.sokolcloud.rustket.app.SheetItem
import io.github.sokolcloud.rustket.app.SheetLabel
import io.github.sokolcloud.rustket.app.SheetRules
import io.github.sokolcloud.rustket.app.SheetState
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.StagedCopy
import io.github.sokolcloud.rustket.app.Staging
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.UploadLine
import io.github.sokolcloud.rustket.app.UploadStrip
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.app.toSafeLong
import io.github.sokolcloud.rustket.decoder.Decoded
import io.github.sokolcloud.rustket.decoder.PictureDecoder
import io.github.sokolcloud.rustket.decoder.PictureRequest
import io.github.sokolcloud.rustket.decoder.PictureSource
import io.github.sokolcloud.rustket.decoder.Wire
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.SendEncryption
import java.io.File
import java.io.IOException
import java.io.InputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * A picked item of another app's provider. Only a `content://` address of another app is read:
 * a `file://` one, or one of this app's own provider, could name the app's private files.
 */
internal class ContentPicked(
    private val resolver: ContentResolver,
    private val uri: Uri,
    private val ownAuthority: String,
    override val asIs: Boolean = false,
) : PickedItem {
    private fun check() {
        if (!PickedRules.readable(uri.scheme, uri.authority, ownAuthority) || uri.host.equals(ownAuthority, ignoreCase = true)) {
            throw IOException("not a content address")
        }
    }

    override fun describe(): PickedMeta {
        check()
        var name: String? = null
        var size: Long? = null
        try {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val n = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val s = c.getColumnIndex(OpenableColumns.SIZE)
                    if (n >= 0 && !c.isNull(n)) name = c.getString(n)
                    if (s >= 0 && !c.isNull(s)) size = c.getLong(s).takeIf { it >= 0 }
                }
            }
        } catch (e: IllegalArgumentException) {
            // A provider without these columns: the copy decides.
        }
        val type = try {
            resolver.getType(uri)
        } catch (e: IllegalArgumentException) {
            null
        }
        return PickedMeta(name, type, size)
    }

    override fun open(): InputStream {
        check()
        return resolver.openInputStream(uri) ?: throw IOException("no stream")
    }
}

/** What the attach sheet starts: the system's pickers and the camera, their answers going to the room's "Send files" sheet. */
class Attach(val photos: () -> Unit, val camera: () -> Unit, val files: () -> Unit)

/**
 * The pickers of [session]'s screen, registered with the screen (not with the button, which
 * may not be drawn when an answer comes back after a rotation): their items go to its sheet.
 */
@Composable
fun rememberAttach(core: AppCore, session: RoomSession): Attach {
    val context = LocalContext.current
    val resolver = context.applicationContext.contentResolver
    val authority = context.packageName + ".files"
    fun take(uris: List<Uri>, asIs: Boolean) {
        if (uris.isNotEmpty()) {
            val max = session.timeline.value?.header?.uploadMaxBytes?.toSafeLong()
            val left = session.sheet.add(uris.map { ContentPicked(resolver, it, authority, asIs) }, max)
            if (left > 0) core.post(text("mobile.send_files.only_first", "count" to Staging.MAX_PICKED))
        }
    }
    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Staging.MAX_PICKED)) { take(it, asIs = false) }
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { take(it, asIs = true) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        val target = session.cameraTarget.getAndSet(null) ?: return@rememberLauncherForActivityResult
        val max = session.timeline.value?.header?.uploadMaxBytes?.toSafeLong()
        core.background {
            val size = target.file.length()
            if (ok && target.file.isFile && size > 0) {
                try {
                    Staging.withoutPlace(target.file)
                    session.sheet.addCopy(StagedCopy(target.file, target.name, target.mime, size), max)
                } catch (_: IOException) {
                    core.post(text("mobile.send_files.read_failed"))
                }
            } else {
                core.deleteCopy(target.dir)
            }
        }
    }
    val scope = rememberCoroutineScope()
    return remember(session, photos, files, camera) {
        Attach(
            photos = {
                launchOr(core) {
                    photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                }
            },
            camera = {
                // The file and its address are made off the main thread (disk work), the camera
                // started back on it.
                scope.launch {
                    val prepared = withContext(Dispatchers.IO) { core.cameraFile()?.let { it to providerUri(context, it.file) } }
                    val target = prepared?.first
                    if (target == null) {
                        core.post(text("mobile.send_files.read_failed"))
                        return@launch
                    }
                    session.cameraTarget.getAndSet(target)?.let { core.deleteCopy(it.dir) }
                    val uri = prepared.second
                    if (uri == null || !launchOr(core) { camera.launch(uri) }) {
                        session.cameraTarget.compareAndSet(target, null)
                        core.deleteCopy(target.dir)
                    }
                }
            },
            files = { launchOr(core) { files.launch(arrayOf("*/*")) } },
        )
    }
}

/** Starts a picker; false (and the user is told) when no app takes it. */
internal fun launchOr(core: AppCore, launch: () -> Unit): Boolean = try {
    launch()
    true
} catch (_: ActivityNotFoundException) {
    core.post(text("mobile.attach.no_app"))
    false
}

/** The provider's address of a staged file (the camera writes it); null outside the provider's paths. */
private fun providerUri(context: Context, file: File): Uri? = try {
    FileProvider.getUriForFile(context, context.packageName + ".files", file)
} catch (_: IllegalArgumentException) {
    null
}

/** The attach button of the composer (48 dp); it opens the sheet of [AttachSheet]. */
@Composable
fun AttachButton(enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled) {
        Icon(AppIcons.Attachment, contentDescription = str(R.string.mobile_attach_button))
    }
}

/** "Photos and videos", "Camera", "Files"; above them [warning] ([FileRoute.warning]) when there is one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AttachSheet(attach: Attach, warning: LocalizedText?, onDismiss: () -> Unit) {
    // The sheet shows no title: it is named as the button that opened it.
    AppSheet(onDismissRequest = onDismiss, modifier = Modifier.sheetTitle(str(R.string.mobile_attach_button)), sheetState = rememberSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .sheetSides()
                .padding(bottom = 8.dp),
        ) {
            if (warning != null) {
                Text(
                    tr(warning),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp),
                )
            }
            AttachLine(AppIcons.Image, R.string.mobile_attach_photos) {
                onDismiss()
                attach.photos()
            }
            AttachLine(AppIcons.Camera, R.string.mobile_attach_camera) {
                onDismiss()
                attach.camera()
            }
            AttachLine(AppIcons.File, R.string.mobile_attach_files) {
                onDismiss()
                attach.files()
            }
        }
    }
}

@Composable
private fun AttachLine(icon: androidx.compose.ui.graphics.vector.ImageVector, label: Int, onClick: () -> Unit) {
    TextButton(onClick = onClick, modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp)) {
            Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.width(16.dp))
            Text(str(label), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurface)
        }
    }
}

/** A size in the user's units, for a problem's sentence. */
@Composable
private fun problemText(problem: FileProblem): String {
    val locale = LocalLocale.current.platformLocale
    val resolver = LocalTexts.current
    return remember(problem, locale, resolver) {
        resolver.resolve(problem.sentence { FileSizes.format(it, locale, resolver::resolve) })
    }
}

/**
 * The "Send files" sheet ([io.github.sokolcloud.rustket.app.SendSheet]): each file with a small
 * picture or its kind's mark, its name, size and remove button; one message field, whose text
 * goes with the first file; Send. Full height (the keyboard comes up over a half sheet).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SendFilesSheet(session: RoomSession, route: FileRoute?, question: EncryptionQuestion?, encryption: SendEncryption?, clock: () -> Long) {
    val sheet = session.sheet
    val state by sheet.state.collectAsStateWithLifecycle()
    if (!state.open) return
    // Full height or hidden (no half sheet under the keyboard); not closed while a send is under
    // way, whose answers belong to these files, nor by a gesture over a typed message.
    val sheetState = rememberBottomSheetState(
        SheetValue.Hidden,
        setOf(SheetValue.Hidden, SheetValue.Expanded),
        confirmValueChange = { it != SheetValue.Hidden || sheet.state.value.closesByGesture },
    )
    val window = LocalWindowLayout.current
    val message = remember { FocusRequester() }
    // With the keyboard's keys they stay where they are when the field leaves (its bar goes then): a button that moved would lose the focus.
    val keys = LocalInputModeManager.current.inputMode == InputMode.Keyboard
    val buttonsScroll = SheetRules.buttonsScroll(window.heightDp, window.keyboard || keys)
    // Asked again: a sheet dragged down as it opens (a turned phone) counts as hidden without a refusal.
    val gesture = { if (sheet.state.value.closesByGesture) sheet.dismiss() }
    AppSheet(onDismissRequest = gesture, modifier = Modifier.sheetTitle(str(R.string.mobile_send_files_title)), sheetState = sheetState) {
        SheetStays(sheetState, !state.closesByGesture, onBack = sheet::dismiss)
        // Of this window: a stop made outside of the sheet would be looked for behind it.
        val messageStop = rememberReaderStop()
        // The question, where the files wait for it: its yes sends them, unencrypted; so does the button where files go readable. Of this window, too.
        val agreed = FileRoute.agreedBySend(route, question?.why)
        val takesTap = rememberQuestionArming(agreed, clock)
        val agreeing by session.agreeing.collectAsStateWithLifecycle()
        val submit = {
            val readable = FileRoute.readableBySend(question?.why, encryption)
            when {
                agreed == null -> sheet.send()
                agreeing || !takesTap() -> Unit
                question != null -> session.writeUnencrypted(question.why) { sheet.send(readable) }
                else -> sheet.send(readable)
            }
        }
        Column(Modifier.fillMaxWidth().imePadding().sheetSides().padding(horizontal = 16.dp, vertical = 8.dp)) {
            // One scroll for all but the buttons, so that a large font reaches the field and every file.
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                Text(
                    str(R.string.mobile_send_files_title),
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.padding(bottom = 8.dp).semantics { heading() },
                )
                if (question != null) QuestionText(question) else FileRoute.sheetRefusal(route)?.let { ErrorLine(tr(it)) }
                // A file taken out goes with its button: on to the message. At once: the focus would fall to the
                // sheet's handle, where a second Enter would close the sheet with all the files.
                val fieldKeys = rememberFieldKeys()
                val scope = rememberCoroutineScope()
                val remove = { key: Long ->
                    sheet.remove(key)
                    if (fieldKeys()) {
                        message.requestFocus()
                        scope.launch { messageStop.takeSettled() }
                    }
                }
                Column(Modifier.focusGoesOn(state.items.map { it.key }, field = messageStop) { message.requestFocus() }) {
                    for (item in state.items) {
                        key(item.key) { SheetLine(item, route, enabled = !state.sending) { remove(item.key) } }
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                var value by remember(sheet) { mutableStateOf(TextFieldValue(state.text, TextRange(state.text.length))) }
                // The sheet emptied the field (its text went with a file).
                LaunchedEffect(state.text) { if (state.text != value.text) value = TextFieldValue(state.text, TextRange(state.text.length)) }
                state.textProblem?.let { ErrorLine(problemText(it)) }
                val hint = tr(text("room_composer.upload.message_hint"))
                TextField(
                    value = value,
                    onValueChange = {
                        // The cursor and the end of the keyboard's underline are taken also while it is sent.
                        if (!state.sending || it.text == value.text) value = it
                        if (!state.sending) sheet.setText(it.text)
                    },
                    placeholder = { Text(hint) },
                    maxLines = 4,
                    readOnly = fieldReadOnly(state.sending),
                    colors = TextFieldDefaults.colors(
                        focusedIndicatorColor = Color.Transparent,
                        unfocusedIndicatorColor = Color.Transparent,
                    ),
                    shape = MaterialTheme.shapes.large,
                    modifier = Modifier.fillMaxWidth().focusRequester(message).readerStop(messageStop).ctrlEnter { if (agreed == null) sheet.send() }.tabLeaves().fieldHint(value.text, hint),
                )
                if (buttonsScroll) SheetButtons(state, sheet, unencrypted = agreed != null, submit)
            }
            if (!buttonsScroll) SheetButtons(state, sheet, unencrypted = agreed != null, submit)
        }
    }
}

/** "Cancel" and "Send" ([unencrypted]: "Send unencrypted", the yes to the question above or to files that go readable); while the files go "Send" keeps its place and the focus ([SubmitRules]). */
@Composable
private fun SheetButtons(state: SheetState, sheet: SendSheet, unencrypted: Boolean, submit: () -> Unit) {
    val sending = str(R.string.mobile_room_sending)
    // Under each other where a large font leaves no room for both.
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        itemVerticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
    ) {
        TextButton(onClick = sheet::dismiss, enabled = !state.sending) { Text(str(R.string.app_cancel)) }
        Button(
            onClick = { if (SubmitRules.takesTap(state.sending, state.canSend)) submit() },
            enabled = SubmitRules.enabled(state.sending, state.canSend),
            modifier = Modifier.semantics { if (state.sending) stateDescription = sending },
        ) {
            if (state.sending) {
                CircularProgressIndicator(
                    modifier = Modifier.clearAndSetSemantics {}.size(18.dp),
                    color = LocalContentColor.current,
                    strokeWidth = 2.dp,
                )
                Spacer(Modifier.width(8.dp))
            }
            Text(str(if (unencrypted) R.string.room_composer_upload_send_readable else R.string.room_composer_send))
        }
    }
}

@Composable
private fun SheetLine(item: SheetItem, route: FileRoute?, enabled: Boolean, onRemove: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(vertical = 4.dp)) {
        Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
            val copy = item.copy
            val thumb = if (copy != null && Staging.thumbnail(item.mime)) thumbnail(copy) else null
            when {
                item.copying -> CircularProgressIndicator(modifier = Modifier.size(24.dp), strokeWidth = 2.dp)
                thumb != null -> Image(
                    thumb,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.size(48.dp).clip(RoundedCornerShape(6.dp)),
                )
                else -> SendKindMark(item.kind)
            }
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(name(item), style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            val problem = item.problem
            when {
                problem != null -> ErrorLine(problemText(problem))
                item.copying && item.name.isNotEmpty() -> Small(str(R.string.mobile_send_files_preparing))
                item.size != null -> Small(fileSize(item.size))
            }
            // Beside the file's name, after its problem: a Send would send it unencrypted although the room is encrypted.
            FileRoute.lineWarning(route, item)?.let {
                Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
        }
        if (item.sending) {
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
            }
        } else {
            IconButton(onClick = onRemove, enabled = enabled) {
                Icon(AppIcons.Close, contentDescription = tr(text("mobile.send_files.remove", "name" to name(item))))
            }
        }
    }
}

@Composable
private fun name(item: SheetItem): String = when (item.label) {
    SheetLabel.NAME -> item.name
    SheetLabel.PREPARING -> str(R.string.mobile_send_files_preparing)
    SheetLabel.FILE -> str(R.string.room_render_file)
}

@Composable
private fun Small(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
}

@Composable
private fun SendKindMark(kind: SendKind) {
    val (icon, label) = when (kind) {
        SendKind.IMAGE -> AppIcons.Image to R.string.preview_image
        SendKind.VIDEO -> AppIcons.Play to R.string.preview_video
        SendKind.AUDIO -> AppIcons.Audio to R.string.preview_audio
        SendKind.OTHER -> AppIcons.File to R.string.preview_file
    }
    Icon(icon, contentDescription = str(label), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(28.dp))
}

/**
 * A small picture of a staged image, sampled down to about twice its 48 dp ([smallPicture]); null until it is
 * there, and when there is none. Decoded after its line was left: recycled.
 */
@Composable
private fun thumbnail(copy: StagedCopy): ImageBitmap? {
    val target = with(LocalDensity.current) { 48.dp.roundToPx() } * 2
    val decoder = LocalPictureDecoder.current ?: return null
    val bitmap by produceState<ImageBitmap?>(null, copy.file, target, decoder) {
        val answer = Decoding.keepOrFree(HEADERS, free = { (it as? Decoded.Picture)?.picture?.recycle() }) { smallPicture(copy, target, decoder) }
        value = (answer as? Decoded.Picture)?.picture?.asImageBitmap()
    }
    return bitmap
}

/** Two staged files at a time are read for their headers: twenty may come at once. */
private val HEADERS = Dispatchers.IO.limitedParallelism(2)

/**
 * The picture of [copy] with a longer side of [target] to twice that, decoded in the picture process
 * under the same rules as a message's ([PictureHeader.opens], [ViewerRules.decodable]). While that process
 * cannot be had it is waited for. The copy learns its sides ([StagedCopy.sides]) from it.
 */
internal suspend fun smallPicture(copy: StagedCopy, target: Int, decoder: PictureDecoder<Bitmap>): Decoded<Bitmap> {
    if (!ViewerRules.decodable(copy.mime)) return Decoded.Cannot
    try {
        val header = FileBytes.header(copy.file.path)
        if (!header.opens()) return Decoded.Cannot
        var stored = 0 to 0
        val request = PictureRequest(PictureSource.OnDisk(copy.file), header.heavy, PictureFrames.limit(), 2 * target, asked = false) { w, h ->
            stored = w to h
            PictureFrames.sample(header, w, h, target)?.let { Wire.Plan(it, Wire.FIT, 2 * target, small = false) }
        }
        while (true) {
            val answer = decoder.decode(request)
            if (answer is Decoded.Picture) copy.sides = Staging.sides(stored.first, stored.second, answer.picture.width, answer.picture.height)
            if (answer != Decoded.NoDecoder) return answer
            decoder.available.first { it }
        }
    } catch (_: IOException) {
        return Decoded.Cannot
    } catch (_: OutOfMemoryError) {
        return Decoded.Cannot
    }
}

/**
 * The uploads strip above the composer: per upload its name, a progress bar (turning while it
 * waits) and Cancel, or, failed, its sentence with Retry and Discard. A bounded place that
 * scrolls; it draws what the facade's list says ([UploadStrip]) and changes nothing before.
 * [onLeft]: the button with the keyboard's focus went with its upload's state.
 */
@Composable
fun UploadsStrip(session: RoomSession, header: RoomHeader?, maxHeightDp: Int, onLeft: () -> Unit) {
    val rows by session.uploads.collectAsStateWithLifecycle()
    val busy by session.uploadBusy.collectAsStateWithLifecycle()
    val lines = remember(rows, header?.send, header?.uploadMaxBytes) {
        UploadStrip.lines(rows, header?.send, header?.uploadMaxBytes?.toSafeLong())
    }
    val tries by session.uploadTries.collectAsStateWithLifecycle()
    // "Retry" or "Discard" went with its press, also where a screen reader pressed it without the input focus.
    var pressed by remember { mutableStateOf<String?>(null) }
    val gone = pressed != null && lines.none { it.id == pressed && it.failed != null }
    LaunchedEffect(gone) {
        if (!gone) return@LaunchedEffect
        onLeft()
        pressed = null
    }
    val title = str(R.string.mobile_uploads_title)
    Box(Modifier.focusGoesOn(lines.map { it.id to (it.failed != null) }, lost = onLeft)) {
        if (lines.isEmpty()) return@Box
        Surface(color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.fillMaxWidth()) {
            Column(
                Modifier
                    .heightIn(max = maxHeightDp.dp)
                    .verticalScroll(rememberScrollState())
                    .semantics { contentDescription = title }
                    .padding(vertical = 4.dp),
            ) {
                // By its upload: a row that goes takes its buttons with it. Without the key the next
                // upload's Discard would stand in its place, with the keyboard's focus on it.
                for (line in lines) key(line.id) {
                    UploadLineView(line, busy = line.id in busy, rests = EncryptionRules.held(header?.send), tries = tries[line.id] ?: 0, session, onPress = { pressed = line.id }, onRefused = { pressed = null })
                }
            }
        }
    }
}

@Composable
private fun UploadLineView(line: UploadLine, busy: Boolean, rests: Boolean, tries: Int, session: RoomSession, onPress: () -> Unit, onRefused: () -> Unit) {
    val working = str(R.string.mobile_details_busy)
    // The answered "Retry" whose refusal stands here. It can come at once with the same text; what the try
    // showed meanwhile, if anything, comes a moment after its answer. An upload that then runs is answered:
    // the reader went on with its button, and what stops it later is told where the reader is.
    var refused by remember { mutableStateOf<Int?>(null) }
    var answered by remember { mutableIntStateOf(tries) }
    val retried = tries != answered
    val failure by rememberUpdatedState(line.failed)
    LaunchedEffect(tries) {
        refused = null
        if (!retried) return@LaunchedEffect
        delay(REFUSED_MS)
        if (failure != null) {
            refused = tries
            onRefused()
            snapshotFlow { failure }.first { it == null }
        }
        answered = tries
    }
    // A large font leaves the text no room beside the two buttons.
    val under = LargeFont.uploadButtonsUnder(LocalDensity.current.fontScale, LocalWindowLayout.current.heightDp)
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp)) {
        Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
            Text(line.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val failed = line.failed
            if (failed != null) {
                val reason = listOfNotNull(problemText(failed), line.maybe?.let { tr(it) }).joinToString(" ")
                val spoken = SpokenRules.about(line.name, reason)
                // Refused again on "Retry": a screen reader goes to it. A later failure does not take it away.
                ErrorLine(reason, spoken = spoken, live = !retried, modifier = if (retried) Modifier.readerAnswer(refused, spoken) else Modifier)
                if (under) {
                    FlowRow(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) { FailedUploadButtons(line, busy, rests, session, onPress) }
                }
            } else {
                val progress = line.progress
                val said = if (progress == null) {
                    str(R.string.mobile_uploads_waiting)
                } else {
                    tr(text("mobile.uploads.progress", "percent" to (progress * 100).toInt()))
                }
                val m = Modifier.fillMaxWidth().padding(top = 4.dp).semantics { stateDescription = said }
                if (progress == null) LinearProgressIndicator(modifier = m) else LinearProgressIndicator(progress = { progress }, modifier = m)
            }
        }
        if (line.failed != null) {
            if (!under) FailedUploadButtons(line, busy, rests, session, onPress)
        } else {
            IconButton(onClick = { if (!busy) session.cancelUpload(line.id) }, modifier = Modifier.semantics { if (busy) stateDescription = working }) {
                Icon(AppIcons.Close, contentDescription = tr(text("mobile.uploads.cancel", "name" to line.name)))
            }
        }
    }
}

/** How long after the answer to a "Retry" the upload may still show what it did before. */
private const val REFUSED_MS = 150L

/** "Retry" and "Discard" of a failed upload, read with the file's name. While its call runs they stay on (the keyboard's focus) and take no tap. "Retry" [rests] while the room's keys load. */
@Composable
private fun FailedUploadButtons(line: UploadLine, busy: Boolean, rests: Boolean, session: RoomSession, onPress: () -> Unit) {
    val retry = str(R.string.mobile_uploads_retry, line.name)
    val discard = str(R.string.mobile_uploads_discard, line.name)
    val working = str(R.string.mobile_details_busy)
    val said = Modifier.semantics { if (busy) stateDescription = working }
    TextButton(onClick = {
        if (!busy) {
            onPress()
            session.retryUpload(line.id)
        }
    }, enabled = !rests, modifier = said) {
        Text(str(R.string.room_timeline_retry), modifier = Modifier.semantics { contentDescription = retry })
    }
    TextButton(onClick = {
        if (!busy) {
            onPress()
            session.discardUpload(line.id)
        }
    }, modifier = said) {
        Text(str(R.string.room_timeline_discard), modifier = Modifier.semantics { contentDescription = discard })
    }
}
