package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLocale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AttachmentNode
import io.github.sokolcloud.rustket.app.FileKind
import io.github.sokolcloud.rustket.app.FileSizes
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.PictureKind
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.app.QuoteRules
import io.github.sokolcloud.rustket.app.RichBlock
import io.github.sokolcloud.rustket.app.Shown

/** What drawing a row's attachments needs from the row. */
class AttachmentContext(
    val serverId: String,
    val formats: RoomFormats,
    val revealed: Boolean,
    val onReveal: () -> Unit,
    val open: (String) -> Unit,
    /** A tap on a quote of this message id ([io.github.sokolcloud.rustket.app.RoomSession.goToQuoted]). */
    val goToQuoted: (String) -> Unit,
    /** Whether a quote of this message id has somewhere to go: a row of the timeline drawn ([QuoteRules.target]). */
    val canGoTo: (String) -> Boolean,
    /** The app's clock (elapsed time), for avatars that wait to be asked again. */
    val clock: () -> Long,
    /** The row's long-press (its menu), so that a tappable part does not swallow it; null: none. */
    val onLongPress: (() -> Unit)? = null,
)

/** A tap on a part of an attachment that keeps the row's long-press. */
@OptIn(ExperimentalFoundationApi::class)
private fun Modifier.tap(cx: AttachmentContext, label: String? = null, onClick: () -> Unit): Modifier =
    combinedClickable(onClickLabel = label, role = Role.Button, onLongClick = cx.onLongPress, onClick = onClick)

/** A message's attachments in the facade's order, nested ones inside their quote or card. */
@Composable
fun Attachments(nodes: List<AttachmentNode>, cx: AttachmentContext) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (node in nodes) AttachmentView(node, cx)
    }
}

@Composable
private fun AttachmentView(node: AttachmentNode, cx: AttachmentContext) {
    when (val s = node.shown) {
        is Shown.Quote -> QuoteView(s, node.children, cx)
        is Shown.Card -> CardView(s, node.children, cx)
        null -> Attachments(node.children, cx)
        else -> {
            when (s) {
                is Shown.Picture -> PictureView(s, cx)
                is Shown.FileCard -> FileCardView(s, cx)
                is Shown.LinkPreview -> LinkPreviewView(s, cx)
                Shown.Removed -> Text(
                    str(R.string.room_render_file_removed),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.outline,
                )
            }
            // Nothing nests in these; the facade's order is kept all the same.
            if (node.children.isNotEmpty()) {
                Box(Modifier.padding(start = 12.dp)) { Attachments(node.children, cx) }
            }
        }
    }
}

@Composable
private fun Caption(blocks: List<RichBlock>?, cx: AttachmentContext) {
    blocks ?: return
    RichBlocks(blocks, cx.revealed, cx.onReveal, cx.formats.stamp, cx.open)
}

/** A size in the user's units ("1,5 МБ"). */
@Composable
private fun sizeText(bytes: Long): String {
    val locale = LocalLocale.current.platformLocale
    val resolver = LocalTexts.current
    return remember(bytes, locale, resolver) { FileSizes.format(bytes, locale, resolver::resolve) }
}

/**
 * An uploaded picture as the desktop shows it: its caption, its name and size, then the
 * picture in a place of the size its record claims, kept whatever arrives (loading, the picture,
 * a failure that a tap tries again, or the file's card for an SVG or a file that is no image),
 * so that the rows around it never move. A tap on the picture itself does nothing yet.
 */
