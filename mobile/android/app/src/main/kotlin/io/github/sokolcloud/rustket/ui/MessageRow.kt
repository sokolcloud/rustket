package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import android.os.Handler
import android.os.Looper
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.Typography
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import androidx.core.os.ConfigurationCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.RowLock
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.HiddenWords
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CardRules
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.app.CollapseRules
import io.github.sokolcloud.rustket.app.RowPart
import io.github.sokolcloud.rustket.ffi.Collapsed
import io.github.sokolcloud.rustket.app.MediaPlace
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.ThreadFocus
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.ThreadMark
import io.github.sokolcloud.rustket.ffi.ThreadSummary
import io.github.sokolcloud.rustket.ffi.UnsentMark
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import io.github.sokolcloud.rustket.app.BusyReaction
import io.github.sokolcloud.rustket.app.DayLabel
import io.github.sokolcloud.rustket.app.DayRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.AppTarget
import io.github.sokolcloud.rustket.app.DiscussionRules
import io.github.sokolcloud.rustket.app.LinkOpener
import io.github.sokolcloud.rustket.app.MenuKey
import io.github.sokolcloud.rustket.app.MenuKeys
import io.github.sokolcloud.rustket.app.MenuRules
import io.github.sokolcloud.rustket.app.MessageActions
import io.github.sokolcloud.rustket.app.MessageModels
import io.github.sokolcloud.rustket.app.MorePlace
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
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.TimelineItem
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import java.time.LocalDate
import java.time.ZoneId

/** The room's times in the app's locale, the device's [zone] and the app's clock ([LocalIs24]); [today] for the day labels. */
class RoomFormats(
    val time: (Long) -> String,
    val date: (Long) -> String,
    val stamp: (Long) -> String,
    val today: LocalDate,
    val zone: ZoneId,
)

/** The formats, read again each minute (the zone is no configuration change) and when the clock changes. */
@Composable
fun rememberRoomFormats(): RoomFormats {
    val config = LocalConfiguration.current
    val now = rememberNow(System::currentTimeMillis, enabled = true, periodMs = 60_000)
    val is24 = LocalIs24.current
    val zone = remember(now) { ZoneId.systemDefault() }
    val today = DayRules.today(now, zone)
    return remember(config, is24, zone, today) {
        val locale = ConfigurationCompat.getLocales(config)[0] ?: java.util.Locale.getDefault()
        val icuZone = android.icu.util.TimeZone.getTimeZone(zone.id)
        fun format(skeleton: String): (Long) -> String {
            val f = android.icu.text.DateFormat.getInstanceForSkeleton(skeleton, locale).apply { timeZone = icuZone }
            return { ms -> f.format(java.util.Date(ms)) }
        }
        val hours = ClockRules.hours(is24)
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
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp).semantics { heading() },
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
            modifier = Modifier.padding(horizontal = 8.dp).semantics { heading() },
        )
        HorizontalDivider(color = color, modifier = Modifier.weight(1f))
    }
}

private val AVATAR = 36.dp

/** The author's place in a row: the avatar at its top left, the card's tap target (48 dp) around it, the gap to the text included. */
private val AUTHOR_BOX = 48.dp

