package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.focused
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.requestFocus
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AudioPhase
import io.github.sokolcloud.rustket.app.AudioTimes
import io.github.sokolcloud.rustket.app.CardTap
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FailureVoices
import io.github.sokolcloud.rustket.app.FailureWatch
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileKind
import io.github.sokolcloud.rustket.app.FileMenu
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.MediaKind
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.Shown
import io.github.sokolcloud.rustket.app.TapRules
import io.github.sokolcloud.rustket.app.Track
import io.github.sokolcloud.rustket.app.text
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** The line a download in progress shows: "Downloading 1.2 MB of 4 MB", or without the total. */
@Composable
internal fun downloadingText(s: DownloadState.Running): String {
    val done = fileSize(s.done)
    val total = s.total?.let { fileSize(it) }
    return if (total != null) {
        tr(text("room_render.downloading", "received" to done, "total" to total))
    } else {
        tr(text("mobile.files.downloading", "received" to done))
    }
}

/** A determinate ring while the total is known, else a turning one; read out as [label]. */
@Composable
internal fun DownloadRing(s: DownloadState.Running, label: String, modifier: Modifier = Modifier) {
    val m = modifier.semantics { stateDescription = label }
    val fraction = s.fraction
    if (fraction != null) CircularProgressIndicator(progress = { fraction }, modifier = m) else CircularProgressIndicator(modifier = m)
}

/**
 * A file card that downloads, opens and plays ([FileCardView]). A long press is the message's
 * ([onLongPress], its menu: reply, react, delete), as anywhere else on the row; the file's own
 * menu (Save to phone, Share, Open with) is on the three-dot button, unless [menu] is false (a
 * card on a sheet: what the menu says would be under it).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun FileCard(
    f: Shown.FileCard,
    ref: FileRef,
    media: MediaContext,
    onLongPress: (() -> Unit)? = null,
    longPressLabel: String? = null,
    menu: Boolean = true,
) {
    val core = media.core
    val actor = rememberFileActor(core, ref, play = if (f.kind == FileKind.VIDEO) {
        { core.openMedia(OpenMedia(media.place.room, media.place.thread, MediaKind.VIDEO, ref.url, ref.name)) }
    } else {
        null
    })
    val state = actor.state.value
    val fileThere = rememberFileThere(state)
    val track = remember(ref, media.place) { Track(ref.serverId, ref.url, ref.name, media.place) }
    val audio = core.audio
    val sound = if (f.kind == FileKind.AUDIO && audio != null) {
        audio.state.collectAsStateWithLifecycle().value?.takeIf { it.track == track }
    } else {
        null
    }
    val tap = TapRules.card(f.kind, ref.url, state, fileThere)
    // How often a sound was started here ([SayFailure]); a file's tries are its actor's.
    var plays by remember(ref) { mutableIntStateOf(0) }
    val say = rememberSay()
    val stopped = str(R.string.mobile_error_cancelled)
    val onTap: () -> Unit = {
        if (TapRules.stops(state, sound?.phase)) say(stopped)
        when (tap) {
            CardTap.NONE -> Unit
            CardTap.CANCEL -> core.downloads(ref.serverId)?.cancel(ref.url)
            CardTap.DOWNLOAD, CardTap.OPEN_FILE -> if (f.kind == FileKind.VIDEO) actor.play() else actor.act(FileAction.OPEN)
            CardTap.OPEN_VIDEO -> actor.play()
            CardTap.AUDIO -> if (state is DownloadState.Running) {
                core.downloads(ref.serverId)?.cancel(ref.url)
            } else {
                plays++
                audio?.toggle(track)
            }
        }
    }
    val tapLabel = TapRules.label(f.kind, state, tap, sound?.phase)?.let { tr(it) }
    val failure = (state as? DownloadState.Failed)?.error ?: (sound?.phase as? AudioPhase.Failed)?.error
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier
            .widthIn(max = 360.dp)
            .then(
                if (tapLabel != null) {
                    (if (f.kind == FileKind.VIDEO) Modifier.readerBackFrom(ref.url) else Modifier).combinedClickable(
                        onClickLabel = tapLabel,
                        role = Role.Button,
                        onLongClickLabel = longPressLabel,
                        onLongClick = onLongPress,
                        onClick = onTap,
                    )
                } else if (failure != null) {
                    // A sound that cannot be played. Not a disabled one: it takes the press all
                    // the same, and the row's long press (the message's menu) would never come.
                    // Still a screen reader's stop: it may stand here when the sound fails.
                    Modifier.semantics(mergeDescendants = true) {
                        if (onLongPress != null) {
                            onLongClick(label = longPressLabel) {
                                onLongPress()
                                true
                            }
                        }
                    }
                } else {
                    Modifier
                },
            ),
    ) {
        SayFailure(core.failureVoices, ref, failure?.let { tr(it) }, actor.tries.value + plays)
        // A sound's card keeps one size in every state: one line under its name, its failure in
        // the seek row's place.
        val player = f.kind == FileKind.AUDIO && audio != null
        Column(Modifier.padding(start = 10.dp, top = 4.dp, bottom = 4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    when {
                        // Also while it downloads: a ring in its place would take the focus of who pressed it.
                        f.kind == FileKind.AUDIO -> PlayButton(sound?.phase, state as? DownloadState.Running, tapLabel, failure?.let { tr(it) }, onTap)
                        state is DownloadState.Running -> DownloadRing(state, downloadingText(state), Modifier.size(32.dp))
                        else -> KindMark(f.kind)
                    }
                }
                Spacer(Modifier.width(6.dp))
                Box(Modifier.weight(1f)) {
                    val below = when {
                        state is DownloadState.Running -> downloadingText(state)
                        failure != null && !player -> tr(failure)
                        else -> null
                    }
                    FileLines(f, below, error = failure != null && !player, maxLines = if (player) 1 else 3)
                }
                if (menu) FileMenuButton(actor)
            }
            // The seek row's place is there from the start (disabled until the sound is ready),
            // so that nothing moves under the finger when a sound starts.
            if (player) {
                val ready = sound != null && (sound.phase == AudioPhase.Playing || sound.phase == AudioPhase.Paused)
                if (failure != null) {
                    Box(Modifier.heightIn(min = 48.dp).padding(end = 10.dp), contentAlignment = Alignment.CenterStart) {
                        Text(
                            tr(failure),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            // The button without a tap says it: not a second time with the card.
                            modifier = if (tapLabel == null) Modifier.clearAndSetSemantics {} else Modifier,
                        )
                    }
                } else {
                    Seek(track, ready, ready && sound?.phase == AudioPhase.Playing, sound?.durationMs.takeIf { ready }, media)
                }
            }
        }
    }
}

/**
 * Says [failure], a download's or a sound's, when it happens while the card of [ref] is on screen
 * ([FailureWatch]): its line on the card is not live inside the card's own stop. [tries]: how often
 * the user started it here; of several cards of one file only the one tried last speaks ([FailureVoices]).
 */
