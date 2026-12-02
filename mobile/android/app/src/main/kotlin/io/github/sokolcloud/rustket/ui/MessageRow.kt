package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.os.Build
import android.text.format.DateFormat
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import androidx.core.os.ConfigurationCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.DayLabel
import io.github.sokolcloud.rustket.app.DayRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LinkOpener
import io.github.sokolcloud.rustket.app.MentionLook
import io.github.sokolcloud.rustket.app.RichBlock
import io.github.sokolcloud.rustket.app.RichKind
import io.github.sokolcloud.rustket.app.RichRules
import io.github.sokolcloud.rustket.app.RichRun
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.RowTexts
import io.github.sokolcloud.rustket.app.TimelineItem
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.PreviewKind
import io.github.sokolcloud.rustket.ffi.ReactionStub
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.launch

/** The room's times in the device's locale, zone and 12/24-hour setting; [today] for the day labels. */
class RoomFormats(
    val time: (Long) -> String,
    val date: (Long) -> String,
    val stamp: (Long) -> String,
    val today: LocalDate,
)

/** The formats, read again each minute (the 12/24-hour setting and the zone are no configuration change). */
@Composable
fun rememberRoomFormats(): RoomFormats {
    val config = LocalConfiguration.current
    val context = LocalContext.current
    val now = rememberNow(System::currentTimeMillis, enabled = true, periodMs = 60_000)
    val is24 = remember(now) { DateFormat.is24HourFormat(context) }
    val zone = remember(now) { ZoneId.systemDefault() }
    val today = DayRules.today(now, zone)
    return remember(config, is24, zone, today) {
        val locale = ConfigurationCompat.getLocales(config)[0] ?: java.util.Locale.getDefault()
        val icuZone = android.icu.util.TimeZone.getTimeZone(zone.id)
        fun format(skeleton: String): (Long) -> String {
            val f = android.icu.text.DateFormat.getInstanceForSkeleton(skeleton, locale).apply { timeZone = icuZone }
            return { ms -> f.format(java.util.Date(ms)) }
        }
        val hours = if (is24) "Hm" else "hm"
        RoomFormats(format(hours), format("yMMMMd"), format("yMMMd$hours"), today)
    }
}

@Composable
fun DaySeparator(item: TimelineItem.Day, formats: RoomFormats) {
    val label = when (DayRules.label(item.day, formats.today)) {
        DayLabel.TODAY -> str(R.string.room_timeline_today)
        DayLabel.YESTERDAY -> str(R.string.room_timeline_yesterday)
        DayLabel.DATE -> formats.date(item.atMs)
    }
    Box(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(12.dp)) {
            Text(
                label,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
    }
}

@Composable
fun UnreadDivider() {
    val color = MaterialTheme.colorScheme.error
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)) {
        HorizontalDivider(color = color, modifier = Modifier.weight(1f))
        Text(
            str(R.string.room_timeline_unread),
            style = MaterialTheme.typography.labelMedium,
            color = color,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        HorizontalDivider(color = color, modifier = Modifier.weight(1f))
    }
}

private val AVATAR = 36.dp

/**
 * One message: the author's avatar and name with the time (unless it continues the previous
 * message's group), the body, its attachments, reactions and thread replies, and how it was
 * delivered. A long press offers "copy text".
 */
