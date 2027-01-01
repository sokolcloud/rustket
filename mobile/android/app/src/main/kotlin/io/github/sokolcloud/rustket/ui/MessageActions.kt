package io.github.sokolcloud.rustket.ui

import android.content.ClipData
import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ClipboardRules
import io.github.sokolcloud.rustket.app.CopyRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.MenuItem
import io.github.sokolcloud.rustket.app.MenuRules
import io.github.sokolcloud.rustket.app.MenuState
import io.github.sokolcloud.rustket.app.OpenPick
import io.github.sokolcloud.rustket.app.OpenText
import io.github.sokolcloud.rustket.app.PickerEmoji
import io.github.sokolcloud.rustket.app.QuickReaction
import io.github.sokolcloud.rustket.app.QuickRules
import io.github.sokolcloud.rustket.app.ReportRules
import io.github.sokolcloud.rustket.app.QuoteDraft
import io.github.sokolcloud.rustket.app.ReplyRules
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.RowTexts
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.ThreadFocus
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.TimelineItem
import io.github.sokolcloud.rustket.app.TimelineView
import io.github.sokolcloud.rustket.app.WhoRules
import io.github.sokolcloud.rustket.app.WhoState
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ReactionUsers
import io.github.sokolcloud.rustket.ffi.Reactor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** The row of message [id] in [view] now; null when it is not there (deleted, another timeline). */
private fun rowIn(view: TimelineView, id: String): MessageRow? =
    view.indexOf(id)?.let { view.items.getOrNull(it) as? TimelineItem.Message }?.row

/**
 * Everything the room shows over its messages for acting on one: the menu, the picker, who
 * reacted, the delete question and the question before leaving a changed edit.
 */