@Composable
internal fun SayFailure(voices: FailureVoices, ref: FileRef, failure: String?, tries: Int) {
    val say = rememberSay()
    val watch = remember(ref) { FailureWatch(tries) }
    DisposableEffect(voices, ref, watch) { onDispose { voices.gone(ref, watch) } }
    LaunchedEffect(watch, failure, tries) {
        if (watch.tried(tries)) {
            voices.tried(ref, watch)
            // The old failure still shows; it goes at once, or the new one is the same.
            if (failure != null) delay(TRY_MS)
        }
        if (watch.next(failure != null) && voices.take(ref, watch)) failure?.let(say)
    }
}

internal const val TRY_MS = 1_000L

/** Whether [state]'s downloaded file is still on the disk, looked at off the main thread (false until known). */
@Composable
internal fun rememberFileThere(state: DownloadState): Boolean {
    val there by produceState(false, state) {
        value = state is DownloadState.Done && withContext(Dispatchers.IO) { File(state.file.path).isFile }
    }
    return there
}

/** The three-dot button and the file's menu ([FileMenu.actions]: Save to phone, Share, Open with), each downloading first when needed. */
@Composable
internal fun FileMenuButton(actor: FileActor, tint: Color = Color.Unspecified) {
    var menu by remember { mutableStateOf(false) }
    val label = actor.ref.name?.let { str(R.string.mobile_files_menu_of, it) } ?: str(R.string.mobile_files_menu)
    Box {
        IconButton(onClick = { menu = true }) {
            Icon(AppIcons.More, contentDescription = label, tint = if (tint == Color.Unspecified) LocalContentColor.current else tint)
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            for (action in FileMenu.actions) {
                val (label, icon) = when (action) {
                    FileAction.SAVE -> R.string.mobile_files_save to AppIcons.Save
                    FileAction.SHARE -> R.string.mobile_files_share to AppIcons.Share
                    FileAction.OPEN_WITH -> R.string.mobile_files_open_with to AppIcons.OpenWith
                    FileAction.OPEN -> R.string.room_render_open_file to AppIcons.File
                }
                MenuItem(label, icon) {
                    menu = false
                    actor.act(action)
                }
            }
        }
    }
}

@Composable
private fun MenuItem(label: Int, icon: androidx.compose.ui.graphics.vector.ImageVector, onClick: () -> Unit) {
    DropdownMenuItem(text = { Text(str(label)) }, leadingIcon = { Icon(icon, contentDescription = null) }, onClick = onClick)
}

/**
 * The sound's play or pause button, with its state read out, a ring in it while the sound is
 * downloaded ([download]) or prepared; [label] is what its tap does. Null: the sound cannot be
 * played, and nothing takes the press (a disabled button would keep the long press from the row).
 * One that failed when it was tapped ([failure]) stays the same button for a screen reader, now a
 * disabled one that says why.
 */
