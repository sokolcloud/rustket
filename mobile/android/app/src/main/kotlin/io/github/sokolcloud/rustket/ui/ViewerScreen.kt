package io.github.sokolcloud.rustket.ui

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.net.ConnectivityManager
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculateCentroidSize
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AheadRules
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Decoding
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileBytes
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.OlderPictures
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.PictureFrames
import io.github.sokolcloud.rustket.app.PictureHeader
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SwipeRules
import io.github.sokolcloud.rustket.app.Turn
import io.github.sokolcloud.rustket.app.ViewedPicture
import io.github.sokolcloud.rustket.app.ViewerDecode
import io.github.sokolcloud.rustket.app.ViewerDecoder
import io.github.sokolcloud.rustket.app.ViewerKey
import io.github.sokolcloud.rustket.app.ViewerLoads
import io.github.sokolcloud.rustket.app.ViewerPlace
import io.github.sokolcloud.rustket.app.ViewerRetry
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.app.Zoom
import io.github.sokolcloud.rustket.app.ZoomRules
import io.github.sokolcloud.rustket.decoder.Decoded as InProcess
import io.github.sokolcloud.rustket.decoder.PictureDecoder
import io.github.sokolcloud.rustket.decoder.PictureRequest
import io.github.sokolcloud.rustket.decoder.PictureSource
import io.github.sokolcloud.rustket.decoder.Player
import io.github.sokolcloud.rustket.decoder.Wire
import java.io.File
import java.io.FileNotFoundException
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The viewer's picture once decoded. */
internal sealed interface Decoded {
    /** A still picture; recycled when the viewer stops or leaves it ([ViewedPicture]). */
    class Still(val bitmap: Bitmap) : Decoded {
        // Taken now: a recycled bitmap has none.
        val size = Size(bitmap.width.toFloat(), bitmap.height.toFloat())
        val image = bitmap.asImageBitmap()
    }

    /** A GIF or WebP that may move (API 28+): [player] says whether it does, once it runs. */
    class Moving(val player: Player<Bitmap>) : Decoded

    /** Not a raster picture this viewer decodes, too large, broken or out of memory: the file's actions instead. */
    data object FileOnly : Decoded

    /** The downloaded file went (a sign-out, the facade's cleaning): a sentence and a new download. */
    data object Gone : Decoded

    /** Not decoded for now, for want of a picture process ([noProcess]) or over the picture itself: a sentence and a way to ask again. */
    data class NotNow(val noProcess: Boolean) : Decoded
}

/**
 * [file] for [ViewerRules.decode]: a still picture is decoded, sampled down, in the picture process
 * ([decoder]; HEIC and AVIF as [PictureDecoder] says), which reads the file itself; a GIF or WebP that moves
 * is played by a process of its own, unless a [still] picture is wanted of it. [asked]: a person tapped for it.
 */
internal class ViewerFileDecoder(
    private val file: LocalFile,
    private val decoder: PictureDecoder<Bitmap>?,
    private val asked: Boolean = false,
    private val still: Boolean = false,
) : ViewerDecoder<Decoded> {
    private val header by lazy { FileBytes.header(file.path) }

    override fun exists(): Boolean = File(file.path).isFile

    override fun header(): PictureHeader = header

    override suspend fun decode(plan: (width: Int, height: Int) -> ViewerDecode.Decode?): Decoded? {
        if (!still && ViewerRules.moves(file.contentType, header)) player(plan)?.let { return Decoded.Moving(it) }
        val request = request(ViewerRules.MAX_DECODED, asked, plan)
        val answer = decoder?.decode(request) ?: InProcess.NoDecoder
        if (answer !is InProcess.Picture && !exists()) throw FileNotFoundException()
        return when (answer) {
            is InProcess.Picture -> Decoded.Still(answer.picture)
            InProcess.Cannot -> null
            InProcess.NoDecoder -> Decoded.NotNow(noProcess = true)
            is InProcess.Resting, InProcess.Passing -> Decoded.NotNow(noProcess = false)
        }
    }

    private fun request(side: Int, asked: Boolean, plan: (width: Int, height: Int) -> ViewerDecode.Decode?) =
        PictureRequest(PictureSource.OnDisk(File(file.path)), header.heavy, PictureFrames.limit(), side, asked, front = true) { w, h ->
            plan(w, h)?.let { Wire.Plan(it.sample, Wire.VIEW, side, small = false) }
        }

    /** It plays at once, unless the person switched animations off in the system. */
    private fun player(plan: (width: Int, height: Int) -> ViewerDecode.Decode?): Player<Bitmap>? =
        decoder?.player(plays = ValueAnimator.areAnimatorsEnabled()) { asked -> request(Wire.PLAYED, asked, plan) }
}