@Composable
fun MessageLine(
    core: AppCore,
    serverId: String,
    session: RoomSession,
    item: TimelineItem.Message,
    epoch: ULong,
    me: String?,
    formats: RoomFormats,
    highlighted: Boolean = false,
) {
    val row = item.row
    // Per row and per epoch: a new timeline forgets what was revealed or opened.
    var menu by remember(epoch, row.id) { mutableStateOf(false) }
    val blocks = remember(row.revision, me, formats) {
        (row.body as? MessageBody.Rich)?.let { RichRules.blocks(it.text, me, formats.stamp) }
    }
    val resolver = LocalTexts.current
    val copyText: String? = when (val body = row.body) {
        is MessageBody.Rich -> blocks?.let(RichRules::plain)?.takeIf { it.isNotEmpty() }
        is MessageBody.System -> resolver.resolve(body.text)
        MessageBody.Encrypted, MessageBody.Removed -> null
    }
    val pending = row.delivery == Delivery.Sending
    val copyLabel = str(R.string.room_timeline_act_copy_text)
    val longPress = if (copyText == null) {
        Modifier
    } else {
        Modifier
            .pointerInput(row.id) { detectTapGestures(onLongPress = { menu = true }) }
            // TalkBack reaches "copy text" as the row's long-press action.
            .semantics {
                onLongClick(label = copyLabel) {
                    menu = true
                    true
                }
            }
    }
    val context = LocalContext.current
    val opener = remember(context, core) {
        LinkOpener(
            start = { url ->
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, url.toUri()))
                    true
                } catch (_: ActivityNotFoundException) {
                    false
                }
            },
            tell = core::post,
        )
    }
    val mark = if (highlighted) Modifier.background(MaterialTheme.colorScheme.primary.copy(alpha = 0.12f)) else Modifier
    Box(modifier = Modifier.fillMaxWidth().then(mark)) {
        val body = row.body
        if (body is MessageBody.System) {
            SystemLine(resolver.resolve(body.text), formats.time(row.tsMs), longPress)
        } else {
            Row(
                modifier = longPress
                    .fillMaxWidth()
                    .alpha(if (pending) 0.55f else 1f)
                    .padding(start = 12.dp, end = 12.dp, top = if (item.grouped) 2.dp else 10.dp, bottom = 2.dp),
            ) {
                if (item.grouped) {
                    Spacer(Modifier.width(AVATAR))
                } else {
                    Avatar(serverId, row.author.avatarUrl, authorName(row), KindIcon.DIRECT, AVATAR, core.clock)
                }
                Spacer(Modifier.width(10.dp))
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (!item.grouped) Header(row, formats)
                    Body(row, blocks, epoch, opener::open)
                    if (item.grouped && (row.edited || pending)) Marks(row)
                    for (a in row.attachments) AttachmentChip(a.kind, a.title)
                    if (row.reactions.isNotEmpty()) Reactions(row.reactions)
                    row.threadReplies?.takeIf { it > 0u }?.let { Replies(it) }
                    if (row.delivery is Delivery.Failed) Failed(session, row)
                }
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            val clipboard = LocalClipboard.current
            val scope = rememberCoroutineScope()
            DropdownMenuItem(
                text = { Text(str(R.string.room_timeline_act_copy_text)) },
                onClick = {
                    menu = false
                    val copied = copyText ?: return@DropdownMenuItem
                    scope.launch {
                        clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("message", copied)))
                        // Android 13 and later confirm a copy themselves.
                        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) core.post(text("room_timeline.copied"))
                    }
                },
            )
        }
    }
}

private fun authorName(row: MessageRow): String = row.author.name.ifBlank { row.author.username.orEmpty() }

@Composable
private fun Header(row: MessageRow, formats: RoomFormats) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            authorName(row),
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.Bold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        Spacer(Modifier.width(8.dp))
        Text(
            formats.time(row.tsMs),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
        )
        Spacer(Modifier.width(4.dp))
        Marks(row)
    }
}

/** "(edited)" and the pending clock. */
@Composable
private fun Marks(row: MessageRow) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (row.edited) {
            Text(
                str(R.string.room_render_edited),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (row.delivery == Delivery.Sending) {
            Spacer(Modifier.width(4.dp))
            Icon(
                AppIcons.Pending,
                contentDescription = str(R.string.mobile_room_sending),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(12.dp),
            )
        }
    }
}

@Composable
private fun SystemLine(text: String, time: String, modifier: Modifier) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
        modifier = modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 6.dp),
    ) {
        Text(
            text,
            style = MaterialTheme.typography.bodySmall,
            fontStyle = FontStyle.Italic,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.weight(1f, fill = false),
        )
        Spacer(Modifier.width(6.dp))
        Text(time, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.outline)
    }
}