@Composable
private fun PlayButton(phase: AudioPhase?, download: DownloadState.Running?, label: String?, failure: String?, onClick: () -> Unit) {
    if (label == null && failure == null) {
        Icon(AppIcons.Play, contentDescription = str(R.string.preview_audio), tint = LocalContentColor.current.copy(alpha = 0.38f))
        return
    }
    val playing = phase == AudioPhase.Playing
    val loading = phase == AudioPhase.Downloading || phase == AudioPhase.Preparing
    val stateText = if (download != null) downloadingText(download) else str(
        when {
            loading -> R.string.sidebar_thread_loading
            playing -> R.string.mobile_audio_playing
            else -> R.string.mobile_audio_paused
        },
    )
    val name = label ?: str(R.string.room_render_play)
    val shape = IconButtonDefaults.standardShape
    val tap = if (label != null) {
        Modifier
            .semantics { stateDescription = stateText }
            .clickable(interactionSource = null, indication = ripple(focusRingShape = shape), role = Role.Button, onClick = onClick)
    } else {
        Modifier.semantics(mergeDescendants = true) {
            role = Role.Button
            disabled()
            failure?.let { stateDescription = it }
        }
    }
    // Material's `IconButton`, whose node would go with the button.
    Box(
        Modifier.minimumInteractiveComponentSize().size(IconButtonDefaults.smallContainerSize()).clip(shape).then(tap),
        contentAlignment = Alignment.Center,
    ) {
        when {
            label == null -> Icon(AppIcons.Play, contentDescription = name, tint = LocalContentColor.current.copy(alpha = 0.38f))
            download != null -> DownloadRing(download, stateText, Modifier.clearAndSetSemantics { contentDescription = name }.size(32.dp))
            loading -> CircularProgressIndicator(modifier = Modifier.clearAndSetSemantics { contentDescription = name }.size(24.dp))
            else -> Icon(
                if (playing) AppIcons.Pause else AppIcons.Play,
                contentDescription = name,
                tint = MaterialTheme.colorScheme.primary,
            )
        }
    }
}

/**
 * The seek bar with the position and the length; the position is read from the player while it
 * plays. Drawn (disabled, at 0) before the sound is [ready], so that the card never changes
 * height; at least 48 dp high, the bar's touch target.
 */
@Composable
private fun Seek(track: Track, ready: Boolean, playing: Boolean, durationMs: Long?, media: MediaContext) {
    val audio = media.core.audio ?: return
    val length = durationMs ?: 0L
    var position by remember(track) { mutableLongStateOf(0L) }
    var dragging by remember(track) { mutableStateOf(false) }
    val slider = remember(track, length) { SliderState(0f, 0, 0f..length.toFloat().coerceAtLeast(1f)) }
    LaunchedEffect(track, ready, playing) {
        position = if (ready) audio.position(track) else 0L
        while (playing) {
            delay(250)
            if (!dragging) position = audio.position(track)
        }
    }
    SideEffect { if (!dragging) slider.value = position.toFloat().coerceIn(0f, length.toFloat().coerceAtLeast(0f)) }
    val shown = if (dragging) slider.value.toLong() else position
    val times = if (length > 0) {
        tr(text("mobile.audio.time", "position" to AudioTimes.format(shown), "length" to AudioTimes.format(length)))
    } else {
        AudioTimes.format(shown)
    }
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(end = 10.dp)) {
        val label = str(R.string.mobile_audio_position)
        val enabled = ready && length > 0
        val change = { to: Float ->
            dragging = true
            slider.value = to
        }
        val finish = {
            val to = slider.value.toLong()
            audio.seek(track, to)
            position = to
            dragging = false
        }
        // Its own semantics hide Material's, which tell a screen reader where the keyboard is.
        val source = remember { MutableInteractionSource() }
        val hasFocus by source.collectIsFocusedAsState()
        val focus = remember { FocusRequester() }
        Slider(
            state = slider,
            enabled = enabled,
            interactionSource = source,
            onValueChange = change,
            onValueChangeFinished = finish,
            // One stop, its semantics its own as a whole: with the thumb's place inside, the name is not read.
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).focusRequester(focus).semantics(mergeDescendants = true) {}.clearAndSetSemantics {
                contentDescription = label
                stateDescription = times
                progressBarRangeInfo = ProgressBarRangeInfo(slider.value, 0f..length.toFloat().coerceAtLeast(1f))
                if (enabled) {
                    focused = hasFocus
                    requestFocus { focus.requestFocus() }
                    setProgress {
                        val to = it.coerceIn(0f, length.toFloat())
                        if (to == slider.value) return@setProgress false
                        change(to)
                        finish()
                        true
                    }
                } else {
                    disabled()
                }
            },
        )
        Spacer(Modifier.width(8.dp))
        Text(times, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
    }
}
