package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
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
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.AttachmentNode
import io.github.sokolcloud.rustket.app.AttachmentRules
import io.github.sokolcloud.rustket.app.CardTap
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.MediaKind
import io.github.sokolcloud.rustket.app.MediaPlace
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.PictureShown
import io.github.sokolcloud.rustket.app.PictureTap
import io.github.sokolcloud.rustket.app.TapRules
import io.github.sokolcloud.rustket.app.FileKind
import io.github.sokolcloud.rustket.app.FileSizes
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.PictureFrom
import io.github.sokolcloud.rustket.app.PictureKind
import io.github.sokolcloud.rustket.app.PictureLoader
import io.github.sokolcloud.rustket.app.RichBlock
import io.github.sokolcloud.rustket.app.Shown

/** What drawing a row's attachments needs from the row. */
class AttachmentContext(
    val serverId: String,
    val formats: RoomFormats,
    val revealed: Boolean,
    /** Given what the block says once shown. */
    val onReveal: Reveal,
    val open: (String) -> Unit,
    /** A tap on a quote of this message id: the message is shown where it lives ([io.github.sokolcloud.rustket.app.AppCore.showMessage]). */
    val goToQuoted: (String) -> Unit,
    /** The app's clock (elapsed time), for avatars that wait to be asked again. */
    val clock: () -> Long,
    /** The row's long-press (its menu), so that a tappable part does not swallow it; null: none. */
    val onLongPress: (() -> Unit)? = null,
    /** What [onLongPress] is read out as (the row's menu). */
    val longPressLabel: String? = null,
    /** Where pictures open full screen, files download and sounds play; null: they take no tap. */
    val media: MediaContext? = null,
) {
    /** For what is inside a quote: a picture there opens alone. */
    fun inQuote(): AttachmentContext =
        AttachmentContext(serverId, formats, revealed, onReveal, open, goToQuoted, clock, onLongPress, longPressLabel, media?.inQuote())
}

/** The app and the room or thread screen a row is drawn on, for its pictures, files and sounds; [card]: the row's message; [quoted]: inside a quote of it. */
class MediaContext(val core: AppCore, val place: MediaPlace, val card: String? = null, val quoted: Boolean = false) {
    fun inQuote(): MediaContext = MediaContext(core, place, card, quoted = true)
}

/** A tap on a part of an attachment that keeps the row's long-press. */
@OptIn(ExperimentalFoundationApi::class)
private fun Modifier.tap(cx: AttachmentContext, label: String? = null, onClick: () -> Unit): Modifier =
    combinedClickable(onClickLabel = label, role = Role.Button, onLongClickLabel = cx.longPressLabel, onLongClick = cx.onLongPress, onClick = onClick)