/**
 * One message: the author's avatar and name with the time (unless it continues the previous
 * message's group), the body, its attachments, reactions and thread replies, and how it was
 * delivered. A long press opens the message's menu ([MessageActions.openMenu]: what the facade
 * lists, or "copy text" alone for a row it lists nothing for); a row with neither has none.
 * Reaction chips react where the room allows it ([canReact]), and a long press on one says who
 * reacted.
 *
 * To a screen reader the row is one stop (its author and time, then its texts), and so it is to a
 * keyboard, whose Enter and menu key open the menu ([messageKeys]); links, the author, pictures,
 * files, a quote that leads somewhere, "Show more", reactions, the thread's line and a failed row's buttons
 * are stops of their own. A collapsed row has only its line.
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
    /** A jump went to this row: a screen reader reads it once. */
    reached: Boolean = false,
    /** The room lets the user react (`RoomHeader.can_react`). */
    canReact: Boolean = false,
    /** Reactions of this row whose call has not answered. */
    busy: Set<BusyReaction> = emptySet(),
    /** Opens the passphrase sheet: set while the account asks for it (a locked message's tap). */
    onUnlock: (() -> Unit)? = null,
    /** What is true of messages that are not shown here ([EncryptionRules.hiddenWords]). */
    hiddenWords: HiddenWords,
    /** The user showed this row, collapsed by the facade (an ignored or blocked author). */
    shown: Boolean = false,
    /** A tap on the collapsed line: the row of this id is shown (kept with the timeline's memory). */
    onShow: (String) -> Unit = {},
    /** What a video call's card needs from the screen; null: no card is drawn. */
    calls: CallContext? = null,
    /** Goes on to the composer's field; false: it did not take the focus. */
    toField: () -> Boolean = { false },
    /** A screen reader is to go to this row and read it; [onCalled]: it was sent. */
    called: Boolean = false,
    onCalled: () -> Unit = {},
) {
    val row = item.row
    val model = item.model
    val actions = session.actions
    // Per row and per epoch: a new timeline forgets what was revealed.
    var revealed by remember(epoch, row.id) { mutableStateOf(false) }
    val resolver = LocalTexts.current
    // An ignored or blocked author's message: one line in place of all of it until it is shown.
    val collapsed = CollapseRules.collapsed(row, shown)
    val parts = CollapseRules.parts(row, shown, item.grouped, inRoom = session.thread == null)
    val hasText = when (row.body) {
        // Nothing of a collapsed message is copied: it was not shown.
        is MessageBody.Rich -> collapsed == null && model.body.orEmpty().any { b -> b.runs.any { it.text.isNotEmpty() } }
        is MessageBody.System -> true
        is MessageBody.Encrypted, MessageBody.Removed -> false
    }
    val mayAct = MenuRules.mayAct(row)
    val pending = row.delivery == Delivery.Sending
    val menuLabel = tr(text(ReplyRules.MENU_LABEL))
    val openMenu = if (hasText || mayAct) ({ actions.openMenu(row, model, hasText) }) else null
    val longPress = if (openMenu == null) {
        Modifier
    } else {
        Modifier
            // Keyed also by what the menu reads beside the row (`hasText` changes when a collapsed row is shown).
            .pointerInput(row.id, row.revision, hasText) { detectTapGestures(onLongPress = { openMenu() }) }
            // TalkBack reaches the menu as the row's long-press action.
            .semantics {
                onLongClick(label = menuLabel) {
                    openMenu()
                    true
                }
            }
    }
    val openLink = rememberMessageLinks(core, serverId)
    // The row a message was shown at (a link, a quote, a search): a tint that fades.
    val markAlpha by animateFloatAsState(if (highlighted) 0.16f else 0f, animationSpec = tween(MARK_FADE_MS), label = "mark")
    val markColor = MaterialTheme.colorScheme.primary
    // A screen reader goes to the row a jump went to, once (not again after a rotation), and reads it;
    // where it cannot be sent there, the row is said.
    val say = rememberSay()
    val here = rememberReaderStop()
    val spoiler = str(R.string.mobile_room_spoiler)
    val spoken = { instead: String? ->
        SpokenRules.shownRow(
            authorName(row), instead, row.body, model.body, model.attachments, spoiler.takeUnless { revealed }, hiddenWords, formats.stamp, resolver::resolve,
        )
    }
    val instead = when (row.body) {
        is MessageBody.System -> null
        else -> collapsed?.let { resolver.resolve(CollapseRules.line(it)) }
    }
    LaunchedEffect(reached, row.id) {
        if (reached && session.takeAnnouncement(row.id) && !here.take()) say(spoken(instead))
    }
    LaunchedEffect(called) {
        if (!called) return@LaunchedEffect
        if (!here.takeSettled()) say(spoken(instead))
        onCalled()
    }
    // The keyboard's place when what had it goes (the collapsed line, "Retry"): the row itself.
    val input = LocalInputModeManager.current
    val rowFocus = remember { FocusRequester() }
    val toRow = { if (input.inputMode == InputMode.Keyboard && openMenu != null && collapsed == null) rowFocus.requestFocus() }
    var showing by remember(row.id) { mutableStateOf(false) }
    val show = {
        onShow(row.id)
        showing = true
    }
    // What the spoiler hid is said, and the keyboard goes on from the button, which is gone, to the row.
    // Not where the stop stays: a screen reader follows the keyboard's focus, and would cut the text off.
    val reveal = { text: String, stays: Boolean ->
        revealed = true
        say(text)
        if (!stays) toRow()
    }
    // "Show more" was tapped: the longer text comes with the session's next view.
    val bodyEnd = remember(row.id) { CutPlace() }
    val attachmentsEnd = remember(row.id) { CutPlace() }
    var opening by remember(row.id) { mutableStateOf<CutPlace?>(null) }
    val more = { at: CutPlace ->
        session.showMore(row.id)
        opening = at
    }
    val linesBack = with(LocalDensity.current) { 48.dp.toPx() }
    LaunchedEffect(showing, opening, collapsed == null, model.opened) {
        if (showing && collapsed == null || opening != null && model.opened) {
            toRow()
            // The line or the button gave way to the message: the reader goes on to it.
            if (!here.take()) {
                say(spoken(null))
                opening?.show(linesBack)
            }
            // Last: this effect starts again with it.
            showing = false
            opening = null
        }
    }
    val keys = if (openMenu != null) Modifier.messageKeys(rowFocus, openMenu) else Modifier
    Box(modifier = Modifier.fillMaxWidth().drawBehind { if (markAlpha > 0f) drawRect(markColor.copy(alpha = markAlpha)) }) {
        val body = row.body
        if (body is MessageBody.System) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                SystemLine(resolver.resolve(body.text), formats.time(row.tsMs), longPress.semantics(mergeDescendants = true) {}.readerStop(here).then(keys))
                row.discussion?.let { DiscussionStubLine(it, DiscussionRules.named(row.body) ?: resolver.resolve(text("teams.discussion")), formats) { core.openFrom(session.key, it.rid, resolver.resolve(text("teams.discussion"))) } }
                val call = row.call
                if (call != null && calls != null) {
                    // Who started it and when: what tells one call's button from another's.
                    val which = SpokenRules.rowLabel(authorName(row), formats.time(row.tsMs), grouped = true, nameStop = false)
                    CallCardView(serverId, call, calls, which, openMenu, menuLabel, toRow, core.clock, Modifier.menuKey(openMenu))
                }
            }
        } else {
            val label = SpokenRules.rowLabel(authorName(row), formats.time(row.tsMs), item.grouped, nameStop = CardRules.ofAuthor(row.author) != null)
            // A collapsed row's line is a stop of its own, with the menu on it.
            val stop = if (collapsed == null) {
                Modifier.semantics(mergeDescendants = true) {
                    label?.let { contentDescription = it }
                    // Its stops from top to bottom: two reactions before the thread's line under them.
                    isTraversalGroup = true
                }.readerStop(here).then(keys)
            } else {
                Modifier
            }
            Row(
                modifier = longPress
                    .then(stop)
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 12.dp, top = if (item.grouped) 2.dp else 10.dp, bottom = 2.dp),
            ) {
                if (item.grouped) {
                    Spacer(Modifier.width(AUTHOR_BOX))
                } else {
                    // The name beside it does the same and has words.
                    Box(
                        Modifier
                            .clearAndSetSemantics {}
                            .focusProperties { canFocus = false }
                            .authorTap(core, serverId, session, row, openMenu, menuLabel)
                            .size(AUTHOR_BOX)
                            .alpha(if (pending) PENDING_ALPHA else 1f),
                    ) {
                        Avatar(serverId, row.author.avatarUrl, authorName(row), KindIcon.DIRECT, AVATAR, core.clock)
                    }
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    // A room's reply also sent to it: a tap opens its thread there.
                    if (RowPart.IN_THREAD in parts) row.inThread?.let {
                        InThreadLine(it) {
                            val open = ThreadRules.opening(row)
                            session.openThread(open.id, open.tmid, ThreadFocus.Row(row.id))
                        }
                    }
                    if (RowPart.HEADER in parts) Header(row, formats, Modifier.authorTap(core, serverId, session, row, openMenu, menuLabel))
                    if (collapsed != null) {
                        // Nothing of the message is drawn, read out or loaded: no text, picture, reaction or thread bar.
                        CollapsedLine(collapsed, show, openMenu, menuLabel, Modifier.readerStop(here))
                        if (RowPart.FAILED in parts) Failed(session, row, toRow, toField)
                        return@Column
                    }
                    // A mention opens its room over this one: Back returns here.
                    // A person's mention opens their card; a room's opens the room over this one (Back returns here).
                    // A grouped row has no header: its lock sits at the end of its text, never on a line of its own.
                    val groupedLock = EncryptionRules.lock(row).takeIf { item.grouped }
                    Row(verticalAlignment = Alignment.Top, modifier = Modifier.cutPlace(bodyEnd, isCut = model.more == MorePlace.BODY)) {
                        Box(Modifier.weight(1f, fill = false)) {
                            Body(row, model.body, revealed, reveal, formats, openLink, onUnlock, hiddenWords) { target, label ->
                                core.tapMention(session.key, target, label)
                            }
                        }
                        if (groupedLock != null) {
                            Spacer(Modifier.width(4.dp))
                            LockMark(groupedLock, Modifier.padding(top = 4.dp))
                        }
                    }
                    if (model.more == MorePlace.BODY) ShowMore { more(bodyEnd) }
                    MessageModels.cutNote(row, model, MorePlace.BODY)?.let { Note(tr(it)) }
                    // Decrypted, but the server's copy also carried unencrypted content.
                    EncryptionRules.note(row)?.let { PlaintextNote(tr(it)) }
                    if (item.grouped && (row.edited || pending)) Marks(row, lock = false)
                    if (model.attachments.isNotEmpty()) {
                        Attachments(
                            model.attachments,
                            AttachmentContext(
                                serverId,
                                formats,
                                revealed,
                                reveal,
                                openLink,
                                { id -> core.showQuote(session, row.id, id) },
                                core.clock,
                                onLongPress = openMenu,
                                longPressLabel = menuLabel.takeIf { openMenu != null },
                                media = remember(core, session, row.id) { MediaContext(core, MediaPlace(session.key, session.thread), row.id) },
                            ),
                            Modifier.cutPlace(attachmentsEnd, isCut = model.more == MorePlace.ATTACHMENTS),
                        )
                    }
                    if (model.more == MorePlace.ATTACHMENTS) ShowMore { more(attachmentsEnd) }
                    MessageModels.cutNote(row, model, MorePlace.ATTACHMENTS)?.let { Note(tr(it)) }
                    RowTexts.hidden(row).forEach { Note(tr(it)) }
                    if (RowPart.REACTIONS in parts) {
                        Reactions(serverId, row, canReact, busy, actions)
                    }
                    if (RowPart.THREAD in parts) {
                        ThreadLine(serverId, row.thread, row.threadUnsent, formats, core.clock) { session.openThread(row.id, row.id, ThreadFocus.None) }
                    }
                    row.discussion?.let { DiscussionStubLine(it, DiscussionRules.named(row.body) ?: resolver.resolve(text("teams.discussion")), formats) { core.openFrom(session.key, it.rid, resolver.resolve(text("teams.discussion"))) } }
                    if (RowPart.FAILED in parts) Failed(session, row, toRow, toField)
                }
            }
        }
    }
}