/** [file] decoded for the viewer, off the main thread ([ViewerRules.decode]): never an SVG, never what is not a picture, never the end of the process. */
private suspend fun decodeForViewer(file: LocalFile, decoder: PictureDecoder<Bitmap>?, retry: ViewerRetry, still: Boolean): Decoded =
    ViewerRules.decode(file.contentType, ViewerFileDecoder(file, decoder, retry.asked, still), Decoded.FileOnly, Decoded.Gone)
        // Without a process the tap still stands.
        .also { if ((it as? Decoded.NotNow)?.noProcess != true) retry.ran() }

/** What a decode no longer wanted holds: a still bitmap is recycled. */
private fun free(d: Decoded) {
    if (d is Decoded.Still) d.bitmap.recycle()
}

/**
 * The still picture of [viewed], and [thumb] in its size while the bitmap is dropped: one painter all
 * the time, so that the zoom stays when the screen comes back.
 */
private class StillPainter(private val viewed: ViewedPicture<Decoded>, private val thumb: () -> ImageBitmap?) : Painter() {
    override val intrinsicSize: Size
        get() = (viewed.decoded as? Decoded.Still)?.size ?: Size.Unspecified

    override fun DrawScope.onDraw() {
        val image = if (viewed.dropped) thumb() else (viewed.decoded as? Decoded.Still)?.image
        if (image != null) drawImage(image, dstSize = IntSize(size.width.roundToInt(), size.height.roundToInt()))
    }
}

private val MAIN = Handler(Looper.getMainLooper())

/** The frames of [player] as they come ([follow]). */
private class FramePainter(private val player: Player<Bitmap>) : Painter() {
    private var frame by mutableStateOf<Player.Frame<Bitmap>?>(null)

    /** The last one [Player.drawn] was told of. */
    private var told: Player.Frame<Bitmap>? = null

    /** Of its own, and the same for all frames: what is laid out by it is not laid out for each. */
    override var intrinsicSize: Size by mutableStateOf(Size.Unspecified)
        private set

    /** The first frame is there. */
    val begun: Boolean get() = intrinsicSize != Size.Unspecified

    override fun DrawScope.onDraw() {
        val frame = frame ?: return
        drawImage(frame.picture.asImageBitmap(), dstSize = IntSize(size.width.roundToInt(), size.height.roundToInt()))
        // After this pass, which hands over what is drawn now, nobody reads the frame before any more.
        if (told !== frame) MAIN.post { player.drawn(frame) }
        told = frame
    }

    /** Shows each frame; the next one is not written before this one was drawn. */
    suspend fun follow() = player.frame.filterNotNull().collect {
        frame = it
        intrinsicSize = Size(it.picture.width.toFloat(), it.picture.height.toFloat())
        player.shows(it)
    }

    /** Draws nothing from here on; the pictures go. */
    fun clear() {
        frame = null
        intrinsicSize = Size.Unspecified
        player.clear()
    }
}

