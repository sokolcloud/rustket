package io.github.sokolcloud.rustket.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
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
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.graphics.scale
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.app.AvatarLoader
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LetterAvatar
import io.github.sokolcloud.rustket.app.LetterAvatars
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import kotlin.math.max
import kotlinx.coroutines.delay

/**
 * The size avatars are decoded at: the room list's. Smaller places (the room's top bar) scale
 * the same image down, so that one address is downloaded and cached once, not once per size.
 */
val AVATAR_DECODE_SIZE: Dp = 44.dp

/** A loaded avatar: a picture, or Rocket.Chat's letter avatar drawn by the app. */
sealed interface AvatarPicture {
    data class Bitmap(val image: ImageBitmap) : AvatarPicture

    data class Letter(val avatar: LetterAvatar) : AvatarPicture

    companion object {
        /** A letter avatar's SVG, else an image Android decodes at about [sizePx]; null otherwise. */
        fun decode(bytes: ByteArray, sizePx: Int): AvatarPicture? =
            LetterAvatars.parse(bytes)?.let(::Letter) ?: decodeAvatar(bytes, sizePx)?.let(::Bitmap)

        fun sizeOf(picture: AvatarPicture): Int = when (picture) {
            is Bitmap -> picture.image.width * picture.image.height * 4
            is Letter -> 64
        }
    }
}

/** The app's avatar loader (one per process, [io.github.sokolcloud.rustket.RustketApp]). */
val LocalAvatars = staticCompositionLocalOf<AvatarLoader<AvatarPicture>?> { null }

/** Decodes [bytes] at about [sizePx] square (never much larger); null when it is not an image Android decodes. */
fun decodeAvatar(bytes: ByteArray, sizePx: Int): ImageBitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0 || sizePx <= 0) return null
    var sample = 1
    while (bounds.outWidth / (sample * 2) >= sizePx && bounds.outHeight / (sample * 2) >= sizePx) sample *= 2
    val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })
        ?: return null
    val shorter = minOf(decoded.width, decoded.height)
    val bitmap = if (shorter > sizePx) {
        val scale = sizePx.toFloat() / shorter
        decoded.scale(max(1, (decoded.width * scale).toInt()), max(1, (decoded.height * scale).toInt()))
            .also { if (it !== decoded) decoded.recycle() }
    } else {
        decoded
    }
    bitmap.prepareToDraw()
    return bitmap.asImageBitmap()
}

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
    val loader = LocalAvatars.current
    val px = with(LocalDensity.current) { maxOf(size, AVATAR_DECODE_SIZE).roundToPx() }
    val key = url?.let { AvatarLoader.Key(serverId, it, px) }
    var image by remember(key) { mutableStateOf(key?.let { loader?.cached(it) }) }
    if (loader != null && key != null) {
        val changes by loader.changes.collectAsStateWithLifecycle()
        // Runs when the row appears and when images were forgotten, never per recomposition;
        // leaving the screen cancels it, and with it a download nobody else waits for.
        LaunchedEffect(key, changes) {
            while (true) {
                when (val r = loader.load(key)) {
                    is AvatarLoader.Result.Loaded -> {
                        image = r.image
                        return@LaunchedEffect
                    }
                    is AvatarLoader.Result.Failed -> {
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
            is AvatarPicture.Bitmap -> Image(
                bitmap = shown.image,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize().clip(shape),
            )
            is AvatarPicture.Letter -> Letter(shown.avatar, size, shape)
            null -> Placeholder(name, kind, size, shape)
        }
        if (presence != null) {
            val dot = size / 3.5f
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = 2.dp, y = 2.dp)
                    .size(dot)
                    .clip(CircleShape)
                    .background(presenceColor(presence))
                    .border(2.dp, MaterialTheme.colorScheme.surface, CircleShape)
                    .semantics { presenceLabel?.let { contentDescription = it } },
            )
        }
    }
}

/** Rocket.Chat's letter avatar, with its own colours (the same as on the desktop and the web). */
@Composable
private fun Letter(avatar: LetterAvatar, size: Dp, shape: RoundedCornerShape) {
    Box(
        modifier = Modifier.fillMaxSize().clip(shape).background(Color(avatar.background)),
        contentAlignment = Alignment.Center,
    ) {
        val scale = if (avatar.text.length > 1) 0.36f else 0.5f
        Text(avatar.text, color = Color(avatar.foreground), fontWeight = FontWeight.Medium, fontSize = (size.value * scale).sp, maxLines = 1)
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
        modifier = Modifier.fillMaxSize().clip(shape).background(bg),
        contentAlignment = Alignment.Center,
    ) {
        if (initial != null) {
            Text(initial, color = fg, fontWeight = FontWeight.Medium, fontSize = (size.value * 0.45f).sp)
        } else {
            Icon(AppIcons.kind(kind), contentDescription = null, tint = fg, modifier = Modifier.padding(size / 4))
        }
    }
}

/** Rocket.Chat's presence colours (the desktop's `presence` dots), the same in light and dark. */
fun presenceColor(status: PresenceStatus): Color = when (status) {
    PresenceStatus.ONLINE -> Color(0xFF2DE0A5)
    PresenceStatus.AWAY -> Color(0xFFFFD21F)
    PresenceStatus.BUSY -> Color(0xFFF5455C)
    PresenceStatus.OFFLINE -> Color(0xFFCBCED1)
}