@Composable
private fun Body(row: MessageRow, blocks: List<RichBlock>?, epoch: ULong, open: (String) -> Unit) {
    RowTexts.placeholder(row.body)?.let {
        Text(
            tr(it),
            style = MaterialTheme.typography.bodyMedium,
            fontStyle = FontStyle.Italic,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    if (blocks == null) return
    var revealed by remember(epoch, row.id) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        for (block in blocks) RichBlockLine(block, revealed, onReveal = { revealed = true }, onLink = open)
    }
}

@Composable
private fun RichBlockLine(block: RichBlock, revealed: Boolean, onReveal: () -> Unit, onLink: (String) -> Unit) {
    if (block.quoteDepth == 0) {
        BlockContent(block, revealed, onReveal, onLink)
        return
    }
    val bar = MaterialTheme.colorScheme.outlineVariant
    // Only a quote measures its text twice (its bars are as tall as the text).
    Row(modifier = Modifier.height(IntrinsicSize.Min)) {
        repeat(block.quoteDepth) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(bar))
            Spacer(Modifier.width(8.dp))
        }
        Box(modifier = Modifier.weight(1f)) { BlockContent(block, revealed, onReveal, onLink) }
    }
}

@Composable
private fun BlockContent(block: RichBlock, revealed: Boolean, onReveal: () -> Unit, onLink: (String) -> Unit) {
    val styles = MaterialTheme.typography
    val text = annotated(block.runs, revealed, onReveal, onLink)
    // A hidden spoiler is read out as its label, never as its text.
    val spoilerLabel = str(R.string.mobile_room_spoiler)
    val hidden = !revealed && block.runs.any { it.spoiler }
    val said = if (hidden) RichRules.spokenHidden(block.runs, spoilerLabel) else null
    Box(modifier = if (said != null) Modifier.semantics(mergeDescendants = true) { contentDescription = said } else Modifier) {
        BlockKindContent(block, text, styles)
    }
}