/**
 * A picture full screen ([Screen.Viewer]): the timeline's thumbnail at once, replaced by the
 * original once its download (at most [ViewerRules.MAX_BYTES] to decode; the file's actions
 * download it whole) is done and decoded; progress
 * meanwhile, a failure with a retry (the thumbnail stays). Pinch zoom up to 8×, pan inside the
 * edges, a double tap between fitted and 2.5× ([ZoomRules]); a tap hides and shows the top bar
 * (the name, Save, Share, "Open with"). Back closes it; the bitmap is freed when it is left, and
 * while the screen is stopped ([ViewedPicture]). A swipe over a picture that is not zoomed, the arrow
 * keys and a screen reader's actions go on to the older or newer one ([AppCore.pictures]): only the
 * shown one is decoded, and at most one further on the way is downloaded beforehand ([ViewerLoads]).
 */
@Composable
fun ViewerScreen(core: AppCore, screen: Screen.Viewer, padding: PaddingValues) {
    val media = screen.media
    val ref = remember(media) { FileRef(media.serverId, media.url, media.name) }
    // Save, Share and "Open with" want the original whatever its size; only the decode is capped.
    val actor = rememberFileActor(core, ref, ViewerRules.cap(FileAction.SAVE), core.viewerFile)
    val decodeCap = ViewerRules.cap(null)
    val loads = remember(core, media.serverId) { core.downloads(media.serverId)?.let { ViewerLoads(it, decodeCap) } }
    val startDecodable = { core.background { loads?.load(ref) } }
    val turner by core.pictures.collectAsStateWithLifecycle()
    val place = turner?.state?.collectAsStateWithLifecycle()?.value?.takeIf { it.media == media } ?: ViewerPlace(media)
    val turn: (Turn) -> Unit = { way -> turner?.turn(way) }
    ServeWaitingFile(core, ref.takeUnless { place.gone })
    // Opening is the tap that asks: a failed download is tried again too (off the main thread:
    // the start looks for the file on the disk).
    val decoder = LocalPictureDecoder.current
    LaunchedEffect(ref) {
        loads?.want(ref)
        startDecodable()
        // Its process starts beside the download.
        decoder?.expect()
    }
    LightBarIcons()
    val state = actor.state.value
    val done = (state as? DownloadState.Done)?.file
    val context = LocalContext.current
    LaunchedEffect(ref, done, place.ahead) {
        val next = AheadRules.fetch(place.ahead, done != null, metered(context))?.let { FileRef(it.serverId, it.url, it.name) }
        loads?.want(ref, next)
        if (next != null) core.background { loads?.load(next) }
    }
    DisposableEffect(loads) { onDispose { loads?.leave() } }
    val thumb = media.thumb?.let { url -> media.box?.let { box -> rememberPicture(media.serverId, url, box.longerDp.dp) } }
    val thumbBitmap = ((thumb?.value as? PictureState.Loaded)?.picture as? Picture.Bitmap)?.image
    val latestThumb by rememberUpdatedState(thumbBitmap)
    // Without a thumbnail there is nothing to stay with: the file's actions then.
    val retry = remember(ref, done) { ViewerRetry(decoder?.available ?: emptyFlow()) }
    // What was to move and showed not even a first frame: its still picture, and the player for its button.
    var asStill by remember(ref, done) { mutableStateOf<Player<Bitmap>?>(null) }
    val still = asStill != null
    val viewed = remember(ref, done, still) {
        ViewedPicture<Decoded>(
            { it is Decoded.Still },
            ::free,
            failed = { it == Decoded.FileOnly && latestThumb != null },
            later = { (it as? Decoded.NotNow)?.let { no -> suspend { retry.wait(no.noProcess) } } },
        )
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(viewed, lifecycle) {
        val f = done ?: return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            viewed.whileStarted { Decoding.keepOrFree(Dispatchers.Default, ::free) { decodeForViewer(f, decoder, retry, still) } }
        }
    }
    val moving = (asStill ?: (viewed.decoded as? Decoded.Moving)?.player)?.takeUnless { place.gone }?.let { p -> remember(p) { FramePainter(p) to p } }
    LaunchedEffect(moving, lifecycle) {
        val (painter, player) = moving ?: return@LaunchedEffect
        // Left or stopped, its process ends at once; back again it begins anew, its last frame staying until then.
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            launch { painter.follow() }
            withContext(Dispatchers.Default) { player.run(still = { asStill = player }) }
        }
    }
    DisposableEffect(moving) { onDispose { moving?.first?.clear() } }
    val plays = moving?.first?.takeIf { it.begun }
    val playing = moving?.second?.button?.collectAsStateWithLifecycle()?.value
    // Nothing yet, as long as it is not known to move.
    val decoded = viewed.decoded.takeUnless { it is Decoded.Moving }
    var bar by rememberSaveable { mutableStateOf(true) }
    // "Retry" goes while it tries: a screen reader is sent to the next failure, which it would cut off itself.
    val failureStop = rememberReaderStop()
    var tries by remember(ref) { mutableIntStateOf(0) }
    var tried by remember(ref) { mutableIntStateOf(0) }
    val failed = state as? DownloadState.Failed
    val notNow = viewed.putOff && plays == null
    val why = failed?.let { tr(it.error) } ?: if (notNow) str(R.string.mobile_viewer_not_now) else null
    val reader = rememberTouchExploration()
    val say = rememberSay()
    LaunchedEffect(failed, notNow, tries) {
        val again = tried != tries
        tried = tries
        if (why == null || tries == 0) return@LaunchedEffect
        // The old failure still shows; it goes at once, or the new one is the same.
        if (again) delay(TRY_MS)
        failureStop.takeOr { say(why) }
    }

    // The pane's title says the name.
    val where = place.where?.let { tr(it) }
    var seen by remember { mutableStateOf(ref) }
    LaunchedEffect(ref) {
        if (seen == ref) return@LaunchedEffect
        seen = ref
        if (where != null && reader()) say(where)
    }

    Box(Modifier.fillMaxSize().background(Color.Black).padding(padding)) {
        val picture = if (place.gone) null else plays ?: when (decoded) {
            is Decoded.Still -> remember(viewed) { StillPainter(viewed) { latestThumb } }
            Decoded.FileOnly, Decoded.Gone -> null
            // Put off, it is not the answer that stays.
            is Decoded.Moving, is Decoded.NotNow, null -> thumbBitmap?.let { remember(it) { BitmapPainter(it) } }
        }
        // One call for all three, also without one: the next picture takes the place and the focus of the last.
        Zoomable(picture ?: NoPicture, media, place, turn, stay = { turner?.stay() }, onTap = { bar = !bar })
        if (place.gone) {
            OnBlack(str(R.string.room_timeline_image_gone), modifier = Modifier.align(Alignment.Center).padding(24.dp))
        } else if (plays == null && decoded == Decoded.FileOnly) {
            NotAPicture(media, actor)
        } else if (plays == null && decoded == Decoded.Gone) {
            FileGone(onDownload = startDecodable)
        }
        if (!place.gone && plays == null && (decoded == null || viewed.dropped)) {
            // Over the thumbnail white words need a ground of their own.
            val worded = state is DownloadState.Running || state is DownloadState.Failed || notNow
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(24.dp)
                    .widthIn(max = 480.dp)
                    .then(if (worded) Modifier.background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(8.dp)).padding(12.dp) else Modifier),
            ) {
                when (state) {
                    is DownloadState.Running -> {
                        val line = downloadingText(state)
                        DownloadRing(state, line, Modifier.size(40.dp))
                        Text(line, color = Color.White, style = MaterialTheme.typography.bodySmall)
                    }
                    is DownloadState.Failed -> {
                        OnBlack(tr(state.error), live = tries == 0 || !reader(), modifier = Modifier.readerStop(failureStop))
                        Button(onClick = { tries++; startDecodable() }) {
                            Text(str(R.string.room_timeline_retry))
                        }
                    }
                    // Downloaded, being decoded (again) or put off; or idle until the start above.
                    else -> if (notNow) {
                        OnBlack(str(R.string.mobile_viewer_not_now), live = tries == 0 || !reader(), modifier = Modifier.readerStop(failureStop))
                        Button(onClick = {
                            tries++
                            retry.tap()
                            decoder?.asked()
                        }) {
                            Text(str(R.string.room_timeline_retry))
                        }
                    } else if (thumbBitmap == null) DownloadRing(DownloadState.Running(0, null), str(R.string.mobile_viewer_loading), Modifier.size(40.dp))
                }
            }
        }
        if (bar || place.gone || plays == null && (decoded == Decoded.FileOnly || decoded == Decoded.Gone)) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.align(Alignment.TopCenter)) {
                MediaBar(
                    media.name,
                    actor.takeUnless { place.gone },
                    onBack = { core.back(screen) },
                    playing = playing,
                    onPlayPause = { moving?.second?.toggle() },
                )
                if (where != null) UnderBar(where)
                when (place.older) {
                    OlderPictures.LOADING -> UnderBar(str(R.string.room_timeline_loading_older), live = true)
                    OlderPictures.FAILED -> UnderBar(str(R.string.room_timeline_history_failed), live = true)
                    else -> Unit
                }
            }
        }
    }
}

