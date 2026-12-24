package io.github.sokolcloud.rustket.ui

import android.animation.ValueAnimator
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.drawable.Animatable
import android.graphics.drawable.Animatable2
import android.graphics.drawable.AnimatedImageDrawable
import android.graphics.drawable.Drawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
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
import androidx.compose.runtime.RememberObserver
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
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
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Decoding
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileBytes
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.PictureFrames
import io.github.sokolcloud.rustket.app.PictureHeader
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ViewedPicture
import io.github.sokolcloud.rustket.app.ViewerDecode
import io.github.sokolcloud.rustket.app.ViewerDecoder
import io.github.sokolcloud.rustket.app.ViewerKey
import io.github.sokolcloud.rustket.app.ViewerRetry
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.app.Zoom
import io.github.sokolcloud.rustket.app.ZoomRules
import io.github.sokolcloud.rustket.decoder.Decoded as InProcess
import io.github.sokolcloud.rustket.decoder.PictureDecoder
import io.github.sokolcloud.rustket.decoder.PictureRequest
import io.github.sokolcloud.rustket.decoder.PictureSource
import io.github.sokolcloud.rustket.decoder.Wire
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.emptyFlow

/** The viewer's picture once decoded. */
internal sealed interface Decoded {
    /** A still picture; recycled when the viewer stops or leaves it ([ViewedPicture]). */
    class Still(val bitmap: Bitmap) : Decoded {
        // Taken now: a recycled bitmap has none.
        val size = Size(bitmap.width.toFloat(), bitmap.height.toFloat())
        val image = bitmap.asImageBitmap()
    }

    /** A moving picture (GIF, WebP on API 28+), played while shown. */
    class Moving(val drawable: Drawable) : Decoded

    /** Not a raster picture this viewer decodes, too large, broken or out of memory: the file's actions instead. */
    data object FileOnly : Decoded

    /** The downloaded file went (a sign-out, the facade's cleaning): a sentence and a new download. */
    data object Gone : Decoded

    /** Not decoded for now, for want of a picture process ([noProcess]) or over the picture itself: a sentence and a way to ask again. */
    data class NotNow(val noProcess: Boolean) : Decoded
}

/** A header too large for the viewer ([ViewerRules.plan]), seen by the animated decoder. */
private class TooLarge : RuntimeException()

/** A GIF or WebP of one picture, seen by the animated decoder before it decoded any of it. */
private class NotMoving : RuntimeException()

/**
 * [file] for [ViewerRules.decode]: a still picture is decoded, sampled down, in the picture process
 * ([decoder]; HEIC and AVIF as [PictureDecoder] says), which reads the file itself; a GIF or WebP that moves in the
 * app through `ImageDecoder` where it can play them, and as a still picture where that one fails.
 * [asked]: a person tapped for it.
 */
internal class ViewerFileDecoder(
    private val file: LocalFile,
    private val decoder: PictureDecoder<Bitmap>?,
    private val asked: Boolean = false,
) : ViewerDecoder<Decoded> {
    private val header by lazy { FileBytes.header(file.path) }

    override fun exists(): Boolean = File(file.path).isFile

    override fun header(): PictureHeader = header

    override suspend fun decode(plan: (width: Int, height: Int) -> ViewerDecode.Decode?): Decoded? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && ViewerRules.moves(file.contentType, header)) moving(plan)?.let { return it }
        val side = ViewerRules.MAX_DECODED
        val request = PictureRequest(PictureSource.OnDisk(File(file.path)), header.heavy, PictureFrames.limit(), side, asked, front = true) { w, h ->
            plan(w, h)?.let { Wire.Plan(it.sample, Wire.VIEW, side, small = false) }
        }
        val answer = decoder?.decode(request) ?: InProcess.NoDecoder
        if (answer !is InProcess.Picture && !exists()) throw FileNotFoundException()
        return when (answer) {
            is InProcess.Picture -> Decoded.Still(answer.picture)
            InProcess.Cannot -> null
            InProcess.NoDecoder -> Decoded.NotNow(noProcess = true)
            is InProcess.Resting, InProcess.Passing -> Decoded.NotNow(noProcess = false)
        }
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun moving(plan: (width: Int, height: Int) -> ViewerDecode.Decode?): Decoded? = try {
        val drawable = ImageDecoder.decodeDrawable(ImageDecoder.createSource(File(file.path))) { into, info, _ ->
            if (!info.isAnimated) throw NotMoving()
            into.setTargetSampleSize((plan(info.size.width, info.size.height) ?: throw TooLarge()).sample)
        }
        (drawable as? AnimatedImageDrawable)?.let { Decoded.Moving(it) }
    } catch (_: TooLarge) {
        Decoded.FileOnly
    } catch (_: IOException) {
        // The still picture, if anything.
        null
    } catch (_: RuntimeException) {
        null
    }
}