/**
 * The keyboard's stop at a message ([focus] asks for it): Enter and the menu key open its menu
 * ([MenuKeys]). Only in the keyboard's input mode: at a touch it would take the focus from the
 * composer.
 */
@Composable
private fun Modifier.messageKeys(focus: FocusRequester, openMenu: () -> Unit): Modifier {
    val input = LocalInputModeManager.current
    val source = remember { MutableInteractionSource() }
    val keys = remember { MenuKeys() }
    var own by remember { mutableStateOf(false) }
    return this
        .onKeyEvent { e ->
            val key = when (e.key) {
                Key.Enter, Key.NumPadEnter, Key.DirectionCenter -> MenuKey.OPEN
                Key.Menu -> MenuKey.MENU
                else -> return@onKeyEvent false
            }
            when (e.type) {
                KeyEventType.KeyDown -> keys.down(key, own)
                KeyEventType.KeyUp -> keys.up(key, own).also { if (it) openMenu() }
                else -> false
            }
        }
        .focusRequester(focus)
        .focusProperties { canFocus = input.inputMode == InputMode.Keyboard }
        .onFocusChanged {
            own = it.isFocused
            if (!it.hasFocus) keys.left()
        }
        .indication(source, LocalIndication.current)
        .focusable(interactionSource = source)
}