/** A picture that is not there (yet): nothing is drawn. */
private data object NoPicture : Painter() {
    override val intrinsicSize: Size get() = Size.Unspecified

    override fun DrawScope.onDraw() = Unit
}

private fun metered(context: Context): Boolean =
    context.getSystemService(ConnectivityManager::class.java)?.isActiveNetworkMetered != false

/** A short line under the bar: the picture's place, or what is with the older ones ([live]: said as it appears). */
@Composable
private fun UnderBar(text: String, live: Boolean = false) {
    Text(
        text,
        color = Color.White,
        style = MaterialTheme.typography.labelLarge,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .padding(top = 8.dp)
            .background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(8.dp))
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .semantics { if (live) liveRegion = LiveRegionMode.Polite },
    )
}

/** A sentence on the viewer's and the video's black, said when it appears ([live]). */
@Composable
internal fun OnBlack(text: String, modifier: Modifier = Modifier, live: Boolean = true) {
    Text(text, color = Color.White, textAlign = TextAlign.Center, modifier = modifier.semantics { if (live) liveRegion = LiveRegionMode.Polite })
}

/** The bar over a picture or video: back, the file's name, play or pause of a moving picture ([playing] not null), and its actions (none without [actor]). */
@Composable
internal fun MediaBar(
    name: String?,
    actor: FileActor?,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    playing: Boolean? = null,
    onPlayPause: () -> Unit = {},
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier.fillMaxWidth().background(Color.Black.copy(alpha = 0.6f)).padding(horizontal = 4.dp),
    ) {
        IconButton(onClick = onBack) { Icon(AppIcons.Back, contentDescription = str(R.string.login_back), tint = Color.White) }
        Text(
            name ?: str(R.string.room_render_file),
            color = Color.White,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.weight(1f).semantics { heading() },
        )
        if (playing != null) {
            IconButton(onClick = onPlayPause) {
                Icon(
                    if (playing) AppIcons.Pause else AppIcons.Play,
                    contentDescription = str(if (playing) R.string.mobile_viewer_pause else R.string.mobile_viewer_play),
                    tint = Color.White,
                )
            }
        }
        if (actor == null) return@Row
        IconButton(onClick = { actor.act(FileAction.SAVE) }) { Icon(AppIcons.Save, contentDescription = str(R.string.mobile_files_save), tint = Color.White) }
        IconButton(onClick = { actor.act(FileAction.SHARE) }) { Icon(AppIcons.Share, contentDescription = str(R.string.mobile_files_share), tint = Color.White) }
        IconButton(onClick = { actor.act(FileAction.OPEN_WITH) }) {
            Icon(AppIcons.OpenWith, contentDescription = str(R.string.mobile_files_open_with), tint = Color.White)
        }
    }
}

