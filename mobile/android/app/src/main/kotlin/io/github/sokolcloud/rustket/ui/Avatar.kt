package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ImageBitmapConfig
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.app.Fetched
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LetterAvatar
import io.github.sokolcloud.rustket.app.LetterAvatars
import io.github.sokolcloud.rustket.app.PictureDecoding
import io.github.sokolcloud.rustket.app.PictureFailed
import io.github.sokolcloud.rustket.app.PictureFailure
import io.github.sokolcloud.rustket.app.PictureFrames
import io.github.sokolcloud.rustket.app.PictureHeader
import io.github.sokolcloud.rustket.app.PictureKind
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.app.PictureRoute
import io.github.sokolcloud.rustket.app.PictureRoutes
import io.github.sokolcloud.rustket.decoder.Decoded
import io.github.sokolcloud.rustket.decoder.PictureDecoder
import io.github.sokolcloud.rustket.decoder.PictureRequest
import io.github.sokolcloud.rustket.decoder.PictureSource
import io.github.sokolcloud.rustket.decoder.Wire
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import kotlinx.coroutines.delay

/**
 * The size avatars are decoded at: the room list's. Smaller places (the room's top bar) scale
 * the same image down, so that one address is downloaded and cached once, not once per size.
 */
val AVATAR_DECODE_SIZE: Dp = 44.dp

/** A loaded picture: a bitmap, Rocket.Chat's letter avatar drawn by the app, or something not to decode. */
sealed interface Picture {
    data class Bitmap(val image: ImageBitmap) : Picture

    data class Letter(val avatar: LetterAvatar) : Picture

    /** SVG, or not an image at all: never decoded (a message's picture then shows as a file). */
    data object NotRaster : Picture

    companion object {
        /**
         * [fetched] decoded for [key]: an avatar may be a letter SVG (parsed as text, never
         * rendered); anything else only by Android's raster decoder ([decoder]: in a process of its own),
         * never an SVG ([PictureRoutes]) nor what [PictureHeader.opens] keeps from it. An avatar
         * that cannot be decoded is null (a failure, tried again later); a message's picture
         * then is the file it is ([PictureDecoding.image]). One that is not decoded for now
         * throws [PictureFailed].
         */
        suspend fun decode(fetched: Fetched, key: PictureLoader.Key, decoder: PictureDecoder<android.graphics.Bitmap>): Picture? {
            if (key.kind == PictureKind.AVATAR) {
                LetterAvatars.parse(fetched.bytes)?.let { return Letter(it) }
                if (PictureRoutes.of(fetched.contentType) != PictureRoute.RASTER) return null
                return raster(fetched, key, decoder) { w, h ->
                    PictureFrames.avatarSample(fetched.header, w, h, key.sizePx)?.let { Wire.Plan(it, Wire.COVER, key.sizePx, small = false) }
                }
            }
            return PictureDecoding.image(fetched, NotRaster) {
                raster(it, key, decoder) { w, h ->
                    // A JPEG is opaque and takes half the memory.
                    PictureFrames.sample(it.header, w, h, key.sizePx)
                        ?.let { sample -> Wire.Plan(sample, Wire.FIT, key.sizePx, small = it.contentType == "image/jpeg") }
                }
            }
        }

        private suspend fun raster(
            fetched: Fetched,
            key: PictureLoader.Key,
            decoder: PictureDecoder<android.graphics.Bitmap>,
            plan: (width: Int, height: Int) -> Wire.Plan?,
        ): Bitmap? {
            // Nothing is sent, be it only for its size, that the platform must not see.
            if (!fetched.header.opens()) return null
            val request = PictureRequest(PictureSource.Bytes(fetched.bytes), fetched.header.heavy, PictureFrames.limit(), key.sizePx, fetched.asked, plan = plan)
            return when (val result = decoder.decode(request)) {
                is Decoded.Picture -> Bitmap(result.picture.asImageBitmap())
                Decoded.Cannot -> null
                is Decoded.Resting -> throw PictureFailed(PictureFailure.RESTING, result.file)
                Decoded.NoDecoder -> throw PictureFailed(PictureFailure.NO_DECODER)
                Decoded.Passing -> throw PictureFailed(PictureFailure.TRANSIENT)
            }
        }

        fun sizeOf(picture: Picture): Int = when (picture) {
            is Bitmap -> picture.image.width * picture.image.height * when (picture.image.config) {
                ImageBitmapConfig.Rgb565 -> 2
                // A 16-bit PNG.
                ImageBitmapConfig.F16 -> 8
                else -> 4
            }
            is Letter, NotRaster -> 64
        }
    }
}

/** The app's picture loader (one per process, [io.github.sokolcloud.rustket.RustketApp]). */
val LocalPictures = staticCompositionLocalOf<PictureLoader<Picture>?> { null }