/** The menu key on what stands under a row's own stop (a call's card) opens the row's menu, as from inside any other row. */
@Composable
private fun Modifier.menuKey(openMenu: (() -> Unit)?): Modifier {
    if (openMenu == null) return this
    val keys = remember { MenuKeys() }
    return onFocusChanged { if (!it.hasFocus) keys.left() }.onKeyEvent { e ->
        when {
            e.key != Key.Menu -> false
            e.type == KeyEventType.KeyDown -> keys.down(MenuKey.MENU, own = false)
            e.type == KeyEventType.KeyUp -> keys.up(MenuKey.MENU, own = false).also { if (it) openMenu() }
            else -> false
        }
    }
}

/** A row being sent: its avatar only, so that its text keeps its contrast; the clock by the time says it. */
private const val PENDING_ALPHA = 0.55f

/**
 * A tap on a link of a message of [serverId]: a link to a message of the server shows it in the
 * app ([AppCore.tapLink]); any other opens in another app as [rememberLinkOpener] does.
 */
@Composable
fun rememberMessageLinks(core: AppCore, serverId: String): (String) -> Unit {
    val opener = rememberLinkOpener(core)
    return remember(core, serverId, opener) {
        val main = Handler(Looper.getMainLooper())
        val tap: (String) -> Unit = { url -> core.tapLink(serverId, url) { main.post { opener.open(url) } } }
        tap
    }
}

private const val MARK_FADE_MS = 600

/** Opens a link of the app's (a room's links, the privacy policy) in another app, or says there is none. */
@Composable
fun rememberLinkOpener(core: AppCore): LinkOpener = rememberLinksOut(remember(core) { { said: LocalizedText -> core.post(said) } })

/** The same, for a screen that says it itself ([tell]). */
@Composable
fun rememberLinksOut(tell: (LocalizedText) -> Unit): LinkOpener {
    val context = LocalContext.current
    return remember(context, tell) {
        LinkOpener(
            start = { url ->
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, url.toUri()))
                    true
                } catch (_: ActivityNotFoundException) {
                    false
                }
            },
            tell = tell,
        )
    }
}