/** A file the viewer does not decode: its name and the file's actions. */
@Composable
private fun NotAPicture(media: OpenMedia, actor: FileActor) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        modifier = Modifier.fillMaxSize().padding(24.dp),
    ) {
        Icon(AppIcons.File, contentDescription = null, tint = Color.White, modifier = Modifier.size(48.dp))
        media.name?.let { Text(it, color = Color.White, textAlign = TextAlign.Center, maxLines = 3, overflow = TextOverflow.Ellipsis) }
        OnBlack(str(R.string.mobile_viewer_not_a_picture))
        Button(onClick = { actor.act(FileAction.OPEN_WITH) }) { Text(str(R.string.mobile_files_open_with)) }
        Button(onClick = { actor.act(FileAction.SAVE) }) { Text(str(R.string.mobile_files_save)) }
        Button(onClick = { actor.act(FileAction.SHARE) }) { Text(str(R.string.mobile_files_share)) }
    }
}

/** A downloaded file that is no longer on the disk: the app's sentence and a new download. */
@Composable
internal fun FileGone(onDownload: () -> Unit) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        modifier = Modifier.fillMaxSize().padding(24.dp),
    ) {
        OnBlack(str(R.string.mobile_files_gone))
        Button(onClick = onDownload) { Text(str(R.string.room_render_download)) }
    }
}