@Composable
private fun BlockKindContent(block: RichBlock, text: AnnotatedString, styles: Typography) {
    when (val k = block.kind) {
        RichKind.Paragraph -> if (block.runs.isEmpty()) Spacer(Modifier.height(8.dp)) else Text(text, style = styles.bodyMedium)
        is RichKind.Heading -> Text(
            text,
            style = when (k.level) {
                1 -> styles.titleLarge
                2 -> styles.titleMedium
                else -> styles.titleSmall
            },
            fontWeight = FontWeight.Bold,
        )
        is RichKind.Code -> Surface(
            color = MaterialTheme.colorScheme.surfaceContainerHighest,
            shape = RoundedCornerShape(6.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.padding(8.dp)) {
                k.language?.let {
                    Text(it, style = styles.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                }
                // Not wrapped: a long line scrolls sideways.
                Box(Modifier.horizontalScroll(rememberScrollState())) {
                    Text(text, style = styles.bodySmall.copy(fontFamily = FontFamily.Monospace), softWrap = false)
                }
            }
        }
        is RichKind.Item -> Row(modifier = Modifier.padding(start = (k.level * 16).dp)) {
            Text(k.marker, style = styles.bodyMedium, modifier = Modifier.widthIn(min = 18.dp))
            Spacer(Modifier.width(4.dp))
            Text(text, style = styles.bodyMedium)
        }
        is RichKind.Task -> Row {
            Text(if (k.done) "☑" else "☐", style = styles.bodyMedium)
            Spacer(Modifier.width(6.dp))
            Text(text, style = styles.bodyMedium)
        }
        RichKind.BigEmoji -> Text(text, style = TextStyle(fontSize = 34.sp))
        RichKind.Rule -> HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
    }
}

/** The runs of a block as one styled text: links open through [onLink], a hidden spoiler reveals. */
@Composable
private fun annotated(runs: List<RichRun>, revealed: Boolean, onReveal: () -> Unit, onLink: (String) -> Unit): AnnotatedString {
    val colors = MaterialTheme.colorScheme
    val spoilerLabel = str(R.string.mobile_room_spoiler)
    return remember(runs, revealed, colors) {
        buildAnnotatedString {
            for (run in runs) {
                val hidden = run.spoiler && !revealed
                val style = SpanStyle(
                    fontWeight = if (run.bold || run.mention != null) FontWeight.Bold else null,
                    fontStyle = if (run.italic) FontStyle.Italic else null,
                    textDecoration = if (run.strike) TextDecoration.LineThrough else null,
                    fontFamily = if (run.code) FontFamily.Monospace else null,
                    background = when {
                        hidden -> colors.onSurfaceVariant
                        run.mention == MentionLook.ME -> colors.primary
                        run.mention == MentionLook.EVERYONE -> colors.tertiaryContainer
                        run.code -> colors.surfaceContainerHighest
                        else -> Color.Unspecified
                    },
                    color = when {
                        hidden -> colors.onSurfaceVariant
                        run.mention == MentionLook.ME -> colors.onPrimary
                        run.mention == MentionLook.EVERYONE -> colors.onTertiaryContainer
                        run.mention != null -> colors.primary
                        else -> Color.Unspecified
                    },
                )
                val link = run.link
                when {
                    hidden -> withLink(LinkAnnotation.Clickable(spoilerLabel) { onReveal() }) {
                        withStyle(style) { append(run.text) }
                    }
                    link != null -> withLink(
                        LinkAnnotation.Clickable(
                            link,
                            TextLinkStyles(SpanStyle(color = colors.primary, textDecoration = TextDecoration.Underline)),
                        ) { onLink(link) },
                    ) { withStyle(style) { append(run.text) } }
                    else -> withStyle(style) { append(run.text) }
                }
            }
        }
    }
}

@Composable
private fun AttachmentChip(kind: PreviewKind, title: String?) {
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
            Icon(
                AppIcons.Attachment,
                contentDescription = tr(RowTexts.kindName(kind)),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(16.dp),
            )
            Spacer(Modifier.width(6.dp))
            Text(tr(RowTexts.attachment(kind, title)), style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun Reactions(reactions: List<ReactionStub>) {
    val colors = MaterialTheme.colorScheme
    FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        for (r in reactions) {
            val description = tr(RowTexts.reaction(r.emoji, r.count, r.mine))
            val shape = RoundedCornerShape(12.dp)
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .heightIn(min = 24.dp)
                    .background(if (r.mine) colors.primaryContainer else colors.surfaceContainerHigh, shape)
                    .border(1.dp, if (r.mine) colors.primary else Color.Transparent, shape)
                    .padding(horizontal = 8.dp, vertical = 2.dp)
                    .semantics(mergeDescendants = true) { contentDescription = description },
            ) {
                Text(r.emoji, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 160.dp))
                Spacer(Modifier.width(4.dp))
                Text(
                    r.count.toString(),
                    style = MaterialTheme.typography.labelSmall,
                    color = if (r.mine) colors.onPrimaryContainer else colors.onSurfaceVariant,
                    fontWeight = if (r.mine) FontWeight.Bold else null,
                )
            }
        }
    }
}

@Composable
private fun Replies(count: ULong) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(AppIcons.Thread, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        Text(tr(RowTexts.replies(count)), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
    }
}

/** "Message not sent", why, and "Retry" / "Discard" (the desktop's failed row). */
@Composable
private fun Failed(session: RoomSession, row: MessageRow) {
    val retrying by session.retrying.collectAsStateWithLifecycle()
    val lines = RowTexts.failed(row.delivery)
    val error = MaterialTheme.colorScheme.error
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(AppIcons.Error, contentDescription = null, tint = error, modifier = Modifier.size(14.dp))
            Spacer(Modifier.width(4.dp))
            Text(tr(lines[0]), style = MaterialTheme.typography.labelMedium, color = error)
        }
        Text(tr(lines[1]), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row {
            TextButton(onClick = { session.retrySend(row.id) }, enabled = row.id !in retrying) {
                Text(str(R.string.room_timeline_retry))
            }
            TextButton(onClick = { session.discard(row.id) }) { Text(str(R.string.room_timeline_discard)) }
        }
    }
}