/**
 * A tap on the author's avatar or name opens their card (by id, with the room); the long press
 * stays the message's menu ([openMenu]). Nothing for an author without an id.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Modifier.authorTap(core: AppCore, serverId: String, session: RoomSession, row: MessageRow, openMenu: (() -> Unit)?, menuLabel: String): Modifier {
    val who = CardRules.ofAuthor(row.author) ?: return this
    return this.combinedClickable(
        role = Role.Button,
        onClickLabel = str(R.string.room_panel_user_info),
        onLongClickLabel = menuLabel.takeIf { openMenu != null },
        onLongClick = openMenu,
        onClick = { core.openCard(serverId, who, session.key.rid) },
    )
}

/**
 * The line of a collapsed row (the desktop's "This message was ignored" or "Message from a blocked
 * user"), quiet, with its icon: a tap shows the message ("Show message" to TalkBack), a long press
 * opens its menu as on the rest of the row (where "Report" is).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CollapsedLine(why: Collapsed, onShow: () -> Unit, openMenu: (() -> Unit)?, menuLabel: String, modifier: Modifier = Modifier) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .heightIn(min = 48.dp)
            .combinedClickable(
                role = Role.Button,
                onClickLabel = tr(CollapseRules.action()),
                onLongClickLabel = menuLabel.takeIf { openMenu != null },
                onLongClick = openMenu,
                onClick = onShow,
            ),
    ) {
        Icon(AppIcons.Folded, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(4.dp))
        Text(
            tr(CollapseRules.line(why)),
            style = MaterialTheme.typography.bodySmall,
            fontStyle = FontStyle.Italic,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private fun authorName(row: MessageRow): String = row.author.name.ifBlank { row.author.username.orEmpty() }

/** The author's name (with [modifier]: its tap), the time and the marks. */
@Composable
private fun Header(row: MessageRow, formats: RoomFormats, modifier: Modifier = Modifier) {
    WrappingLine(gap = 8.dp) { givesWay ->
        Text(
            authorName(row),
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.Bold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = givesWay.then(modifier),
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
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
}

/** The row's lock ([lock]: not on a grouped row, whose lock sits with its text), "(edited)" and the pending clock. */
@Composable
private fun Marks(row: MessageRow, lock: Boolean = true) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        // As the facade marked it.
        EncryptionRules.lock(row)?.takeIf { lock }?.let {
            LockMark(it)
            Spacer(Modifier.width(4.dp))
        }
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
                modifier = Modifier.size(fontDp(MARK_SIZE)),
            )
        }
    }
}

/** A row's lock, said as "Encrypted message" or "Not encrypted". */
@Composable
private fun LockMark(lock: RowLock, modifier: Modifier = Modifier) {
    Icon(
        when (lock) {
            RowLock.CLOSED -> AppIcons.Locked
            RowLock.OPEN -> AppIcons.Unlocked
        },
        contentDescription = tr(EncryptionRules.lockLabel(lock)),
        tint = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = modifier.size(fontDp(MARK_SIZE)),
    )
}

/** The clock and the lock beside a time: they grow with it. */
private val MARK_SIZE = 12.sp

/** The desktop's note under a decrypted message that also carries unencrypted content. */
@Composable
private fun PlaintextNote(text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(AppIcons.Error, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(12.dp))
        Spacer(Modifier.width(4.dp))
        Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
}

/**
 * Where a text that was cut ended. The list keeps a row's lower edge in its place, so once the rest is
 * there the reader would stand at the end of all of it: [show] goes back to where it was cut.
 */
internal class CutPlace {
    val requester = BringIntoViewRequester()
    var height = 0

    /** [linesBack]: how much of what was read before is shown above. */
    suspend fun show(linesBack: Float) {
        // The longer text is laid out with the frame this comes from.
        withFrameNanos {}
        requester.bringIntoView(Rect(0f, (height - linesBack).coerceAtLeast(0f), 1f, height.toFloat()))
    }
}

/** The text [place] is about; its height counts while it [isCut]. */
internal fun Modifier.cutPlace(place: CutPlace, isCut: Boolean): Modifier =
    bringIntoViewRequester(place.requester).onSizeChanged { if (isCut) place.height = it.height }

/** The rest of a long message's text, as far as the app draws it. */
@Composable
private fun ShowMore(onClick: () -> Unit) {
    TextButton(onClick = onClick) { Text(str(R.string.room_render_show_more)) }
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
        Text(time, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Body(
    row: MessageRow,
    blocks: List<RichBlock>?,
    revealed: Boolean,
    onReveal: Reveal,
    formats: RoomFormats,
    open: (String) -> Unit,
    onUnlock: (() -> Unit)?,
    hiddenWords: HiddenWords,
    onMention: (AppTarget, String) -> Unit,
) {
    RowTexts.placeholder(row.body, hiddenWords)?.let {
        val body = row.body
        // A locked message opens the passphrase sheet while the account asks for it.
        val unlock = onUnlock?.takeIf { EncryptionRules.placeholderUnlocks(body) }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = if (unlock == null) {
                Modifier
            } else {
                Modifier.heightIn(min = 48.dp).clickable(role = Role.Button, onClickLabel = str(R.string.e2e_banner_enter_password_action), onClick = unlock)
            },
        ) {
            if (body is MessageBody.Encrypted) {
                Icon(
                    if (body.reason == EncryptedReason.LOCKED || body.reason == EncryptedReason.WAITING) AppIcons.Locked else AppIcons.Error,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(14.dp),
                )
                Spacer(Modifier.width(4.dp))
            }
            Text(
                tr(it),
                style = MaterialTheme.typography.bodyMedium,
                fontStyle = FontStyle.Italic,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = if (hiddenWords.oneLine) 1 else Int.MAX_VALUE,
                overflow = TextOverflow.Ellipsis,
            )
        }
        return
    }
    if (blocks == null) return
    RichBlocks(blocks, revealed, onReveal, formats.stamp, open, onMention)
}

/** Rich text blocks as drawn (a message's body, a caption, a quote's text). */
@Composable
internal fun RichBlocks(
    blocks: List<RichBlock>,
    revealed: Boolean,
    onReveal: Reveal,
    formatTime: (Long) -> String,
    open: (String) -> Unit,
    onMention: ((AppTarget, String) -> Unit)? = null,
) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        for (block in blocks) RichBlockLine(block, revealed, onReveal, formatTime, onLink = open, onMention = onMention)
    }
}