/** [file] decoded for the viewer, off the main thread ([ViewerRules.decode]): never an SVG, never what is not a picture, never the end of the process. */
private suspend fun decodeForViewer(file: LocalFile, decoder: PictureDecoder<Bitmap>?, retry: ViewerRetry): Decoded =
    ViewerRules.decode(file.contentType, ViewerFileDecoder(file, decoder, retry.asked), Decoded.FileOnly, Decoded.Gone)
        // Without a process the tap still stands.
        .also { if ((it as? Decoded.NotNow)?.noProcess != true) retry.ran() }

/** What a decode no longer wanted holds: a still bitmap is recycled. */
private fun free(d: Decoded) {
    if (d is Decoded.Still) d.bitmap.recycle()
}

private val MAIN = Handler(Looper.getMainLooper())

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

/**
 * Draws a [Drawable] as a Compose painter: an animated one plays while remembered, unless the
 * person switched animations off in the system; [toggle] stops and starts it.
 */
private class DrawablePainter(private val drawable: Drawable) : Painter(), RememberObserver {
    private var frames by mutableIntStateOf(0)

    private val callback = object : Drawable.Callback {
        override fun invalidateDrawable(who: Drawable) {
            frames++
        }

        override fun scheduleDrawable(who: Drawable, what: Runnable, `when`: Long) {
            MAIN.postAtTime(what, `when`)
        }

        override fun unscheduleDrawable(who: Drawable, what: Runnable) {
            MAIN.removeCallbacks(what)
        }
    }

    /** Whether it plays now (an animation with an end stops by itself). */
    var playing by mutableStateOf(false)
        private set

    private val played = object : Animatable2.AnimationCallback() {
        // Posted: it may come after the next start or stop, so what holds now counts.
        override fun onAnimationStart(d: Drawable?) = look()

        override fun onAnimationEnd(d: Drawable?) = look()
    }

    private fun look() {
        playing = (drawable as? Animatable)?.isRunning == true
    }

    fun toggle() {
        val a = drawable as? Animatable ?: return
        if (a.isRunning) a.stop() else a.start()
        look()
    }

    override val intrinsicSize: Size
        get() = Size(drawable.intrinsicWidth.toFloat(), drawable.intrinsicHeight.toFloat())

    override fun DrawScope.onDraw() {
        // Read so that each new frame draws again.
        frames
        drawIntoCanvas { canvas ->
            drawable.setBounds(0, 0, size.width.roundToInt(), size.height.roundToInt())
            drawable.draw(canvas.nativeCanvas)
        }
    }

    override fun onRemembered() {
        drawable.callback = callback
        (drawable as? Animatable2)?.registerAnimationCallback(played)
        if (ValueAnimator.areAnimatorsEnabled()) (drawable as? Animatable)?.start()
        look()
    }

    override fun onForgotten() = stop()

    override fun onAbandoned() = stop()

    private fun stop() {
        (drawable as? Animatable2)?.unregisterAnimationCallback(played)
        (drawable as? Animatable)?.stop()
        drawable.callback = null
    }
}

/**
 * A picture full screen ([Screen.Viewer]): the timeline's thumbnail at once, replaced by the
 * original once its download (at most [ViewerRules.MAX_BYTES] to decode; the file's actions
 * download it whole) is done and decoded; progress
 * meanwhile, a failure with a retry (the thumbnail stays). Pinch zoom up to 8×, pan inside the
 * edges, a double tap between fitted and 2.5× ([ZoomRules]); a tap hides and shows the top bar
 * (the name, Save, Share, "Open with"). Back closes it; the bitmap is freed when it is left, and
 * while the screen is stopped ([ViewedPicture]).
 */