/** The system bars for a black screen (true), or as the app's look has them again (`MainActivity.applyBars`). */
val LocalBlackBars = staticCompositionLocalOf<(Boolean) -> Unit> { {} }

/**
 * While shown: light status-bar and navigation-bar icons over a black screen (the viewer's, the
 * video's), and the dark look's ground behind the navigation bar. Through the activity's own call:
 * from Android 15 on that ground is a view of `enableEdgeToEdge`, not the window's colour.
 */
@Composable
internal fun LightBarIcons() {
    val bars = LocalBlackBars.current
    DisposableEffect(bars) {
        bars(true)
        onDispose { bars(false) }
    }
}

/**
 * [painter] fitted into the screen, with pinch zoom, pan and a double tap ([ZoomRules]); a tap calls
 * [onTap]. A screen reader hears the zoom and has an action for it and for each side with more of a
 * zoomed picture; a keyboard has + and −, the arrows while it is zoomed, and Enter for the tap.
 * Not zoomed, a swipe, the left and right arrows and two actions go to the picture before or after it
 * in its row ([place], [turn]; [SwipeRules]), which starts fitted. [stay]: the person zooms or moves this one.
 */
@Composable
private fun Zoomable(painter: Painter, media: OpenMedia, place: ViewerPlace, turn: (Turn) -> Unit, stay: () -> Unit, onTap: () -> Unit) {
    var box by remember { mutableStateOf(IntSize.Zero) }
    var zoom by remember(painter, media) { mutableStateOf(Zoom()) }
    val latestStay by rememberUpdatedState(stay)
    fun change(to: Zoom) {
        if (to != zoom) latestStay()
        zoom = to
    }
    fun fit(): Pair<Float, Float> {
        val size = painter.intrinsicSize
        if (size == Size.Unspecified) return 0f to 0f
        return ZoomRules.fitted(size.width, size.height, box.width.toFloat(), box.height.toFloat())
    }
    val (fitW, fitH) = fit()
    val boxW = box.width.toFloat()
    val boxH = box.height.toFloat()
    val sides = listOf(
        ViewerKey.LEFT to str(R.string.mobile_viewer_move_left),
        ViewerKey.RIGHT to str(R.string.mobile_viewer_move_right),
        ViewerKey.UP to str(R.string.mobile_viewer_move_up),
        ViewerKey.DOWN to str(R.string.mobile_viewer_move_down),
    )
    val locale = LocalConfiguration.current.locales[0]
    val numbers = remember(locale) { android.icu.text.NumberFormat.getInstance(locale) }
    // Changes by the half, not with each frame of a pinch.
    val half by remember(painter) { derivedStateOf { ZoomRules.times(zoom.scale) } }
    val times = str(R.string.mobile_viewer_scale, numbers.format(half))
    var focused by remember { mutableStateOf(false) }
    // How far a finger has drawn the picture aside.
    var aside by remember(media) { mutableFloatStateOf(0f) }
    val latest by rememberUpdatedState(place)
    val latestTurn by rememberUpdatedState(turn)
    val latestTap by rememberUpdatedState(onTap)
    // Through these a touch goes on when the thumbnail or the whole picture arrives under it.
    val isZoomed by rememberUpdatedState { zoom.zoomed && painter !== NoPicture }
    val doubleTap by rememberUpdatedState { at: Offset ->
        val (w, h) = fit()
        change(ZoomRules.doubleTap(zoom, at.x, at.y, w, h, box.width.toFloat(), box.height.toFloat()))
    }
    val transform by rememberUpdatedState { centroid: Offset, pan: Offset, factor: Float ->
        val (w, h) = fit()
        change(ZoomRules.gesture(zoom, factor, pan.x, pan.y, centroid.x, centroid.y, w, h, box.width.toFloat(), box.height.toFloat()))
    }
    val turns = listOf(
        Turn.OLDER to str(R.string.room_timeline_image_previous),
        Turn.NEWER to str(R.string.room_timeline_image_next),
    )
    val focus = remember { FocusRequester() }
    val input = LocalInputModeManager.current
    LaunchedEffect(Unit) {
        // The arrows work from the start.
        if (input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        withFrameNanos {}
        focus.requestFocus()
    }
    val zoomLabel = str(R.string.mobile_viewer_zoom)
    val barLabel = str(R.string.mobile_viewer_toggle_bar)
    val description = media.name ?: str(R.string.preview_image)
    Image(
        painter = painter,
        contentDescription = null,
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { box = it }
            .semantics {
                contentDescription = description
                stateDescription = times
                onClick(label = barLabel) {
                    onTap()
                    true
                }
                customActions = listOf(
                    CustomAccessibilityAction(zoomLabel) {
                        val (w, h) = fit()
                        change(ZoomRules.doubleTap(zoom, box.width / 2f, box.height / 2f, w, h, box.width.toFloat(), box.height.toFloat()))
                        true
                    },
                ) + sides.mapNotNull { (side, label) ->
                    // Only the sides with more of the picture.
                    ZoomRules.move(zoom, side, fitW, fitH, boxW, boxH)?.let {
                        CustomAccessibilityAction(label) {
                            ZoomRules.move(zoom, side, fitW, fitH, boxW, boxH)?.let { next -> change(next) } != null
                        }
                    }
                } + turns.filter { (way, _) -> place.can(way) }.map { (way, label) ->
                    CustomAccessibilityAction(label) {
                        turn(way)
                        true
                    }
                }
            }
            .onKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed) return@onKeyEvent false
                if (e.key == Key.Enter || e.key == Key.NumPadEnter) {
                    // Once a press: a key held down repeats itself.
                    if (e.nativeKeyEvent.repeatCount == 0) onTap()
                    return@onKeyEvent true
                }
                val key = viewerKey(e.key) ?: return@onKeyEvent false
                val way = SwipeRules.key(key, zoom.zoomed && painter !== NoPicture)
                if (way != null && place.along) {
                    turn(way)
                    return@onKeyEvent true
                }
                change(ZoomRules.key(zoom, key, fitW, fitH, boxW, boxH) ?: return@onKeyEvent false)
                true
            }
            .onFocusChanged { focused = it.isFocused }
            // White: the theme's own ring does not show on black.
            .border(2.dp, if (focused) Color.White else Color.Transparent)
            .focusRequester(focus)
            .focusable()
            .pointerInput(media) { detectTapGestures(onTap = { latestTap() }, onDoubleTap = { doubleTap(it) }) }
            .pointerInput(media) {
                detectViewerGestures(
                    zoomed = { isZoomed() },
                    onTransform = { centroid, pan, factor -> transform(centroid, pan, factor) },
                    // Where there is no other picture it follows the finger only a little.
                    onAside = { x -> aside = if (latest.can(if (x > 0) Turn.OLDER else Turn.NEWER)) x else x / 6 },
                    onTurn = { way -> latestTurn(way) },
                )
            }
            .graphicsLayer {
                scaleX = zoom.scale
                scaleY = zoom.scale
                translationX = zoom.x + aside
                translationY = zoom.y
            },
    )
}

