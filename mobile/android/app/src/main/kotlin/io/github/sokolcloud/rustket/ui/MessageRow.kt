package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import android.text.format.DateFormat
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.Typography
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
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
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.ThreadFocus
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.ffi.ThreadMark
import io.github.sokolcloud.rustket.ffi.ThreadSummary
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import io.github.sokolcloud.rustket.app.BusyReaction
import io.github.sokolcloud.rustket.app.DayLabel
import io.github.sokolcloud.rustket.app.DayRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LinkOpener
import io.github.sokolcloud.rustket.app.MentionLook
import io.github.sokolcloud.rustket.app.MenuRules
import io.github.sokolcloud.rustket.app.MessageActions
import io.github.sokolcloud.rustket.app.ReactRules
import io.github.sokolcloud.rustket.app.ReactionGlyph
import io.github.sokolcloud.rustket.app.ReactionRules
import io.github.sokolcloud.rustket.app.ReplyRules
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
import java.time.LocalDate
import java.time.ZoneId

/** The room's times in the device's locale, [zone] and 12/24-hour setting; [today] for the day labels. */
class RoomFormats(
    val time: (Long) -> String,
    val date: (Long) -> String,
    val stamp: (Long) -> String,
    val today: LocalDate,
    val zone: ZoneId,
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
        RoomFormats(format(hours), format("yMMMMd"), format("yMMMd$hours"), today, zone)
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
 * delivered. A long press opens the message's menu ([MessageActions.openMenu]: what the facade
 * lists, or "copy text" alone for a row it lists nothing for); a row with neither has none.
 * Reaction chips react where the room allows it ([canReact]), and a long press on one says who
 * reacted.
 */
@Composable
fun MessageLine(
    core: AppCore,
    serverId: String,
    session: RoomSession,
    item: TimelineItem.Message,
    epoch: ULong,
    formats: RoomFormats,
    highlighted: Boolean = false,
    /** Whether a quote of a message id has a row to go to ([AttachmentContext.canGoTo]). */
    canGoTo: (String) -> Boolean = { false },
    /** The room lets the user react (`RoomHeader.can_react`). */
    canReact: Boolean = false,
    /** Reactions of this row whose call has not answered. */
    busy: Set<BusyReaction> = emptySet(),
) {
    val row = item.row
    val model = item.model
    val actions = session.actions
    // Per row and per epoch: a new timeline forgets what was revealed.
    var revealed by remember(epoch, row.id) { mutableStateOf(false) }
    val resolver = LocalTexts.current
    val hasText = when (row.body) {
        is MessageBody.Rich -> model.body.orEmpty().any { b -> b.runs.any { it.text.isNotEmpty() } }
        is MessageBody.System -> true
        MessageBody.Encrypted, MessageBody.Removed -> false
    }
    val mayAct = MenuRules.mayAct(row)
    val pending = row.delivery == Delivery.Sending
    val menuLabel = tr(text(ReplyRules.menuLabel(mayAct)))
    val openMenu = if (hasText || mayAct) ({ actions.openMenu(row, model, hasText) }) else null
    val longPress = if (openMenu == null) {
        Modifier
    } else {
        Modifier
            .pointerInput(row.id, row.revision) { detectTapGestures(onLongPress = { openMenu() }) }
            // TalkBack reaches the menu as the row's long-press action.
            .semantics {
                onLongClick(label = menuLabel) {
                    openMenu()
                    true
                }
            }
    }
    val opener = rememberLinkOpener(core)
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
                    // A room's reply also sent to it: a tap opens its thread there.
                    if (session.thread == null) row.inThread?.let {
                        InThreadLine(it) {
                            val open = ThreadRules.opening(row)
                            session.openThread(open.id, open.tmid, ThreadFocus.Row(row.id))
                        }
                    }
                    if (!item.grouped) Header(row, formats)
                    Body(row, model.body, revealed, { revealed = true }, formats, opener::open)
                    RowTexts.textCut(row.body)?.let { Note(tr(it)) }
                    if (item.grouped && (row.edited || pending)) Marks(row)
                    if (model.attachments.isNotEmpty()) {
                        Attachments(
                            model.attachments,
                            AttachmentContext(
                                serverId,
                                formats,
                                revealed,
                                { revealed = true },
                                opener::open,
                                session::goToQuoted,
                                canGoTo,
                                core.clock,
                                onLongPress = openMenu,
                            ),
                        )
                    }
                    RowTexts.hidden(row).forEach { Note(tr(it)) }
                    if (row.reactions.isNotEmpty() || row.moreReactions > 0u) {
                        Reactions(serverId, row, canReact, busy, actions)
                    }
                    if (session.thread == null) {
                        row.thread?.let { ThreadLine(serverId, it, formats, core.clock) { session.openThread(row.id, row.id, ThreadFocus.None) } }
                    }
                    if (row.delivery is Delivery.Failed) Failed(session, row)
                }
            }
        }
    }
}