@Composable
fun MessageActionsLayer(
    core: AppCore,
    serverId: String,
    session: RoomSession,
    view: TimelineView,
    me: String?,
    formats: RoomFormats,
    screen: Screen,
    onQuote: (QuoteDraft) -> Unit,
) {
    val actions = session.actions
    val menu by actions.menu.collectAsStateWithLifecycle()
    val picker by actions.picker.collectAsStateWithLifecycle()
    val who by actions.who.collectAsStateWithLifecycle()
    val delete by actions.delete.collectAsStateWithLifecycle()
    val leaving by actions.leaving.collectAsStateWithLifecycle()
    // The copies outlive the menu, which closes with the tap that starts them; leaving the room stops them.
    val copyScope = rememberCoroutineScope()
    // A reaction given in the menu or the picker, which close: said once it is on the message.
    var given by remember(session) { mutableStateOf<GivenReaction?>(null) }
    (menu as? MenuState.Open)?.let { MenuSheet(core, session, it, view, me, formats, onQuote, copyScope) { e -> given = e } }
    picker?.let { id -> PickerSheet(session, id, view) { e -> given = e } }
    val say = rememberSay()
    val resolver = LocalTexts.current
    val currentView by rememberUpdatedState(view)
    LaunchedEffect(given) {
        val g = given ?: return@LaunchedEffect
        val own = withTimeoutOrNull(REACTION_WAIT_MS) {
            snapshotFlow { rowIn(currentView, g.id)?.let { SpokenRules.ownReaction(g.emoji, it.reactions) } }.filterNotNull().first()
        }
        if (own != null) say(resolver.resolve(RowTexts.reaction(own.emoji, own.count, own.mine)))
        given = null
    }
    if (who != WhoState.Closed) WhoSheet(core, serverId, session, who)
    delete?.let { d ->
        AlertDialog(
            onDismissRequest = actions::dismissDelete,
            properties = DialogProperties(dismissOnClickOutside = !d.busy, dismissOnBackPress = !d.busy),
            title = { Text(str(if (d.fromEdit) R.string.room_composer_delete_title else R.string.room_timeline_delete_title)) },
            text = {
                DialogText {
                    Text(str(if (d.fromEdit) R.string.room_composer_delete_body else R.string.room_timeline_delete_body))
                    d.error?.let { ErrorLine(tr(it)) }
                }
            },
            confirmButton = {
                QuestionYes(d.id, onClick = actions::confirmDelete, enabled = !d.busy) {
                    if (d.busy) {
                        CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(
                        str(if (d.fromEdit) R.string.room_composer_delete_confirm else R.string.room_timeline_delete_confirm),
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = actions::dismissDelete, enabled = !d.busy) { Text(str(R.string.room_timeline_cancel)) }
            },
        )
    }
    if (leaving) {
        AlertDialog(
            onDismissRequest = { actions.answerLeave(false) },
            title = { Text(str(R.string.admin_unsaved_title)) },
            text = { DialogText { Text(str(R.string.mobile_composer_unsaved_edit)) } },
            confirmButton = {
                QuestionYes(screen, onClick = {
                    actions.answerLeave(true)
                    core.back(screen)
                }) { Text(str(R.string.account_revert), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = {
                TextButton(onClick = { actions.answerLeave(false) }) { Text(str(R.string.mobile_composer_keep_editing)) }
            },
        )
    }
}

/** [emoji] given to message [id]; a class, so that the same one given again counts anew. */
private class GivenReaction(val id: String, val emoji: String)

/** What is said of a reaction once the server took it; one that takes longer is not said. */
private const val REACTION_WAIT_MS = 15_000L

/**
 * The menu of a message, as Rocket.Chat's mobile app shows it: a sheet headed by the quick
 * reactions, then what the facade lists (with "Copy text" and "Select text…"), in the desktop's order and groups.
 * Empty, with a progress mark, until the facade answered.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MenuSheet(
    core: AppCore,
    session: RoomSession,
    menu: MenuState.Open,
    view: TimelineView,
    me: String?,
    formats: RoomFormats,
    onQuote: (QuoteDraft) -> Unit,
    copyScope: CoroutineScope,
    onGiven: (GivenReaction) -> Unit,
) {
    val actions = session.actions
    val clipboard = LocalClipboard.current
    val resolver = LocalTexts.current
    // The row as it is now (its reactions change while the menu is open); the one it opened for when gone.
    val row = rowIn(view, menu.id) ?: menu.row
    // The sheet is named by its message.
    val label = tr(text(ReplyRules.MENU_LABEL))
    val title = SpokenRules.menuTitle(label, row.author.name.ifBlank { row.author.username.orEmpty() })
    AppSheet(onDismissRequest = actions::dismissMenu, modifier = Modifier.sheetTitle(title), sheetState = rememberSheetState(skipPartiallyExpanded = rememberWholeSheet())) {
        Column(modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).sheetSides().padding(bottom = 8.dp)) {
            val entries = menu.entries
            if (entries == null) {
                Box(Modifier.fillMaxWidth().heightIn(min = 96.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(28.dp).semantics { contentDescription = resolver.resolve(text("room_timeline.loading")) },
                    )
                }
                return@Column
            }
            if (menu.quick) {
                QuickRow(QuickRules.row(QuickRules.DEFAULT, row.reactions), onPick = {
                    if (it.givenKey == null) onGiven(GivenReaction(menu.id, it.emoji))
                    actions.chooseQuick(it.emoji, row.reactions)
                }, onMore = actions::openPicker)
                HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            }
            var group = entries.firstOrNull()?.group
            for (item in entries) {
                if (item.group != group) {
                    HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                    group = item.group
                }
                MenuLine(item) {
                    val open = actions.choose(item) ?: return@MenuLine
                    when (item) {
                        MenuItem.QUOTE -> onQuote(ReplyRules.draft(open.row, open.model))
                        MenuItem.REPLY_THREAD -> ThreadRules.opening(open.row).let { session.openThread(it.id, it.tmid, ThreadFocus.Composer) }
                        MenuItem.COPY_TEXT -> copyScope.launch {
                            val copied = CopyRules.text(open.row.body, me, formats.stamp, resolver::resolve)
                            if (copied.isEmpty()) return@launch
                            // A decrypted row's text is marked sensitive, as the passphrase's copy.
                            val refused = ClipboardRules.refused {
                                clipboard.setClipEntry(ClipEntry(clipOf("message", copied, EncryptionRules.copyExtras(open.row))))
                            }
                            (refused ?: ClipboardRules.confirmation(Build.VERSION.SDK_INT, link = false, cut = ClipboardRules.cut(open.row.body)))
                                ?.let(core::post)
                        }
                        MenuItem.SELECT_TEXT -> copyScope.launch {
                            val shown = CopyRules.text(open.row.body, me, formats.stamp, resolver::resolve)
                            withContext(Dispatchers.Default) { OpenText.of(session.key, session.thread, open.row, shown) }?.let(core::openText)
                        }
                        MenuItem.COPY_LINK -> copyScope.launch {
                            val link = actions.link(open.id) ?: return@launch
                            clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("link", link)))
                            ClipboardRules.confirmation(Build.VERSION.SDK_INT, link = true)?.let(core::post)
                        }
                        // The report sheet, for the message or its author, on the handle of this timeline.
                        MenuItem.REPORT, MenuItem.REPORT_USER ->
                            ReportRules.ofMenu(item, session.key, session.thread, open.row)?.let { core.openReport(session.key.serverId, it) }
                        MenuItem.FORWARD -> copyScope.launch {
                            if (actions.chooseForward(open.id)) core.openPick(OpenPick.forward(session.key, session.thread, ReplyRules.draft(open.row, open.model)))
                        }
                        MenuItem.START_DISCUSSION -> core.startDiscussion(session.key, open.id)
                        MenuItem.REACTIONS, MenuItem.EDIT, MenuItem.DELETE, MenuItem.FOLLOW, MenuItem.UNFOLLOW,
                        MenuItem.PIN, MenuItem.UNPIN, MenuItem.STAR, MenuItem.UNSTAR, MenuItem.MARK_UNREAD,
                        -> Unit
                    }
                }
            }
        }
    }
}

private fun MenuItem.icon(): ImageVector = when (this) {
    MenuItem.REPLY_THREAD -> AppIcons.Thread
    MenuItem.QUOTE -> AppIcons.Quote
    MenuItem.REACTIONS -> AppIcons.Reactors
    MenuItem.COPY_TEXT -> AppIcons.Copy
    MenuItem.SELECT_TEXT -> AppIcons.SelectText
    MenuItem.COPY_LINK -> AppIcons.Link
    MenuItem.FORWARD -> AppIcons.Forward
    MenuItem.EDIT -> AppIcons.Edit
    MenuItem.PIN -> AppIcons.Pin
    MenuItem.UNPIN -> AppIcons.PinOff
    MenuItem.STAR -> AppIcons.Starred
    MenuItem.UNSTAR -> AppIcons.StarOff
    MenuItem.MARK_UNREAD -> AppIcons.MarkUnread
    MenuItem.START_DISCUSSION -> AppIcons.kind(KindIcon.DISCUSSION)
    MenuItem.DELETE -> AppIcons.Delete
    MenuItem.FOLLOW -> AppIcons.Bell
    MenuItem.UNFOLLOW -> AppIcons.BellSilent
    MenuItem.REPORT, MenuItem.REPORT_USER -> AppIcons.Flag
}

@Composable
private fun MenuLine(item: MenuItem, onClick: () -> Unit) {
    val color = if (item == MenuItem.DELETE) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 24.dp, vertical = 8.dp),
    ) {
        Icon(item.icon(), contentDescription = null, tint = color, modifier = Modifier.size(22.dp))
        Spacer(Modifier.width(20.dp))
        Text(tr(text(item.key)), style = MaterialTheme.typography.bodyLarge, color = color)
    }
}

/** The quick reactions and "more": a given one is marked, and its tap removes it. */
@Composable
private fun QuickRow(quick: List<QuickReaction>, onPick: (QuickReaction) -> Unit, onMore: () -> Unit) {
    Row(
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
    ) {
        for (q in quick) EmojiButton(q.emoji, given = q.givenKey != null) { onPick(q) }
        val more = str(R.string.room_timeline_act_react)
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(48.dp)
                .clickable(role = Role.Button, onClickLabel = more, onClick = onMore)
                .semantics { contentDescription = more },
        ) {
            Icon(AppIcons.AddReaction, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(26.dp))
        }
    }
}

/** One emoji to react with (48 dp), marked when the user gave it already. */
@Composable
private fun EmojiButton(emoji: String, given: Boolean, onClick: () -> Unit) {
    val label = tr(text(if (given) "mobile.room.quick_reaction_given" else "mobile.room.quick_reaction", "emoji" to emoji))
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(48.dp)
            .background(if (given) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface, CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
    ) {
        // Fixed in dp: the emoji fills its button at any font size.
        Text(emoji, fontSize = with(LocalDensity.current) { 26.dp.toSp() }, maxLines = 1)
    }
}

/** The small picker: common emoji in groups (no search: that comes with the full picker). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PickerSheet(session: RoomSession, id: String, view: TimelineView, onGiven: (GivenReaction) -> Unit) {
    val actions = session.actions
    val reactions = rowIn(view, id)?.reactions.orEmpty()
    AppSheet(onDismissRequest = actions::dismissPicker, modifier = Modifier.sheetTitle(str(R.string.room_timeline_act_react)), sheetState = rememberSheetState(skipPartiallyExpanded = rememberWholeSheet())) {
        Text(
            str(R.string.room_timeline_act_react),
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.sheetSides().padding(horizontal = 24.dp, vertical = 8.dp).semantics { heading() },
        )
        LazyVerticalGrid(
            columns = GridCells.Adaptive(48.dp),
            modifier = Modifier.fillMaxWidth().sheetSides().padding(horizontal = 12.dp),
        ) {
            for (group in PickerEmoji.GROUPS) {
                item(key = group.titleKey, span = { GridItemSpan(maxLineSpan) }) {
                    Text(
                        tr(text(group.titleKey)),
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(start = 4.dp, top = 12.dp, bottom = 4.dp).semantics { heading() },
                    )
                }
                items(group.emoji, key = { "${group.titleKey}/$it" }) { e ->
                    val given = QuickRules.row(listOf(e), reactions).first().givenKey != null
                    EmojiButton(e, given) {
                        if (!given) onGiven(GivenReaction(id, e))
                        actions.pick(id, e, reactions)
                    }
                }
            }
        }
    }
}

/** Who reacted: a copy taken when the sheet opened (it does not follow the message). Read-only. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WhoSheet(core: AppCore, serverId: String, session: RoomSession, state: WhoState) {
    AppSheet(onDismissRequest = session.actions::dismissWho, modifier = Modifier.sheetTitle(str(R.string.room_timeline_reactions_title)), sheetState = rememberSheetState(skipPartiallyExpanded = true)) {
        Text(
            str(R.string.room_timeline_reactions_title),
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.sheetSides().padding(horizontal = 24.dp, vertical = 8.dp).semantics { heading() },
        )
        val modifier = Modifier.fillMaxWidth().sheetSides().padding(horizontal = 24.dp, vertical = 16.dp)
        when (state) {
            WhoState.Closed -> Unit
            is WhoState.Loading -> Box(modifier, contentAlignment = Alignment.Center) { LoadingRing(size = 28.dp) }
            is WhoState.Failed -> Box(modifier) { ErrorLine(tr(state.why)) }
            is WhoState.Ready -> {
                val who = state.who
                if (who.reactions.isEmpty() && who.moreReactions == 0u) {
                    Text(str(R.string.room_timeline_reactions_empty), style = MaterialTheme.typography.bodyMedium, modifier = modifier)
                } else {
                    LazyColumn(modifier = Modifier.fillMaxWidth().sheetSides().padding(bottom = 16.dp)) {
                        for ((index, r) in who.reactions.withIndex()) {
                            item(key = WhoRules.headKey(index)) { ReactionHead(serverId, r) }
                            itemsIndexed(r.users, key = { i, _ -> WhoRules.userKey(index, i) }) { _, u -> ReactorLine(core, serverId, u) }
                            if (r.moreUsers > 0u) item(key = WhoRules.moreUsersKey(index)) { MoreLine(r.moreUsers) }
                        }
                        if (who.moreReactions > 0u) item(key = WhoRules.MORE_KEY) { MoreLine(who.moreReactions) }
                    }
                }
            }
        }
    }
}

@Composable
private fun ReactionHead(serverId: String, r: ReactionUsers) {
    val description = tr(RowTexts.reaction(r.emoji, r.count, r.mine))
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 24.dp, end = 24.dp, top = 12.dp, bottom = 4.dp)
            .semantics(mergeDescendants = true) {}
            .clearAndSetSemantics {
                contentDescription = description
                heading()
            },
    ) {
        EmojiGlyph(serverId, r.emoji, r.imageUrl)
        Spacer(Modifier.width(8.dp))
        Text(r.count.toString(), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold)
    }
}

@Composable
private fun ReactorLine(core: AppCore, serverId: String, u: Reactor) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        // The picture, the name and the user name are one stop.
        modifier = Modifier.semantics(mergeDescendants = true) {}.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 24.dp, vertical = 4.dp),
    ) {
        Avatar(serverId, u.avatarUrl, u.name, KindIcon.DIRECT, 32.dp, core.clock)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(u.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (u.username != u.name) {
                Text(
                    "@${u.username}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun MoreLine(count: UInt) {
    RowTexts.moreReactions(count)?.let {
        Text(
            tr(it),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
        )
    }
}