/**
 * One detector for the pinch, the pan of a zoomed picture and the swipe between pictures, so that a
 * finger does only one of them. A touch the system took (its back gesture at the edge) turns nothing.
 */
private suspend fun PointerInputScope.detectViewerGestures(
    zoomed: () -> Boolean,
    onTransform: (centroid: Offset, pan: Offset, factor: Float) -> Unit,
    onAside: (Float) -> Unit,
    onTurn: (Turn) -> Unit,
) = awaitEachGesture {
    val slop = viewConfiguration.touchSlop
    val first = awaitFirstDown(requireUnconsumed = false)
    val velocity = VelocityTracker()
    velocity.addPosition(first.uptimeMillis, first.position)
    // Zoomed as the finger came down: this touch pans, also past the edge.
    val pans = zoomed()
    var factor = 1f
    var way = Offset.Zero
    var swiping = false
    var transforming = false
    try {
        do {
            val event = awaitPointerEvent()
            val taken = event.changes.any { it.isConsumed }
            if (taken) break
            val fingers = event.changes.count { it.pressed }
            val zoomChange = event.calculateZoom()
            val panChange = event.calculatePan()
            factor *= zoomChange
            way += panChange
            if (fingers > 1 && swiping) {
                swiping = false
                onAside(0f)
            }
            if (!swiping && !transforming) {
                val spread = event.calculateCentroidSize(useCurrent = false)
                if (kotlin.math.abs(1 - factor) * spread > slop || way.getDistance() > slop) {
                    if (SwipeRules.swipes(pans, fingers, way.x, way.y)) swiping = true else transforming = true
                }
            }
            if (swiping) {
                event.changes.forEach { if (it.id == first.id) velocity.addPosition(it.uptimeMillis, it.position) }
                if (fingers > 0) {
                    onAside(way.x)
                } else {
                    val turn = SwipeRules.turn(way.x, velocity.calculateVelocity().x, size.width.toFloat(), density)
                    onAside(0f)
                    if (turn != null) onTurn(turn)
                }
            } else if (transforming && fingers > 0) {
                if (zoomChange != 1f || panChange != Offset.Zero) onTransform(event.calculateCentroid(useCurrent = false), panChange, zoomChange)
            }
            if (swiping || transforming) event.changes.forEach { if (it.positionChanged()) it.consume() }
        } while (event.changes.any { it.pressed })
    } finally {
        // Also when the touch is cut off.
        if (swiping) onAside(0f)
    }
}

private fun viewerKey(key: Key): ViewerKey? = when (key) {
    Key.Plus, Key.Equals, Key.NumPadAdd -> ViewerKey.IN
    Key.Minus, Key.NumPadSubtract -> ViewerKey.OUT
    Key.DirectionLeft -> ViewerKey.LEFT
    Key.DirectionRight -> ViewerKey.RIGHT
    Key.DirectionUp -> ViewerKey.UP
    Key.DirectionDown -> ViewerKey.DOWN
    else -> null
}