@Composable
private fun RichBlockLine(
    block: RichBlock,
    revealed: Boolean,
    onReveal: Reveal,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
    onMention: ((AppTarget, String) -> Unit)?,
) {
    if (block.quoteDepth == 0) {
        BlockContent(block, revealed, onReveal, formatTime, onLink, onMention)
        return
    }
    val quote = str(R.string.room_composer_format_quote)
    Barred(Modifier.fillMaxWidth(), count = block.quoteDepth.coerceAtMost(RichRules.MAX_INDENT), spoken = quote) {
        BlockContent(block, revealed, onReveal, formatTime, onLink, onMention)
    }
}

private val BAR_WIDTH = 3.dp
private val BAR_STEP = 11.dp

/**
 * [content] beside [count] bars, as the desktop sets a quote, a card and a link preview apart; read out as [spoken]
 * before what is beside them, once. The words are on a small node of their own over the first bar: a description on
 * what holds the text would be read in place of the text.
 */
@Composable
internal fun Barred(modifier: Modifier = Modifier, count: Int = 1, radius: Dp = 0.dp, spoken: String? = null, content: @Composable () -> Unit) {
    Box(modifier) {
        if (spoken != null) Spacer(Modifier.size(BAR_WIDTH, 8.dp).semantics { contentDescription = spoken })
        Box(Modifier.bars(MaterialTheme.colorScheme.outlineVariant, count, radius)) { content() }
    }
}

/**
 * [count] bars beside what this stands on, which moves in by them. They are painted at the height
 * it came out at: a height is never asked for beforehand or fixed, which Compose refuses for a
 * tall text (a constraint holds at most 18 bits of pixels).
 */
private fun Modifier.bars(color: Color, count: Int = 1, radius: Dp = 0.dp): Modifier = drawBehind {
    val bar = Size(BAR_WIDTH.toPx(), size.height)
    repeat(count) { i ->
        val start = (BAR_STEP * i).toPx()
        val x = if (layoutDirection == LayoutDirection.Ltr) start else size.width - start - bar.width
        drawRoundRect(color, Offset(x, 0f), bar, CornerRadius(radius.toPx()))
    }
}.padding(start = BAR_STEP * count)

/** A hidden spoiler is shown: its text as it is said, and whether what was tapped stays (a screen reader's stop). */
internal typealias Reveal = (said: String, stays: Boolean) -> Unit

@Composable
private fun BlockContent(
    block: RichBlock,
    revealed: Boolean,
    onReveal: Reveal,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
    onMention: ((AppTarget, String) -> Unit)?,
) {
    val styles = MaterialTheme.typography
    val show = { stays: Boolean -> onReveal(RichRules.spokenShown(block.runs, formatTime), stays) }
    val text = annotated(block.runs, revealed, { show(false) }, formatTime, onLink, onMention)
    // A hidden spoiler is read out as its label, never as its text; a double tap shows it.
    val spoilerLabel = str(R.string.mobile_room_spoiler)
    val hidden = !revealed && block.runs.any { it.spoiler }
    val said = if (hidden) RichRules.spokenHidden(block.runs, spoilerLabel, formatTime) else null
    // Shown by a screen reader's tap here: the stop stays under it, now with its text.
    var opened by remember { mutableStateOf(false) }
    val reveal = when {
        said != null -> Modifier.semantics(mergeDescendants = true) {}.clearAndSetSemantics {
            contentDescription = said
            role = Role.Button
            onClick {
                opened = true
                show(true)
                true
            }
        }
        opened -> Modifier.semantics(mergeDescendants = true) {}
        else -> Modifier
    }
    Box(modifier = reveal) {
        BlockKindContent(block, text, styles)
    }
}