@Composable
fun ViewerScreen(core: AppCore, screen: Screen.Viewer, padding: PaddingValues) {
    val media = screen.media
    val ref = remember(media) { FileRef(media.serverId, media.url, media.name) }
    // Save, Share and "Open with" want the original whatever its size; only the decode is capped.
    val actor = rememberFileActor(core, ref, ViewerRules.cap(FileAction.SAVE))
    val decodeCap = ViewerRules.cap(null)
    val startDecodable = { core.background { core.downloads(ref.serverId)?.start(ref.url, ref.name, decodeCap) } }
    // Opening is the tap that asks: a failed download is tried again too (off the main thread:
    // the start looks for the file on the disk).
    val decoder = LocalPictureDecoder.current
    LaunchedEffect(ref) {
        startDecodable()
        // Its process starts beside the download.
        decoder?.expect()
    }
    LightBarIcons()
    val state = actor.state.value
    val done = (state as? DownloadState.Done)?.file
    val thumb = media.thumb?.let { url -> media.box?.let { box -> rememberPicture(media.serverId, url, box.longerDp.dp) } }
    val thumbBitmap = ((thumb?.value as? PictureState.Loaded)?.picture as? Picture.Bitmap)?.image
    val latestThumb by rememberUpdatedState(thumbBitmap)
    // Without a thumbnail there is nothing to stay with: the file's actions then.
    val retry = remember(done) { ViewerRetry(decoder?.available ?: emptyFlow()) }
    val viewed = remember(done) {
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
            viewed.whileStarted { Decoding.keepOrFree(Dispatchers.Default, ::free) { decodeForViewer(f, decoder, retry) } }
        }
    }
    val decoded = viewed.decoded
    var bar by rememberSaveable { mutableStateOf(true) }
    val moving = (decoded as? Decoded.Moving)?.let { d -> remember(d) { DrawablePainter(d.drawable) } }

    // "Retry" goes while it tries: a screen reader is sent to the next failure, which it would cut off itself.
    val failureStop = rememberReaderStop()
    var tries by remember(ref) { mutableIntStateOf(0) }
    var tried by remember(ref) { mutableIntStateOf(0) }
    val failed = state as? DownloadState.Failed
    val notNow = viewed.putOff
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

    Box(Modifier.fillMaxSize().background(Color.Black).padding(padding)) {
        val picture = when (val d = decoded) {
            is Decoded.Still -> remember(viewed) { StillPainter(viewed) { latestThumb } }
            is Decoded.Moving -> moving
            Decoded.FileOnly, Decoded.Gone -> null
            // Put off, it is not the answer that stays.
            is Decoded.NotNow, null -> thumbBitmap?.let { remember(it) { BitmapPainter(it) } }
        }
        // One call for all three, so that the original takes the thumbnail's place and its focus.
        if (picture != null) Zoomable(picture, media, onTap = { bar = !bar })
        if (decoded == Decoded.FileOnly) NotAPicture(media, actor)
        if (decoded == Decoded.Gone) FileGone(onDownload = startDecodable)
        if (decoded == null || viewed.dropped) {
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
        if (bar || decoded == Decoded.FileOnly || decoded == Decoded.Gone) {
            MediaBar(
                media.name,
                actor,
                onBack = { core.back(screen) },
                modifier = Modifier.align(Alignment.TopCenter),
                playing = moving?.playing,
                onPlayPause = { moving?.toggle() },
            )
        }
    }
}

/** A sentence on the viewer's and the video's black, said when it appears ([live]). */
@Composable
internal fun OnBlack(text: String, modifier: Modifier = Modifier, live: Boolean = true) {
    Text(text, color = Color.White, textAlign = TextAlign.Center, modifier = modifier.semantics { if (live) liveRegion = LiveRegionMode.Polite })
}

/** The bar over a picture or video: back, the file's name, play or pause of a moving picture ([playing] not null), and its actions. */
@Composable
internal fun MediaBar(
    name: String?,
    actor: FileActor,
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
 */
@Composable
private fun Zoomable(painter: Painter, media: OpenMedia, onTap: () -> Unit) {
    var box by remember { mutableStateOf(IntSize.Zero) }
    var zoom by remember(painter) { mutableStateOf(Zoom()) }
    fun fit(): Pair<Float, Float> {
        val size = painter.intrinsicSize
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
                        zoom = ZoomRules.doubleTap(zoom, box.width / 2f, box.height / 2f, w, h, box.width.toFloat(), box.height.toFloat())
                        true
                    },
                ) + sides.mapNotNull { (side, label) ->
                    // Only the sides with more of the picture.
                    ZoomRules.move(zoom, side, fitW, fitH, boxW, boxH)?.let {
                        CustomAccessibilityAction(label) {
                            ZoomRules.move(zoom, side, fitW, fitH, boxW, boxH)?.let { next -> zoom = next } != null
                        }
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
                zoom = ZoomRules.key(zoom, key, fitW, fitH, boxW, boxH) ?: return@onKeyEvent false
                true
            }
            .onFocusChanged { focused = it.isFocused }
            // White: the theme's own ring does not show on black.
            .border(2.dp, if (focused) Color.White else Color.Transparent)
            .focusable()
            .pointerInput(painter) {
                detectTapGestures(
                    onTap = { onTap() },
                    onDoubleTap = { at ->
                        val (w, h) = fit()
                        zoom = ZoomRules.doubleTap(zoom, at.x, at.y, w, h, box.width.toFloat(), box.height.toFloat())
                    },
                )
            }
            .pointerInput(painter) {
                detectTransformGestures { centroid, pan, factor, _ ->
                    val (w, h) = fit()
                    zoom = ZoomRules.gesture(zoom, factor, pan.x, pan.y, centroid.x, centroid.y, w, h, box.width.toFloat(), box.height.toFloat())
                }
            }
            .graphicsLayer {
                scaleX = zoom.scale
                scaleY = zoom.scale
                translationX = zoom.x
                translationY = zoom.y
            },
    )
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
