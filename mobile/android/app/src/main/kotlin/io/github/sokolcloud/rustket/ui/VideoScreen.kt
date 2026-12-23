package io.github.sokolcloud.rustket.ui

import android.view.Gravity
import android.view.SurfaceHolder
import android.widget.FrameLayout
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.Screen
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/**
 * A video's player ([Screen.Video]): the downloaded file in the platform's `VideoView` with its
 * controls, the file's actions in the bar above. A file still downloading (or dropped meanwhile)
 * shows its progress; one the platform cannot play says so and offers "Open with" (the bar
 * saves it); a file that went says so and offers a new download. The video fits the screen with its
 * aspect kept. Back closes it and stops the video; a rotation keeps the position, and a pause.
 */
@Composable
fun VideoScreen(core: AppCore, screen: Screen.Video, padding: PaddingValues) {
    val media = screen.media
    val ref = remember(media) { FileRef(media.serverId, media.url, media.name) }
    val actor = rememberFileActor(core, ref)
    // Off the main thread: the start looks for the file on the disk.
    val start = { core.background { core.downloads(ref.serverId)?.start(ref.url, ref.name) } }
    LaunchedEffect(ref) {
        // One sound at a time in the app: the video's.
        core.audio?.stop()
        start()
    }
    LightBarIcons()
    val state = actor.state.value
    var position by rememberSaveable { mutableIntStateOf(0) }
    // Not after a pause: a turn, or coming back to the app, makes the player anew.
    var plays by rememberSaveable { mutableStateOf(true) }
    var failed by rememberSaveable { mutableStateOf(false) }
    var view by remember { mutableStateOf<VideoView?>(null) }
    // The player has its video: before that, and once its surface is gone, it plays nothing by itself.
    var ready by remember { mutableStateOf(false) }
    var controls by remember { mutableStateOf<MediaController?>(null) }
    val file = (state as? DownloadState.Done)?.file
    // Whether the downloaded file is still there, looked at off the main thread before the
    // player gets its path (a missing one would be logged by the platform with its path).
    val there by produceState<Boolean?>(null, file) {
        value = file?.let { f -> withContext(Dispatchers.IO) { File(f.path).isFile } }
    }
    LaunchedEffect(view) {
        val v = view ?: return@LaunchedEffect
        while (true) {
            delay(500)
            if (v.isPlaying) position = v.currentPosition
            if (ready) plays = v.isPlaying
        }
    }

    Box(Modifier.fillMaxSize().background(Color.Black).padding(padding)) {
        when {
            file != null && !failed && there == true -> AndroidView(
                factory = { context ->
                    val video = VideoView(context)
                    val bar = MediaController(context)
                    bar.setAnchorView(video)
                    video.setMediaController(bar)
                    controls = bar
                    video.setOnPreparedListener {
                        video.seekTo(position)
                        if (plays) video.start()
                        ready = true
                    }
                    video.holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(holder: SurfaceHolder) = Unit

                        override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            ready = false
                        }
                    })
                    video.setOnErrorListener { _, _, _ ->
                        failed = true
                        true
                    }
                    video.contentDescription = media.name ?: context.getString(R.string.room_render_file)
                    // The player starts once its surface is there, and that is made just before a frame is drawn. Compose lays
                    // the view out while it draws, after that moment: without one more frame the screen stays black.
                    video.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ -> v.postInvalidateOnAnimation() }
                    video.setVideoPath(file.path)
                    view = video
                    FrameLayout(context).apply {
                        // Exact sizes: VideoView fits the video in them with its aspect kept, centred.
                        addView(video, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT, Gravity.CENTER))
                    }
                },
                onRelease = {
                    // The controls' window goes with the screen (a rotation would leak it).
                    controls?.hide()
                    controls = null
                    view?.stopPlayback()
                    view = null
                },
                modifier = Modifier.fillMaxSize().padding(top = 56.dp),
            )
            else -> Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
                modifier = Modifier.fillMaxSize().padding(24.dp).align(Alignment.Center).widthIn(max = 480.dp),
            ) {
                when {
                    failed -> {
                        OnBlack(str(R.string.mobile_video_unplayable))
                        Button(onClick = { actor.act(FileAction.OPEN_WITH) }) { Text(str(R.string.mobile_files_open_with)) }
                    }
                    file != null && there == false -> {
                        OnBlack(str(R.string.mobile_files_gone))
                        Button(onClick = start) { Text(str(R.string.room_render_download)) }
                    }
                    file != null -> Unit
                    state is DownloadState.Failed -> {
                        OnBlack(tr(state.error))
                        Button(onClick = start) { Text(str(R.string.room_timeline_retry)) }
                    }
                    else -> {
                        val running = state as? DownloadState.Running
                        if (running != null) {
                            val line = downloadingText(running)
                            DownloadRing(running, line, Modifier.size(40.dp))
                            Text(line, color = Color.White, style = MaterialTheme.typography.bodySmall)
                        }
                        // One button for both: a screen reader and the keyboard keep their place on it.
                        val say = rememberSay()
                        val stopped = str(R.string.mobile_error_cancelled)
                        Button(
                            onClick = {
                                if (running != null) {
                                    say(stopped)
                                    core.downloads(ref.serverId)?.cancel(ref.url)
                                } else {
                                    start()
                                }
                            },
                        ) { Text(str(if (running != null) R.string.mobile_files_cancel_download else R.string.room_render_download)) }
                    }
                }
            }
        }
        MediaBar(media.name, actor, onBack = { core.back(screen) }, modifier = Modifier.align(Alignment.TopCenter))
    }
}