/** A message's attachments in the facade's order, nested ones inside their quote or card. */
@Composable
fun Attachments(nodes: List<AttachmentNode>, cx: AttachmentContext, modifier: Modifier = Modifier) {
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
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
 * so that the rows around it never move. A tap on the picture (or while it loads) opens the
 * viewer ([TapRules.picture]).
 */
@Composable
private fun PictureView(p: Shown.Picture, cx: AttachmentContext) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Caption(p.caption, cx)
        val mark = AttachmentRules.encryptedMark(p)
        if (p.name != null || p.size != null || mark != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                mark?.let { EncryptedMark(tr(it)) }
                p.name?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = nameLines(),
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                p.size?.let {
                    Spacer(Modifier.width(4.dp))
                    Text("(${sizeText(it)})", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                }
            }
        }
        val box = p.box
        val state = rememberPicture(cx.serverId, p.url, box.longerDp.dp)
        val description = p.name ?: str(R.string.preview_image)
        val shown = when (val v = state.value) {
            PictureState.Loading -> PictureShown.LOADING
            PictureState.Failed -> PictureShown.FAILED
            is PictureState.Loaded -> if (v.picture is Picture.Bitmap) PictureShown.BITMAP else PictureShown.FILE
        }
        val media = cx.media
        val viewerLabel = str(R.string.room_timeline_open_in_viewer)
        val open = if (media != null && TapRules.picture(shown, p.fullUrl != null) == PictureTap.VIEWER) {
            Modifier.readerBackFrom(p.fullUrl ?: p.url, media.card).tap(cx, viewerLabel) {
                media.core.openMedia(
                    OpenMedia(media.place.room, media.place.thread, MediaKind.PICTURE, p.fullUrl ?: p.url, p.name, p.url, box, media.card, if (media.quoted) PictureFrom.QUOTE else PictureFrom.MESSAGES),
                )
            }
        } else {
            Modifier
        }
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .widthIn(max = box.widthDp.dp)
                .fillMaxWidth()
                .aspectRatio(box.widthDp.toFloat() / box.heightDp)
                .clip(RoundedCornerShape(8.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                .then(open),
        ) {
            when (val s = state.value) {
                is PictureState.Loaded -> when (val picture = s.picture) {
                    is Picture.Bitmap -> Image(
                        picture.image,
                        contentDescription = description,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.fillMaxSize(),
                    )
                    // An SVG or no image at all: shown as the file it is, with a file card's
                    // tap and menu ([PictureTap.FILE]); never decoded by the app.
                    is Picture.Letter, Picture.NotRaster -> if (media != null && TapRules.picture(shown, p.fullUrl != null) == PictureTap.FILE) {
                        PictureAsFile(p, description, cx, media)
                    } else {
                        FileInBox(p, description)
                    }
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

/**
 * A picture shown as a file in its place, acting as a file card: a tap downloads it and opens it
 * with another app (a tap while it downloads cancels), the three-dot button has Save to phone,
 * Share and "Open with" ([FileMenu]).
 */
@Composable
private fun PictureAsFile(p: Shown.Picture, description: String, cx: AttachmentContext, media: MediaContext) {
    val ref = remember(cx.serverId, p.fullUrl, p.url, p.name) { FileRef(cx.serverId, p.fullUrl ?: p.url, p.name) }
    val actor = rememberFileActor(media.core, ref)
    val state = actor.state.value
    val tap = TapRules.card(FileKind.OTHER, ref.url, state, rememberFileThere(state))
    val label = TapRules.label(FileKind.OTHER, state, tap, null)
    val failure = (state as? DownloadState.Failed)?.let { tr(it.error) }
    SayFailure(media.core.failureVoices, ref, failure, actor.tries.value)
    val say = rememberSay()
    val stopped = str(R.string.mobile_error_cancelled)
    Box(
        Modifier.fillMaxSize().tap(cx, label?.let { tr(it) }) {
            if (TapRules.stops(state, null)) say(stopped)
            when (tap) {
                CardTap.CANCEL -> media.core.downloads(ref.serverId)?.cancel(ref.url)
                CardTap.NONE -> Unit
                else -> actor.act(FileAction.OPEN)
            }
        },
    ) {
        if (state is DownloadState.Running) {
            val progress = downloadingText(state)
            Box(Modifier.fillMaxSize().clearAndSetSemantics { contentDescription = progress }, contentAlignment = Alignment.Center) {
                DownloadRing(state, progress, Modifier.size(32.dp))
            }
        } else {
            FileInBox(p, description, error = failure)
        }
        Box(Modifier.align(Alignment.TopEnd)) { FileMenuButton(actor) }
    }
}

/** A file's mark, its name and [error] in a picture's place; [description] is read where it has no name. */
@Composable
private fun FileInBox(p: Shown.Picture, description: String, error: String? = null) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
        modifier = Modifier.fillMaxSize().padding(8.dp),
    ) {
        Icon(
            AppIcons.File,
            contentDescription = description.takeIf { p.name == null },
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(24.dp),
        )
        p.name?.let { Text(it, style = MaterialTheme.typography.labelSmall, maxLines = 2, overflow = TextOverflow.Ellipsis) }
        error?.let {
            Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

/**
 * A file: its kind's mark, name, size and extension, and its caption above (as the desktop).
 * With a place to act in ([AttachmentContext.media]) and an address: a tap downloads it (a ring
 * with the progress; a tap on it cancels) and opens it, a video on its screen, a sound in the
 * card's player ([FileCards]); its menu (a long press, the three-dot button) saves, shares and
 * opens it with another app.
 */
@Composable
private fun FileCardView(f: Shown.FileCard, cx: AttachmentContext) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Caption(f.caption, cx)
        val media = cx.media
        val url = f.url
        if (media == null || url == null) {
            Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(8.dp), modifier = Modifier.widthIn(max = 320.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
                    KindMark(f.kind)
                    Spacer(Modifier.width(10.dp))
                    FileLines(f, null)
                }
            }
        } else {
            FileCard(f, FileRef(cx.serverId, url, f.name), media, cx.onLongPress, cx.longPressLabel)
        }
    }
}

/** The mark of a file's kind. */
@Composable
internal fun KindMark(kind: FileKind) {
    val (icon, label) = when (kind) {
        FileKind.AUDIO -> AppIcons.Audio to R.string.preview_audio
        FileKind.VIDEO -> AppIcons.Play to R.string.preview_video
        FileKind.OTHER -> AppIcons.File to R.string.preview_file
    }
    Icon(icon, contentDescription = str(label), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(28.dp))
}

/** The card's name and the line under it: the size and extension, or [below] in their place. */
@Composable
internal fun FileLines(f: Shown.FileCard, below: String?, error: Boolean = false, maxLines: Int = 3) {
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            AttachmentRules.encryptedMark(f)?.let { EncryptedMark(tr(it)) }
            Text(
                f.name ?: str(R.string.room_render_file),
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.SemiBold,
                maxLines = nameLines(),
                overflow = TextOverflow.Ellipsis,
            )
        }
        val meta = below ?: listOfNotNull(f.size?.let { sizeText(it) }, f.extension).joinToString(" · ")
        if (meta.isNotEmpty()) {
            Text(
                meta,
                style = MaterialTheme.typography.labelSmall,
                color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = maxLines,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The quiet lock before an end-to-end encrypted file's name, described by [description] ("Encrypted file"). */
@Composable
internal fun EncryptedMark(description: String) {
    Icon(
        AppIcons.Locked,
        contentDescription = description,
        tint = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(end = 4.dp).size(14.dp),
    )
}

/** A size in the user's units, for the file cards. */
@Composable
internal fun fileSize(bytes: Long): String = sizeText(bytes)

/**
 * A quoted message: who wrote it and when, its text, its own attachments. A tap shows the quoted
 * message where it lives (the facade finds it: its room, its thread, older pages); a quote that
 * names no message of this server is not tappable and its long-press is the row's.
 */
@Composable
private fun QuoteView(q: Shown.Quote, children: List<AttachmentNode>, cx: AttachmentContext) {
    val id = q.messageId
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
        // "Quote of …" in the author's place, "Quote, <time>" in the time's, else the bar says it.
        val quoteOf = q.author?.let { str(R.string.room_composer_quoting, it) }
        Barred(Modifier.padding(6.dp), radius = 2.dp, spoken = if (q.author == null && q.tsMs == null) str(R.string.room_composer_format_quote) else null) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (q.author != null || q.tsMs != null) {
                    // At a large font the date goes under the author instead of being cut to nothing.
                    WrappingLine(6.dp) { givesWay ->
                        if (q.author != null) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Avatar(cx.serverId, q.avatarUrl, q.author, KindIcon.DIRECT, 18.dp, cx.clock)
                                Spacer(Modifier.width(6.dp))
                                // Measured first: the date is what gives way on a narrow line.
                                Text(
                                    q.author,
                                    style = MaterialTheme.typography.labelLarge,
                                    fontWeight = FontWeight.Bold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.semantics { quoteOf?.let { contentDescription = it } },
                                )
                            }
                        }
                        q.tsMs?.let {
                            val stamp = cx.formats.stamp(it)
                            val quoteAt = str(R.string.mobile_room_quote_at, stamp)
                            val at = if (q.author == null) Modifier.semantics { contentDescription = quoteAt } else Modifier
                            Text(
                                stamp,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = givesWay.then(at),
                            )
                        }
                    }
                }
                q.linkHost?.let { LinkHost(it) }
                Caption(q.text, cx)
                if (children.isNotEmpty()) Attachments(children, remember(cx) { cx.inQuote() })
            }
        }
    }
}

/** Where a link leads, on lines of its own and whole: what stands above does not push it out. */
@Composable
private fun LinkHost(host: String) {
    Text("($host)", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** An integration's card: title (a link when it has one), who it is from, its text, and what nests in it. */
@Composable
private fun CardView(c: Shown.Card, children: List<AttachmentNode>, cx: AttachmentContext) {
    Barred(radius = 2.dp) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            c.author?.let {
                Text(it, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            c.title?.let { LinkTitle(it, c.link, cx) }
            c.linkHost?.let { LinkHost(it) }
            Caption(c.text, cx)
            if (children.isNotEmpty()) Attachments(children, cx)
        }
    }
}

/** A link preview: the site, the title (the link) and the description. No picture of another host. */
@Composable
private fun LinkPreviewView(l: Shown.LinkPreview, cx: AttachmentContext) {
    Barred(Modifier.widthIn(max = 480.dp), radius = 2.dp) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            // The host comes first and may take more than a line: its end says whose it is.
            l.site?.let {
                Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 5, overflow = TextOverflow.Ellipsis)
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