/** Opens a link of the app's (a room's links, the privacy policy) in another app, or says there is none. */
@Composable
fun rememberLinkOpener(core: AppCore): LinkOpener {
    val context = LocalContext.current
    return remember(context, core) {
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

/** A dimmed line about what the core left out of the row (a cut text, hidden attachments). */
@Composable
private fun Note(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        fontStyle = FontStyle.Italic,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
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
private fun Body(
    row: MessageRow,
    blocks: List<RichBlock>?,
    revealed: Boolean,
    onReveal: () -> Unit,
    formats: RoomFormats,
    open: (String) -> Unit,
) {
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
    RichBlocks(blocks, revealed, onReveal, formats.stamp, open)
}

/** Rich text blocks as drawn (a message's body, a caption, a quote's text). */
@Composable
internal fun RichBlocks(
    blocks: List<RichBlock>,
    revealed: Boolean,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    open: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        for (block in blocks) RichBlockLine(block, revealed, onReveal, formatTime, onLink = open)
    }
}

@Composable
private fun RichBlockLine(
    block: RichBlock,
    revealed: Boolean,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
) {
    if (block.quoteDepth == 0) {
        BlockContent(block, revealed, onReveal, formatTime, onLink)
        return
    }
    val bar = MaterialTheme.colorScheme.outlineVariant
    // Only a quote measures its text twice (its bars are as tall as the text).
    Row(modifier = Modifier.height(IntrinsicSize.Min)) {
        repeat(block.quoteDepth) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(bar))
            Spacer(Modifier.width(8.dp))
        }
        Box(modifier = Modifier.weight(1f)) { BlockContent(block, revealed, onReveal, formatTime, onLink) }
    }
}

@Composable
private fun BlockContent(
    block: RichBlock,
    revealed: Boolean,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
) {
    val styles = MaterialTheme.typography
    val text = annotated(block.runs, revealed, onReveal, formatTime, onLink)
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
private fun annotated(
    runs: List<RichRun>,
    revealed: Boolean,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
): AnnotatedString {
    val colors = MaterialTheme.colorScheme
    val spoilerLabel = str(R.string.mobile_room_spoiler)
    return remember(runs, revealed, colors, formatTime) {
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
                val shown = run.timestampMs?.let(formatTime) ?: run.text
                when {
                    hidden -> withLink(LinkAnnotation.Clickable(spoilerLabel) { onReveal() }) {
                        withStyle(style) { append(shown) }
                    }
                    link != null -> withLink(
                        LinkAnnotation.Clickable(
                            link,
                            TextLinkStyles(SpanStyle(color = colors.primary, textDecoration = TextDecoration.Underline)),
                        ) { onLink(link) },
                    ) { withStyle(style) { append(shown) } }
                    else -> withStyle(style) { append(shown) }
                }
            }
        }
    }
}

/**
 * The reaction chips (as the facade lists them: sorted by key, at most 50) and "+N". A tap sets
 * or removes the user's reaction where the room allows it ([canReact]; elsewhere it says who
 * reacted, as a long press does everywhere); a chip whose call has not answered shows busy and
 * takes no tap. Nothing changes before the timeline shows it. Each chip is 48 dp to touch.
 */
@Composable
private fun Reactions(serverId: String, row: MessageRow, canReact: Boolean, busy: Set<BusyReaction>, actions: MessageActions) {
    val colors = MaterialTheme.colorScheme
    val whoLabel = str(R.string.room_timeline_act_reactions)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        for (r in row.reactions) {
            val description = tr(RowTexts.reaction(r.emoji, r.count, r.mine))
            val waiting = ReactRules.busy(busy, row.id, r)
            val clickLabel = when {
                !canReact -> whoLabel
                r.mine -> str(R.string.mobile_room_remove_reaction)
                else -> str(R.string.mobile_room_add_this_reaction)
            }
            val shape = RoundedCornerShape(12.dp)
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .minimumInteractiveComponentSize()
                    .combinedClickable(
                        onClickLabel = clickLabel,
                        onLongClickLabel = whoLabel,
                        role = Role.Button,
                        onLongClick = { actions.openWho(row.id) },
                        onClick = { if (!canReact) actions.openWho(row.id) else if (!waiting) actions.tapChip(row.id, r) },
                    )
                    .semantics(mergeDescendants = true) { contentDescription = description },
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .heightIn(min = 24.dp)
                        .background(if (r.mine) colors.primaryContainer else colors.surfaceContainerHigh, shape)
                        .border(1.dp, if (r.mine) colors.primary else Color.Transparent, shape)
                        .alpha(if (waiting) 0.5f else 1f)
                        .padding(horizontal = 8.dp, vertical = 2.dp),
                ) {
                    EmojiGlyph(serverId, r.emoji, r.imageUrl)
                    Spacer(Modifier.width(4.dp))
                    if (waiting) {
                        CircularProgressIndicator(modifier = Modifier.size(10.dp), strokeWidth = 1.5.dp)
                    } else {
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
        RowTexts.moreReactions(row.moreReactions)?.let { label ->
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .minimumInteractiveComponentSize()
                    .clickable(onClickLabel = whoLabel, role = Role.Button) { actions.openWho(row.id) },
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .heightIn(min = 24.dp)
                        .background(colors.surfaceContainerHigh, RoundedCornerShape(12.dp))
                        .padding(horizontal = 8.dp, vertical = 2.dp),
                ) {
                    Text(tr(label), style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
                }
            }
        }
    }
}