/** The app's picture decoder, for a file that is on the disk already: the viewer's, one that is about to be sent. */
val LocalPictureDecoder = staticCompositionLocalOf<PictureDecoder<android.graphics.Bitmap>?> { null }

/**
 * A room's or user's avatar of account [serverId], loaded through the account; until it is there
 * (or when it cannot be had) a placeholder from [name] and [kind]. [presence]: a dot for the
 * partner of a direct message, read out as [presenceLabel].
 */
@Composable
fun Avatar(
    serverId: String,
    url: String?,
    name: String,
    kind: KindIcon,
    size: Dp,
    clock: () -> Long,
    presence: PresenceStatus? = null,
    presenceLabel: String? = null,
) {
    val loader = LocalPictures.current
    val px = with(LocalDensity.current) { maxOf(size, AVATAR_DECODE_SIZE).roundToPx() }
    val key = url?.takeIf { it.isNotEmpty() }?.let { PictureLoader.Key(serverId, it, px) }
    var image by remember(key) { mutableStateOf(key?.let { loader?.cached(it) }) }
    if (loader != null && key != null) {
        val changes by loader.changes.collectAsStateWithLifecycle()
        // Runs when the row appears and when images were forgotten, never per recomposition;
        // leaving the screen cancels it, and with it a download nobody else waits for.
        LaunchedEffect(key, changes) {
            while (true) {
                when (val r = loader.load(key)) {
                    is PictureLoader.Result.Loaded -> {
                        image = r.image
                        return@LaunchedEffect
                    }
                    is PictureLoader.Result.Failed -> {
                        val at = r.retryAtMs ?: return@LaunchedEffect
                        delay((at - clock()).coerceAtLeast(1_000))
                    }
                }
            }
        }
    }
    val shape = RoundedCornerShape(size / 5)
    Box(modifier = Modifier.size(size)) {
        when (val shown = image) {
            is Picture.Bitmap -> Image(
                bitmap = shown.image,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize().clip(shape),
            )
            is Picture.Letter -> Letter(shown.avatar, size, shape)
            Picture.NotRaster, null -> Placeholder(name, kind, size, shape)
        }
        if (presence != null) {
            val dot = size / 3.5f
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = 2.dp, y = 2.dp)
                    .size(dot)
                    // The ring lies under the dot: over it the dot's colour showed through the ring's outer edge.
                    .background(MaterialTheme.colorScheme.surface, CircleShape)
                    .padding(2.dp)
                    .background(presenceColor(presence), CircleShape)
                    .semantics { presenceLabel?.let { contentDescription = it } },
            )
        }
    }
}

/** Rocket.Chat's letter avatar, with its own colours (the same as on the desktop and the web). */
@Composable
private fun Letter(avatar: LetterAvatar, size: Dp, shape: RoundedCornerShape) {
    Box(
        modifier = Modifier.fillMaxSize().clip(shape).background(Color(avatar.background)).clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        val scale = if (avatar.text.length > 1) 0.36f else 0.5f
        Text(avatar.text, color = Color(avatar.foreground), fontWeight = FontWeight.Medium, style = letterStyle(size * scale), maxLines = 1)
    }
}

@Composable
private fun Placeholder(name: String, kind: KindIcon, size: Dp, shape: RoundedCornerShape) {
    val colors = MaterialTheme.colorScheme
    val tones = listOf(
        colors.primaryContainer to colors.onPrimaryContainer,
        colors.secondaryContainer to colors.onSecondaryContainer,
        colors.tertiaryContainer to colors.onTertiaryContainer,
    )
    val (bg, fg) = tones[Math.floorMod(name.hashCode(), tones.size)]
    val initial = name.firstOrNull { it.isLetterOrDigit() }?.uppercase()
    Box(
        modifier = Modifier.fillMaxSize().clip(shape).background(bg).clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        if (initial != null) {
            Text(initial, color = fg, fontWeight = FontWeight.Medium, style = letterStyle(size * 0.45f), maxLines = 1)
        } else {
            Icon(AppIcons.kind(kind), contentDescription = null, tint = fg, modifier = Modifier.padding(size / 4))
        }
    }
}

/**
 * A letter in a box of fixed size: [height] whatever the user's font scale (sp in a dp box
 * would outgrow it), one line of that height with the glyph centred in it.
 */
@Composable
private fun letterStyle(height: Dp): TextStyle {
    val size = with(LocalDensity.current) { height.toSp() }
    return LocalTextStyle.current.copy(
        fontSize = size,
        lineHeight = size,
        lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.Both),
    )
}

/** Rocket.Chat's presence colours (the desktop's `presence` dots), the same in light and dark. */
fun presenceColor(status: PresenceStatus): Color = when (status) {
    PresenceStatus.ONLINE -> Color(0xFF2DE0A5)
    PresenceStatus.AWAY -> Color(0xFFFFD21F)
    PresenceStatus.BUSY -> Color(0xFFF5455C)
    PresenceStatus.OFFLINE -> Color(0xFFCBCED1)
}