@Composable
private fun PictureView(p: Shown.Picture, cx: AttachmentContext) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Caption(p.caption, cx)
        if (p.name != null || p.size != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                p.name?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                p.size?.let {
                    Spacer(Modifier.width(4.dp))
                    Text("(${sizeText(it)})", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.outline, maxLines = 1)
                }
            }
        }
        val box = p.box
        val state = rememberPicture(cx.serverId, p.url, box.longerDp.dp)
        val description = p.name ?: str(R.string.preview_image)
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .widthIn(max = box.widthDp.dp)
                .fillMaxWidth()
                .aspectRatio(box.widthDp.toFloat() / box.heightDp)
                .clip(RoundedCornerShape(8.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHigh),
        ) {
            when (val s = state.value) {
                is PictureState.Loaded -> when (val picture = s.picture) {
                    is Picture.Bitmap -> Image(
                        picture.image,
                        contentDescription = description,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize(),
                    )
                    // An SVG or no image at all: shown as the file it is.
                    is Picture.Letter, Picture.NotRaster -> FileInBox(p, description)
                }
                PictureState.Failed -> Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier
                        .fillMaxSize()
                        .tap(cx, onClick = state::retry)
                        .padding(8.dp),
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(AppIcons.Retry, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
                    Text(
                        str(R.string.mobile_room_image_failed),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                PictureState.Loading -> Icon(
                    AppIcons.Image,
                    contentDescription = description,
                    tint = MaterialTheme.colorScheme.outlineVariant,
                    modifier = Modifier.size(28.dp),
                )
            }
        }
    }
}

@Composable
private fun FileInBox(p: Shown.Picture, description: String) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
        modifier = Modifier.fillMaxSize().padding(8.dp).semantics(mergeDescendants = true) { contentDescription = description },
    ) {
        Icon(AppIcons.File, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(24.dp))
        p.name?.let { Text(it, style = MaterialTheme.typography.labelSmall, maxLines = 2, overflow = TextOverflow.Ellipsis) }
    }
}

/** A file: its kind's mark, name, size and extension, and its caption above (as the desktop). Not tappable yet. */
@Composable
private fun FileCardView(f: Shown.FileCard, cx: AttachmentContext) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Caption(f.caption, cx)
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(8.dp), modifier = Modifier.widthIn(max = 320.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
                val (icon, kind) = when (f.kind) {
                    FileKind.AUDIO -> AppIcons.Audio to R.string.preview_audio
                    FileKind.VIDEO -> AppIcons.Video to R.string.preview_video
                    FileKind.OTHER -> AppIcons.File to R.string.preview_file
                }
                Icon(icon, contentDescription = str(kind), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(28.dp))
                Spacer(Modifier.width(10.dp))
                Column {
                    Text(
                        f.name ?: str(R.string.room_render_file),
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val meta = listOfNotNull(f.size?.let { sizeText(it) }, f.extension).joinToString(" · ")
                    if (meta.isNotEmpty()) {
                        Text(meta, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                    }
                }
            }
        }
    }
}

/** A bar on the side, as the desktop sets a quote, a card and a link preview apart. */
@Composable
private fun Barred(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Row(modifier = modifier.height(IntrinsicSize.Min)) {
        Box(Modifier.width(3.dp).fillMaxHeight().background(MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(2.dp)))
        Spacer(Modifier.width(8.dp))
        Box(Modifier.weight(1f, fill = false)) { content() }
    }
}

/**
 * A quoted message: who wrote it and when, its text, its own attachments. A tap goes to the
 * quoted message when it is a row of the timeline drawn ([AttachmentContext.canGoTo]);
 * otherwise the quote is not tappable and its long-press is the row's.
 */