@Composable
private fun BlockKindContent(block: RichBlock, text: AnnotatedString, styles: Typography) {
    when (val k = block.kind) {
        RichKind.Paragraph -> if (block.runs.isEmpty()) Spacer(Modifier.height(8.dp)) else LinkedText(text, style = styles.bodyMedium)
        is RichKind.Heading -> LinkedText(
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
                val scroll = rememberScrollState()
                // A screen reader reads the whole text here and sees no scrolling: its swipes would never leave what scrolls inside a row's stop.
                Box(Modifier.clearAndSetSemantics { this.text = text }.keyScroll(scroll, Orientation.Horizontal) { scroll.viewportSize }.horizontalScroll(scroll)) {
                    Text(text, style = styles.bodySmall.copy(fontFamily = FontFamily.Monospace), softWrap = false)
                }
            }
        }
        is RichKind.Item -> Row(modifier = Modifier.padding(start = (k.level.coerceAtMost(RichRules.MAX_INDENT) * 16).dp)) {
            Text(k.marker, style = styles.bodyMedium, modifier = Modifier.widthIn(min = 18.dp))
            Spacer(Modifier.width(4.dp))
            LinkedText(text, style = styles.bodyMedium)
        }
        is RichKind.Task -> Row {
            val mark = str(if (k.done) R.string.mobile_room_task_done else R.string.mobile_room_task_open)
            Text(if (k.done) "☑" else "☐", style = styles.bodyMedium, modifier = Modifier.clearAndSetSemantics { contentDescription = mark })
            Spacer(Modifier.width(6.dp))
            LinkedText(text, style = styles.bodyMedium)
        }
        RichKind.BigEmoji -> Text(text, style = TextStyle(fontSize = 34.sp))
        RichKind.Rule -> HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
    }
}

/**
 * The runs of a block as one styled text: links open through [onLink], mentions through
 * [onMention] (where given: a message's body), a hidden spoiler reveals.
 */
@Composable
private fun annotated(
    runs: List<RichRun>,
    revealed: Boolean,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
    onMention: ((AppTarget, String) -> Unit)?,
): AnnotatedString {
    val colors = MaterialTheme.colorScheme
    val spoilerLabel = str(R.string.mobile_room_spoiler)
    val reveal by rememberUpdatedState(onReveal)
    return remember(runs, revealed, colors, formatTime, onMention != null) {
        linkedRuns(runs, revealed, spoilerLabel, colors, { reveal() }, formatTime, onLink, onMention)
    }
}

/** [annotated] without the composition: what a test reads. */
internal fun linkedRuns(
    runs: List<RichRun>,
    revealed: Boolean,
    spoilerLabel: String,
    colors: ColorScheme,
    onReveal: () -> Unit,
    formatTime: (Long) -> String,
    onLink: (String) -> Unit,
    onMention: ((AppTarget, String) -> Unit)?,
): AnnotatedString = buildAnnotatedString {
    fun shown(run: RichRun) = run.timestampMs?.let(formatTime) ?: run.text
    var at = 0
    while (at < runs.size) {
        val run = runs[at]
        if (run.spoiler && !revealed) {
            // The styled parts of a hidden spoiler are one link.
            val clicked = focusedLink(runStyle(RichRun("", spoiler = true), hidden = true, colors), colors)
            withLink(LinkAnnotation.Clickable(spoilerLabel, clicked) { onReveal() }) {
                while (at < runs.size && runs[at].spoiler) {
                    withStyle(runStyle(runs[at], hidden = true, colors)) { append(shown(runs[at])) }
                    at++
                }
            }
            continue
        }
        val link = run.link
        val target = run.target?.takeIf { onMention != null }
        val style = runStyle(run, hidden = false, colors, taps = target != null)
        val clicked = focusedLink(style, colors)
        val shown = shown(run)
        when {
            link != null -> withLink(LinkAnnotation.Clickable(link, clicked) { onLink(link) }) { append(shown) }
            target != null -> withLink(LinkAnnotation.Clickable(shown, clicked) { onMention?.invoke(target, shown) }) { append(shown) }
            else -> withStyle(style) { append(shown) }
        }
        at++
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
    val working = str(R.string.mobile_details_busy)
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
                    .semantics(mergeDescendants = true) {
                        contentDescription = description
                        if (waiting) stateDescription = working
                    },
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    // The chip's sentence has the emoji and the count.
                    modifier = Modifier
                        .clearAndSetSemantics {}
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
    val size = fontDp(EMOJI_SIZE)
    val picture = imageUrl?.takeIf { it.isNotEmpty() }?.let { rememberPicture(serverId, it, size) }
    val state = picture?.value
    val bitmap = (state as? PictureState.Loaded)?.picture as? Picture.Bitmap
    val failed = state == PictureState.Failed || state is PictureState.Loaded && bitmap == null
    val glyph = ReactionRules.glyph(hasPicture = picture != null, loaded = bitmap != null, failed = failed)
    when {
        bitmap != null -> Image(
            bitmap.image,
            contentDescription = null,
            contentScale = ContentScale.Fit,
            modifier = Modifier.size(size),
        )
        glyph == ReactionGlyph.BLANK -> Spacer(Modifier.size(size))
        else -> Text(
            emoji,
            style = MaterialTheme.typography.bodySmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 160.dp),
        )
    }
}

private val EMOJI_SIZE = 18.sp

/**
 * A parent's thread summary: up to three participants' faces, "%{count} reply", "Last reply …"
 * and the unread mark, as the desktop's; the whole line (48 dp high) opens the thread. [unsent]:
 * the user's own reply that was not sent, in the place of "Last reply …", also where it would be
 * the first ([summary] null): "0 replies" says that the mark is not the message's own.
 */