/**
 * A reaction's emoji: a custom emoji's picture, in a place of its size from the start (empty
 * while it loads, so that the chips never move when it comes); its text when it has no
 * picture or the picture cannot be had. The chip says which emoji it is in any case.
 */
@Composable
internal fun EmojiGlyph(serverId: String, emoji: String, imageUrl: String?) {
    val picture = imageUrl?.takeIf { it.isNotEmpty() }?.let { rememberPicture(serverId, it, EMOJI_SIZE) }
    val state = picture?.value
    val bitmap = (state as? PictureState.Loaded)?.picture as? Picture.Bitmap
    val failed = state == PictureState.Failed || state is PictureState.Loaded && bitmap == null
    val glyph = ReactionRules.glyph(hasPicture = picture != null, loaded = bitmap != null, failed = failed)
    when {
        bitmap != null -> Image(
            bitmap.image,
            contentDescription = null,
            contentScale = ContentScale.Fit,
            modifier = Modifier.size(EMOJI_SIZE),
        )
        glyph == ReactionGlyph.BLANK -> Spacer(Modifier.size(EMOJI_SIZE))
        else -> Text(
            emoji,
            style = MaterialTheme.typography.bodySmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 160.dp),
        )
    }
}

private val EMOJI_SIZE = 18.dp

/**
 * A parent's thread summary: up to three participants' faces, "%{count} reply", "Last reply …"
 * and the unread mark, as the desktop's; the whole line (48 dp high) opens the thread.
 */
@Composable
private fun ThreadLine(serverId: String, summary: ThreadSummary, formats: RoomFormats, clock: () -> Long, onOpen: () -> Unit) {
    val primary = MaterialTheme.colorScheme.primary
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClick = onOpen),
    ) {
        Icon(AppIcons.Thread, contentDescription = null, tint = primary, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(6.dp))
        // Faces only: a participant has no name here, and the count says the rest.
        val faces = ThreadRules.faces(summary)
        for (p in faces) {
            Avatar(serverId, p.avatarUrl, "", KindIcon.DIRECT, FACE, clock)
            Spacer(Modifier.width(2.dp))
        }
        if (faces.isNotEmpty()) Spacer(Modifier.width(4.dp))
        Text(
            tr(RowTexts.replies(summary.replies)),
            style = MaterialTheme.typography.labelLarge,
            color = primary,
            maxLines = 1,
        )
        summary.lastReplyMs?.let { ms ->
            Spacer(Modifier.width(8.dp))
            Text(
                tr(ThreadRules.lastReply(ThreadRules.lastReplyTime(ms, formats.today, formats.zone, formats.time, formats.stamp))),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
        }
        summary.unread?.let { mark ->
            Spacer(Modifier.width(8.dp))
            ThreadMarkDot(mark)
        }
    }
}

/** A thread's unread mark: filled and labelled, or a plain dot, in the colour of its kind. */
@Composable
fun ThreadMarkDot(mark: ThreadMark) {
    val label = ThreadRules.markLabel(mark)?.let { tr(it) }
    val color = toneColors(RowRules.tone(mark.variant)).first
    val size = if (mark.filled) 12.dp else 8.dp
    Box(
        Modifier
            .size(size)
            .clip(CircleShape)
            .background(color)
            .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier),
    )
}

private val FACE = 18.dp

/** "Replied in a thread: …" above a reply also sent to the room; a tap opens the thread at it. */
@Composable
private fun InThreadLine(excerpt: String, onOpen: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClick = onOpen),
    ) {
        Icon(AppIcons.Thread, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        Text(
            tr(ThreadRules.inThread(excerpt)),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** "Message not sent", why, and "Retry" / "Discard" (the desktop's failed row). */
@Composable
private fun Failed(session: RoomSession, row: MessageRow) {
    val retrying by session.retrying.collectAsStateWithLifecycle()
    val timeline by session.timeline.collectAsStateWithLifecycle()
    val lines = RowTexts.failed(row.delivery, timeline?.header?.send)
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