@Composable
private fun QuoteView(q: Shown.Quote, children: List<AttachmentNode>, cx: AttachmentContext) {
    // Not tappable (no ripple, no TalkBack action) when the tap would go nowhere; the session
    // checks again at the tap, since the list may have changed since this frame.
    val id = q.messageId?.takeIf(cx.canGoTo)
    val jumpLabel = str(R.string.room_render_jump_to_message)
    val tap = if (id != null) {
        Modifier.tap(cx, jumpLabel) { cx.goToQuoted(id) }
    } else {
        Modifier
    }
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier.widthIn(max = 560.dp).then(tap),
    ) {
        Barred(Modifier.padding(6.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (q.author != null || q.tsMs != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        if (q.author != null) {
                            Avatar(cx.serverId, q.avatarUrl, q.author, KindIcon.DIRECT, 18.dp, cx.clock)
                            Spacer(Modifier.width(6.dp))
                            // Measured first: the date is what gives way on a narrow line.
                            Text(
                                q.author,
                                style = MaterialTheme.typography.labelLarge,
                                fontWeight = FontWeight.Bold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Spacer(Modifier.width(6.dp))
                        }
                        q.tsMs?.let {
                            Text(
                                cx.formats.stamp(it),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.outline,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                    }
                }
                Caption(q.text, cx)
                if (children.isNotEmpty()) Attachments(children, cx)
            }
        }
    }
}

/** An integration's card: title (a link when it has one), who it is from, its text, and what nests in it. */
@Composable
private fun CardView(c: Shown.Card, children: List<AttachmentNode>, cx: AttachmentContext) {
    Barred {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            c.author?.let {
                Text(it, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            c.title?.let { LinkTitle(it, c.link, cx) }
            Caption(c.text, cx)
            if (children.isNotEmpty()) Attachments(children, cx)
        }
    }
}

/** A link preview: the site, the title (the link) and the description. No picture of another host. */
@Composable
private fun LinkPreviewView(l: Shown.LinkPreview, cx: AttachmentContext) {
    Barred(Modifier.widthIn(max = 480.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            l.site?.let {
                Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            l.title?.let { LinkTitle(it, l.url, cx) }
            l.description?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 6, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

/** A title that opens [link] through the room's safe path when it has one. */
@Composable
private fun LinkTitle(title: String, link: String?, cx: AttachmentContext) {
    val style = MaterialTheme.typography.bodyMedium
    if (link == null) {
        Text(title, style = style, fontWeight = FontWeight.SemiBold, maxLines = 3, overflow = TextOverflow.Ellipsis)
    } else {
        Text(
            title,
            style = style,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.tap(cx) { cx.open(link) },
        )
    }
}

/** Where a message's picture is. */
sealed interface PictureState {
    data object Loading : PictureState

    data class Loaded(val picture: Picture) : PictureState

    /** Not loaded; a tap tries again ([PictureHandle.retry]). */
    data object Failed : PictureState
}

/** A picture being shown: its state, and "try again" after a failure. */
class PictureHandle(private val state: State<PictureState>, private val onRetry: () -> Unit) : State<PictureState> {
    override val value: PictureState get() = state.value

    fun retry() = onRetry()
}

/**
 * A message's picture (or a custom emoji) of account [serverId] at [url], decoded for a place
 * whose longer side is [size]: from the cache, or loaded while it is on screen (leaving the
 * screen cancels a download nobody else waits for). A failure stays until [PictureHandle.retry],
 * or until the account signs in or comes back online.
 */
@Composable
fun rememberPicture(serverId: String, url: String, size: Dp): PictureHandle {
    val loader = LocalPictures.current
    val px = with(LocalDensity.current) { size.roundToPx() }.coerceAtLeast(1)
    val key = remember(serverId, url, px) { PictureLoader.Key(serverId, url, px, PictureKind.IMAGE) }
    val state = remember(key) {
        mutableStateOf(loader?.cached(key)?.let { PictureState.Loaded(it) } ?: PictureState.Loading)
    }
    var attempt by remember(key) { mutableIntStateOf(0) }
    if (loader != null) {
        val changes by loader.changes.collectAsStateWithLifecycle()
        LaunchedEffect(key, changes, attempt) {
            if (state.value is PictureState.Loaded && loader.cached(key) != null) return@LaunchedEffect
            if (state.value !is PictureState.Loaded) state.value = PictureState.Loading
            state.value = when (val r = loader.load(key)) {
                is PictureLoader.Result.Loaded -> PictureState.Loaded(r.image)
                is PictureLoader.Result.Failed -> when {
                    state.value is PictureState.Loaded -> state.value
                    // Too large or not an image: the file, in the picture's place; no retry.
                    r.lasting -> PictureState.Loaded(Picture.NotRaster)
                    else -> PictureState.Failed
                }
            }
        }
    }
    return remember(state, key) {
        PictureHandle(state) {
            loader?.retryNow(key)
            attempt++
        }
    }
}