@Composable
private fun ThreadLine(serverId: String, summary: ThreadSummary?, unsent: UnsentMark?, formats: RoomFormats, clock: () -> Long, onOpen: () -> Unit) {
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
        val faces = summary?.let(ThreadRules::faces).orEmpty()
        for (p in faces) {
            Avatar(serverId, p.avatarUrl, "", KindIcon.DIRECT, FACE, clock)
            Spacer(Modifier.width(2.dp))
        }
        if (faces.isNotEmpty()) Spacer(Modifier.width(4.dp))
        WrappingLine(gap = 8.dp, modifier = Modifier.weight(1f, fill = false)) { givesWay ->
            Text(
                tr(RowTexts.replies(summary?.replies ?: 0uL)),
                style = MaterialTheme.typography.labelLarge,
                color = primary,
                maxLines = 1,
            )
            unsent?.let { UnsentReply(it, givesWay) }
            summary?.lastReplyMs?.takeIf { unsent == null }?.let { ms ->
                Text(
                    tr(ThreadRules.lastReply(ThreadRules.lastReplyTime(ms, formats.today, formats.zone, formats.time, formats.stamp))),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = givesWay,
                )
            }
        }
        summary?.unread?.let { mark ->
            Spacer(Modifier.width(8.dp))
            ThreadMarkDot(mark)
        }
    }
}

/** "Not sent" (or "Waiting…") beside a thread's count of replies: the room list's mark, in words. */
@Composable
fun UnsentReply(unsent: UnsentMark, modifier: Modifier = Modifier) {
    val mark = RowRules.typedMark(unsent, draft = false) ?: return
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Icon(AppIcons.mark(mark), contentDescription = null, tint = quiet, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        // Two lines: beside three faces and a dot a narrow phone has no room for the words on one.
        Text(tr(RowRules.markText(mark)), style = MaterialTheme.typography.labelMedium, color = quiet, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** A thread's unread mark: filled, or a plain dot, in the colour of its kind; both have words. */
@Composable
fun ThreadMarkDot(mark: ThreadMark) {
    val label = tr(ThreadRules.markLabel(mark))
    val color = toneColors(RowRules.tone(mark.variant)).first
    val size = if (mark.filled) 12.dp else 8.dp
    Box(
        Modifier
            .size(size)
            .clip(CircleShape)
            .background(color)
            .semantics { contentDescription = label },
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
            maxLines = nameLines(),
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * "Message not sent", why, and "Retry" / "Discard" (the desktop's failed row); of a message that is
 * sent by itself what it waits for, and "Send now" / "Discard". Both take their own
 * button away: what they did is said, and the keyboard goes on to the row ([toRow]), after a
 * discard to the composer ([toField]), or to the next stop where there is none.
 */
@Composable
private fun Failed(session: RoomSession, row: MessageRow, toRow: () -> Unit, toField: () -> Boolean) {
    val say = rememberSay()
    val focus = LocalFocusManager.current
    val input = LocalInputModeManager.current
    val sending = str(R.string.mobile_room_sending)
    val discarded = str(R.string.mobile_room_discarded)
    val retrying by session.retrying.collectAsStateWithLifecycle()
    // Of the whole timeline only this: it changes whenever somebody types.
    val timeline = session.timeline.collectAsStateWithLifecycle()
    val send by remember(timeline) { derivedStateOf { timeline.value?.header?.send } }
    val encrypts by remember(timeline) { derivedStateOf { timeline.value?.header?.encryption?.sending == SendEncryption.ENCRYPTED } }
    val sealed by remember(timeline) { derivedStateOf { EncryptionRules.sealed(timeline.value?.header) } }
    val lines = RowTexts.failed(row.delivery, send, encrypts, row.maybeSent, row.lostWithApp)
    val waits = row.delivery is Delivery.Waiting
    Column {
        UnsentLines(lines, waits)
        // Under each other where the words are wide.
        FlowRow {
            val again = RowTexts.sendButton(row.delivery)
            if (again != null) TextButton(
                onClick = {
                    session.retrySend(row.id, sealed)
                    say(sending)
                    toRow()
                },
                enabled = row.id !in retrying && !EncryptionRules.held(send),
            ) {
                Text(tr(again))
            }
            TextButton(
                onClick = {
                    val inField = toField()
                    if (input.inputMode == InputMode.Keyboard && !inField) focus.moveFocus(FocusDirection.Next)
                    session.discard(row.id)
                    say(discarded)
                },
            ) { Text(str(R.string.room_timeline_discard)) }
        }
    }
}

/** [lines] of a row that was not sent, or [waits] and is sent by itself ([RowTexts.failed]). */
@Composable
internal fun UnsentLines(lines: List<LocalizedText>, waits: Boolean) {
    val color = if (waits) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(if (waits) AppIcons.Clock else AppIcons.Error, contentDescription = null, tint = color, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        Text(tr(lines[0]), style = MaterialTheme.typography.labelMedium, color = color)
    }
    lines.getOrNull(1)?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
}
