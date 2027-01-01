package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AddPeopleModel
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.AttachmentRules
import io.github.sokolcloud.rustket.app.CallRules
import io.github.sokolcloud.rustket.app.DetailsEntry
import io.github.sokolcloud.rustket.app.DetailsRules
import io.github.sokolcloud.rustket.app.DiscussionForm
import io.github.sokolcloud.rustket.app.DiscussionRules
import io.github.sokolcloud.rustket.app.DiscussionsModel
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.FileAction
import io.github.sokolcloud.rustket.app.FileRef
import io.github.sokolcloud.rustket.app.FileTap
import io.github.sokolcloud.rustket.app.FilesRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.MediaKind
import io.github.sokolcloud.rustket.app.MediaPlace
import io.github.sokolcloud.rustket.app.MembersModel
import io.github.sokolcloud.rustket.app.MembersRules
import io.github.sokolcloud.rustket.app.MessageSearch
import io.github.sokolcloud.rustket.app.MessageSearchRules
import io.github.sokolcloud.rustket.app.NotifyRules
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.PictureRows
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.PanelKey
import io.github.sokolcloud.rustket.app.PanelKind
import io.github.sokolcloud.rustket.app.RoomAction
import io.github.sokolcloud.rustket.app.RoomDetailsModel
import io.github.sokolcloud.rustket.app.RoomFilesModel
import io.github.sokolcloud.rustket.app.RoomSettingsForm
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.Shown
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.TeamChannelsModel
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.app.ThreadListRules
import io.github.sokolcloud.rustket.app.ThreadQuery
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.Track
import io.github.sokolcloud.rustket.ffi.FileKind
import io.github.sokolcloud.rustket.ffi.FileRow
import io.github.sokolcloud.rustket.ffi.FileShape
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.app.FileKind as CardKind

/**
 * The top bar of a screen over a room's details: Back, the screen's title (the files' and the
 * lists' with the room's name under it).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PanelBar(core: AppCore, screen: Screen.Panel) {
    val details = (core.panels.collectAsStateWithLifecycle().value[PanelKey(screen.room, PanelKind.DETAILS)] as? RoomDetailsModel)
        ?.state?.collectAsStateWithLifecycle()?.value?.details
    TopAppBar(
        navigationIcon = { BackButton { core.backFrom(screen) } },
        title = {
            Column {
                val members = if (screen.kind == PanelKind.MEMBERS) {
                    @Suppress("UNCHECKED_CAST")
                    (core.panels.collectAsStateWithLifecycle().value[PanelKey(screen.room, PanelKind.MEMBERS)] as? MembersModel)
                        ?.state?.collectAsStateWithLifecycle()?.value?.total
                } else {
                    null
                }
                Text(
                    (if (screen.kind == PanelKind.MEMBERS) MembersRules.title(members) else DetailsRules.listTitle(screen.kind))?.let { tr(it) }.orEmpty(),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (screen.kind != PanelKind.DETAILS && details != null) {
                    Text(
                        details.name,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
    )
}

/** The screen over a room's details on screen: the details, a message list, the files, the members. */
@Composable
fun PanelScreen(core: AppCore, entry: AccountEntry, screen: Screen.Panel, padding: PaddingValues) {
    val models by core.panels.collectAsStateWithLifecycle()
    val model = models[PanelKey(screen.room, screen.kind, screen.about)]
    val open = { rid: String, name: String -> core.openFrom(screen.room, rid, name) }
    when (screen.kind) {
        PanelKind.DETAILS -> (model as? RoomDetailsModel)?.let { DetailsScreen(core, entry, screen, it, padding) }
        PanelKind.PINNED, PanelKind.STARRED, PanelKind.MENTIONS -> (model as? MessageSearch)?.let { m ->
            HitsList(core, entry, m, DetailsRules.empty(screen.kind), padding) { hit -> core.openListHit(screen.room, hit) }
        }
        PanelKind.FILES -> @Suppress("UNCHECKED_CAST") (model as? RoomFilesModel)?.let { FilesScreen(core, entry, screen, it, padding) }
        PanelKind.MEMBERS -> MembersScreen(core, entry, screen, padding)
        PanelKind.ADD_PEOPLE -> (model as? AddPeopleModel)?.let { AddPeopleScreen(core, entry, it, padding) }
        PanelKind.EDIT -> (model as? RoomSettingsForm)?.let { SettingsScreen(core, screen, it, padding) }
        PanelKind.DISCUSSIONS -> @Suppress("UNCHECKED_CAST") (model as? DiscussionsModel)?.let { m ->
            val details = (models[PanelKey(screen.room, PanelKind.DETAILS)] as? RoomDetailsModel)?.state?.collectAsStateWithLifecycle()?.value?.details
            val start = { core.openPanel(screen.room, PanelKind.START_DISCUSSION) }.takeIf { details?.startDiscussion == true }
            DiscussionsScreen(m, start, open, padding)
        }
        PanelKind.CHANNELS -> @Suppress("UNCHECKED_CAST") (model as? TeamChannelsModel)?.let { m ->
            TeamChannelsScreen(m, open, padding) { row -> Avatar(entry.serverId, row.avatarUrl, row.name, RowRules.kind(DiscussionRules.kind(row)), 40.dp, core.clock) }
        }
        PanelKind.START_DISCUSSION -> (model as? DiscussionForm)?.let { StartDiscussionScreen(core, screen, it, padding) }
        // Part of the details, whose model it shares.
        PanelKind.NOTIFICATIONS -> (models[PanelKey(screen.room, PanelKind.DETAILS)] as? RoomDetailsModel)?.let { NotifyScreen(entry, it, padding) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DetailsScreen(core: AppCore, entry: AccountEntry, screen: Screen.Panel, model: RoomDetailsModel, padding: PaddingValues) {
    val state by model.state.collectAsStateWithLifecycle()
    val session by core.session.collectAsStateWithLifecycle()
    val header = session?.takeIf { it.key == screen.room }?.timeline?.collectAsStateWithLifecycle()?.value?.header
    val d = state.details
    var asking by rememberSaveable { mutableStateOf<RoomAction?>(null) }
    // The room's encryption actions, by the header's flags (the timeline's, kept up to date).
    val encryption = DetailsRules.encryptionActions(header?.encryption)
    // The place is kept by the model: Back from an entry returns to it as it was.
    val listState = remember(model) { LazyListState(model.position.first, model.position.second) }
    DisposableEffect(model, listState) { onDispose { model.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset } }
    val actions = if (d == null) emptyList() else DetailsRules.actions(d, admin = true) + encryption
    // An action that is no longer offered once it is done takes its row away: the keyboard goes on at the first of the others.
    val others = remember { FocusRequester() }
    val rowGoes = Modifier.focusGoesOn(actions.map(DetailsRules::rowKey)) {
        val first = actions.firstOrNull()?.let(DetailsRules::rowKey)
        if (listState.layoutInfo.visibleItemsInfo.any { it.key == first }) others.requestFocus()
    }
    BoundedRows(Widths.List, Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) { side ->
    LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize().then(rowGoes)) {
        if (d == null) {
            item {
                val e = state.error
                Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth().padding(24.dp)) {
                    if (e == null) {
                        LoadingRing()
                    } else {
                        ErrorLine(tr(e))
                        TextButton(onClick = model::reload) { Text(str(R.string.login_retry)) }
                    }
                }
            }
            return@LazyColumn
        }
        item { DetailsHead(core, entry.serverId, d) }
        val partner = DetailsRules.partner(d)
        if (partner != null) {
            item { PartnerCard(core, entry, screen.room, partner) }
        } else {
            val texts = listOfNotNull(
                d.topic?.let { R.string.room_panel_topic to it },
                d.announcement?.let { R.string.room_panel_announcement to it },
                d.description?.let { R.string.room_panel_description to it },
            )
            for ((heading, body) in texts) item(key = heading) { RoomText(core, entry.serverId, str(heading), body) }
        }
        item { HorizontalDivider(Modifier.padding(vertical = 8.dp)) }
        // The room a discussion belongs to: a tap leads there.
        d.parent?.let { p ->
            item(key = "parent") {
                val label = str(R.string.mobile_details_parent)
                EntryRow(AppIcons.kind(KindIcon.DISCUSSION), label, below = p.name ?: DiscussionRules.parent(p.name)?.let { tr(it) }) { core.openFrom(screen.room, p.rid, p.name ?: label) }
            }
        }
        val threads = ThreadListRules.button(header) != null
        val call = header?.let { CallRules.entry(it.videoCall, it.send) }
        for (e in DetailsRules.entries(d, threads, search = true, call = header?.videoCall)) {
            item(key = e) {
                val off = call?.takeIf { e == DetailsEntry.CALL && !it.enabled }
                val set = state.notifications?.takeIf { e == DetailsEntry.NOTIFICATIONS }?.let(NotifyRules::word)
                EntryRow(entryIcon(e), entryLabel(e), enabled = off == null, below = off?.reason?.let { tr(it) } ?: set?.let { tr(it) }) {
                    val kind = DetailsRules.panel(e)
                    when {
                        kind != null -> core.openPanel(screen.room, kind)
                        e == DetailsEntry.CALL -> core.openCall(screen.room)
                        e == DetailsEntry.THREADS -> core.openThreadList(screen.room, ThreadListRules.button(header)?.let(ThreadListRules::startQuery) ?: ThreadQuery())
                        e == DetailsEntry.SEARCH -> core.openMessageSearch(screen.room)
                    }
                }
            }
        }
        val edit = DetailsRules.edit(d)
        if (actions.isNotEmpty() || edit) item { HorizontalDivider(Modifier.padding(vertical = 8.dp)) }
        // The room's settings form, where the facade offers it.
        if (edit) item(key = "edit") { EntryRow(AppIcons.Edit, str(R.string.room_panel_edit)) { core.openPanel(screen.room, PanelKind.EDIT) } }
        for (a in actions) {
            item(key = DetailsRules.rowKey(a)) { ActionRow(a, d, state.busy, if (a == actions.first()) Modifier.focusRequester(others) else Modifier) { if (DetailsRules.confirms(a)) asking = a else model.run(a) } }
        }
    }
    }
    // A question restored after a process death waits for the details: it names the room. It is
    // asked only while its action is offered (an encryption flag may have turned meanwhile).
    if (d != null) {
        asking?.takeIf { it in actions }?.let { a ->
            ConfirmAction(
                a,
                d.name,
                hint = DetailsRules.resetHint(a, header?.encryption),
                onHint = { asking = RoomAction.RESET_ROOM_KEY },
                onConfirm = { asking = null; model.run(a) },
                onDismiss = { asking = null },
            )
        }
    }
}

/** The avatar and the name large, the kind with its marks, the member count. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DetailsHead(core: AppCore, serverId: String, d: RoomDetails) {
    val kind = RowRules.kind(d.kind)
    Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth().padding(16.dp)) {
        Avatar(serverId, d.avatarUrl, d.name, kind, 72.dp, core.clock)
        Spacer(Modifier.size(12.dp))
        Selectable {
            Text(d.name, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center, modifier = Modifier.semantics { heading() })
        }
        Spacer(Modifier.size(8.dp))
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            for (label in listOf(DetailsRules.kind(d.kind)) + DetailsRules.marks(d)) Mark(tr(label))
        }
        DetailsRules.members(d)?.let {
            Spacer(Modifier.size(8.dp))
            Text(tr(it), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** A small labelled chip that is read, not tapped. */
@Composable
private fun Mark(label: String) {
    Surface(shape = RoundedCornerShape(8.dp), color = MaterialTheme.colorScheme.secondaryContainer) {
        Text(label, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp))
    }
}

/** A room's text under its heading: selectable, with its line breaks, its addresses tappable through the app's link handling. */
@Composable
private fun RoomText(core: AppCore, serverId: String, heading: String, body: String) {
    val tap = rememberMessageLinks(core, serverId)
    val linkStyle = focusedLink(SpanStyle(color = MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline), MaterialTheme.colorScheme)
    val text = remember(body, linkStyle) {
        buildAnnotatedString {
            var at = 0
            for ((range, url) in DetailsRules.links(body)) {
                append(body.substring(at, range.first))
                withLink(LinkAnnotation.Clickable(url, linkStyle) { tap(url) }) { append(body.substring(range.first, range.last + 1)) }
                DetailsRules.hostBehindUser(url)?.let { append(" ($it)") }
                at = range.last + 1
            }
            append(body.substring(at))
        }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Text(heading, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary, modifier = Modifier.semantics { heading() })
        Spacer(Modifier.size(4.dp))
        Selectable { LinkedText(text, style = MaterialTheme.typography.bodyLarge) }
    }
}

private fun entryIcon(e: DetailsEntry): ImageVector = when (e) {
    DetailsEntry.CALL -> AppIcons.VideoCall
    DetailsEntry.MEMBERS -> AppIcons.Members
    DetailsEntry.PINNED -> AppIcons.Pin
    DetailsEntry.STARRED -> AppIcons.Starred
    DetailsEntry.MENTIONS -> AppIcons.Mention
    DetailsEntry.FILES -> AppIcons.File
    DetailsEntry.THREADS -> AppIcons.Thread
    DetailsEntry.SEARCH -> AppIcons.Search
    DetailsEntry.NOTIFICATIONS -> AppIcons.Bell
    DetailsEntry.DISCUSSIONS -> AppIcons.kind(KindIcon.DISCUSSION)
    DetailsEntry.CHANNELS -> AppIcons.kind(KindIcon.CHANNEL)
}

@Composable
private fun entryLabel(e: DetailsEntry): String = when (e) {
    DetailsEntry.CALL -> str(R.string.videoconf_call)
    DetailsEntry.MEMBERS -> str(R.string.room_panel_members)
    DetailsEntry.PINNED -> str(R.string.room_panel_pinned)
    DetailsEntry.STARRED -> str(R.string.room_panel_starred)
    DetailsEntry.MENTIONS -> str(R.string.room_panel_mentions)
    DetailsEntry.FILES -> str(R.string.room_panel_files)
    DetailsEntry.THREADS -> str(R.string.room_header_threads)
    DetailsEntry.SEARCH -> str(R.string.room_header_search)
    DetailsEntry.NOTIFICATIONS -> str(R.string.settings_notifications)
    DetailsEntry.DISCUSSIONS -> str(R.string.room_panel_discussions)
    DetailsEntry.CHANNELS -> str(R.string.room_panel_team_channels)
}

/** An entry's row; not [enabled]: read out as disabled, with [below] saying why. */
@Composable
internal fun EntryRow(icon: ImageVector, label: String, enabled: Boolean = true, below: String? = null, onClick: () -> Unit) {
    val alpha = if (enabled) 1f else 0.38f
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp),
    ) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = alpha))
        Spacer(Modifier.width(24.dp))
        Column(Modifier.weight(1f).padding(vertical = if (below == null) 0.dp else 8.dp)) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = LocalContentColor.current.copy(alpha = alpha))
            below?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
    }
}

/**
 * An action's row: the favourite as one switch row ("Favorites", on or off as the facade last
 * answered), hide and leave (leave in the error colour). Busy while an action runs: no second
 * tap, and read out as busy; its row stays enabled, which keeps the keyboard's focus.
 */
@Composable
private fun ActionRow(action: RoomAction, d: RoomDetails, busy: RoomAction?, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val favourite = action == RoomAction.FAVORITE || action == RoomAction.UNFAVORITE
    val color = if (DetailsRules.destructive(action)) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
    val icon = when (action) {
        RoomAction.FAVORITE, RoomAction.UNFAVORITE -> AppIcons.Starred
        RoomAction.HIDE -> AppIcons.Hide
        RoomAction.LEAVE -> AppIcons.Leave
        RoomAction.ARCHIVE, RoomAction.UNARCHIVE -> AppIcons.Archive
        RoomAction.DELETE -> AppIcons.Delete
        RoomAction.ENABLE_ENCRYPTION, RoomAction.DISABLE_ENCRYPTION -> AppIcons.Locked
        RoomAction.RESET_ROOM_KEY -> AppIcons.EncryptionKey
    }
    val label = if (favourite) str(R.string.sidebar_favorites) else tr(DetailsRules.label(action))
    val busyText = str(R.string.mobile_details_busy)
    val enabled = SubmitRules.enabled(busy == action, busy == null)
    val onTap = { if (SubmitRules.takesTap(busy == action, busy == null)) onClick() }
    val tap = if (favourite) {
        // A switch: its on or off is read out with it (the facade's word, not the tap's).
        Modifier.toggleable(value = d.favorite, enabled = enabled, role = Role.Switch, onValueChange = { onTap() })
    } else {
        Modifier.clickable(enabled = enabled, role = Role.Button, onClick = onTap)
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .then(modifier)
            .then(tap)
            .semantics(mergeDescendants = true) { if (busy == action) stateDescription = busyText }
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp),
    ) {
        Icon(icon, contentDescription = null, tint = color)
        Spacer(Modifier.width(24.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge, color = color, modifier = Modifier.weight(1f))
        when {
            busy == action -> CircularProgressIndicator(Modifier.size(24.dp))
            favourite -> Switch(checked = d.favorite, onCheckedChange = null, enabled = busy == null)
        }
    }
}

/**
 * The question before hiding, leaving, archiving, unarchiving or deleting, with the room's name,
 * or before an encryption action (the desktop's title and body); the button named for the
 * action. [hint]: the disable question's offer to reset the keys instead ([onHint]).
 */
@Composable
private fun ConfirmAction(
    action: RoomAction,
    name: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    hint: LocalizedText? = null,
    onHint: () -> Unit = {},
) {
    val question = DetailsRules.question(action, name) ?: return
    AlertDialog(
        onDismissRequest = onDismiss,
        title = DetailsRules.title(action)?.let { t -> { Text(tr(t)) } },
        text = {
            DialogText(spacing = 0.dp) {
                Text(tr(question))
                if (hint != null) {
                    Spacer(Modifier.size(12.dp))
                    Text(tr(hint), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(onClick = onHint) { Text(str(R.string.e2e_reset_room_key)) }
                }
            }
        },
        confirmButton = {
            QuestionYes(action, onClick = onConfirm) {
                Text(
                    tr(DetailsRules.button(action)),
                    color = if (DetailsRules.destructive(action)) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(str(R.string.room_panel_cancel)) } },
    )
}

/**
 * The room list's sheet of a room's actions (a long press on its row): the room's name and the
 * actions the facade offers for it, each as on the details screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RoomSheetHost(core: AppCore) {
    val sheet by core.roomSheet.collectAsStateWithLifecycle()
    val s = sheet ?: return
    val state by s.model.state.collectAsStateWithLifecycle()
    var asking by rememberSaveable(s.key) { mutableStateOf<RoomAction?>(null) }
    AppSheet(onDismissRequest = core::closeRoomSheet, modifier = Modifier.sheetTitle(s.name), sheetState = rememberSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).sheetSides().padding(bottom = 8.dp)) {
            Text(
                s.name,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp).semantics { heading() },
            )
            val d = state.details
            // An action's failure: said here, above the actions, which stay usable (a notice would be under the sheet).
            state.failure?.let { f ->
                Text(
                    tr(f),
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodyMedium,
                    // The tapped action may be scrolled away from it.
                    modifier = Modifier.intoViewWhen(f).padding(horizontal = 16.dp, vertical = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            when {
                d != null -> {
                    val actions = DetailsRules.actions(d)
                    val notifications = state.notifications
                    if (actions.isEmpty() && notifications == null) {
                        Text(
                            str(R.string.room_panel_err_not_allowed),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                    val (favourite, others) = actions.partition { it == RoomAction.FAVORITE || it == RoomAction.UNFAVORITE }
                    for (a in favourite) ActionRow(a, d, state.busy) { s.model.run(a) }
                    // Shown at once: no wait, unlike the actions.
                    notifications?.let { n ->
                        EntryRow(if (n.on) AppIcons.BellSilent else AppIcons.Bell, tr(NotifyRules.menuLabel(n))) { s.model.notify(NotifyRules.menuChange(n)) }
                    }
                    for (a in others) ActionRow(a, d, state.busy) { if (DetailsRules.confirms(a)) asking = a else s.model.run(a) }
                }
                state.error != null -> Column(Modifier.padding(16.dp)) {
                    ErrorLine(tr(state.error!!))
                    TextButton(onClick = s::retry) { Text(str(R.string.login_retry)) }
                }
                else -> Box(Modifier.fillMaxWidth().heightIn(min = 96.dp), contentAlignment = Alignment.Center) { LoadingRing() }
            }
        }
    }
    asking?.let { a -> ConfirmAction(a, s.name, onConfirm = { asking = null; s.model.run(a) }, onDismiss = { asking = null }) }
}

/** What stands above the files in their list, in this order; the keys of these items (a row's is a string). */
private enum class FilesHead { SEARCH, KINDS }

private val FILES_HEAD = FilesHead.entries.size

/**
 * The room's files, one list that scrolls (as the members'): the name field (asked after a pause),
 * the type chips (scrolling sideways), the rows paged at the end; a tap does what a tap on the file's card in the timeline does, a
 * long press offers Save and Share.
 */
@Composable
private fun FilesScreen(core: AppCore, entry: AccountEntry, screen: Screen.Panel, m: RoomFilesModel, padding: PaddingValues) {
    val state by m.state.collectAsStateWithLifecycle()
    val listState = remember(m) { LazyListState(m.position.first, m.position.second) }
    DisposableEffect(m, listState) { onDispose { m.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset } }
    androidx.compose.runtime.LaunchedEffect(m, state.query, state.loaded) {
        if (state.loaded && m.topShown != state.query) {
            listState.scrollToItem(0)
            m.topShown = state.query
        }
    }
    PagingEffect(m, listState, FILES_HEAD)
    OutcomeSay(m, SpokenRules.outcome(state, DetailsRules.empty(PanelKind.FILES)))
    Column(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).imePadding()) {
        val formats = rememberRoomFormats()
        BoundedRows(Widths.List, Modifier.weight(1f).fillMaxWidth()) { side ->
            LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
                item(key = FilesHead.SEARCH) { FilesSearch(core, screen.room, m) }
                item(key = FilesHead.KINDS) {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(horizontal = 16.dp)) {
                        items(FilesRules.KINDS) { kind ->
                            FilterChip(
                                selected = state.filter == kind,
                                onClick = { m.filter(kind) },
                                label = { Text(tr(FilesRules.label(kind))) },
                                leadingIcon = chosenCheck(state.filter == kind),
                            )
                        }
                    }
                }
                items(state.hits, key = { it.fileId }) { row -> FileListRow(core, entry.serverId, screen.room, row, formats) }
                item { PagedEnd(m, state, tr(DetailsRules.empty(PanelKind.FILES))) }
            }
        }
    }
    FilesPlayer(core, screen.room)
}

/** The files' name field, or why names are not searched: it mirrors the model's text (a rotation and its return to the screen keep it there); it is not in the saved state. */
@Composable
private fun FilesSearch(core: AppCore, room: OpenRoom, m: RoomFilesModel) {
    val why = m.state.collectAsStateWithLifecycle().value.block
    if (why != null) {
        SearchOffNote(core, room, why, files = true)
        return
    }
    var typed by remember(m) { mutableStateOf(m.state.value.text) }
    OutlinedTextField(
        value = typed,
        onValueChange = { v ->
            val cut = TextLimits.cut(v, MessageSearchRules.MAX_TEXT)
            typed = cut
            m.type(cut)
        },
        placeholder = { Text(str(R.string.room_panel_search_files), maxLines = 1) },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { m.submit() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).fieldHint(typed, str(R.string.room_panel_search_files)),
    )
}

/**
 * The sound tapped in the room's files, in the timeline's own player (its card: play, pause, the
 * position) on a sheet over the files, while it is the app's sound. Closing the sheet stops it;
 * so does leaving the files ([MediaPlace.kept]).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FilesPlayer(core: AppCore, room: OpenRoom) {
    val audio = core.audio ?: return
    val sound by audio.state.collectAsStateWithLifecycle()
    val track = sound?.track?.takeIf { it.place == MediaPlace(room, null, files = true) } ?: return
    val media = remember(core, room) { MediaContext(core, MediaPlace(room, null, files = true)) }
    val ref = remember(track) { FileRef(track.serverId, track.url, track.name) }
    AppSheet(onDismissRequest = { audio.stopWhere { it == track } }, modifier = Modifier.sheetTitle(track.name ?: str(R.string.preview_audio)), sheetState = rememberSheetState(skipPartiallyExpanded = true)) {
        Box(Modifier.fillMaxWidth().sheetSides().padding(16.dp)) {
            FileCard(
                Shown.FileCard(track.url, track.name, CardKind.AUDIO, null, AttachmentRules.extension(track.name), null),
                ref,
                media,
                // Save and Share are on the row's long press: nothing said under the sheet.
                menu = false,
            )
        }
    }
}

/**
 * A file of the list: a thumbnail for a picture, an icon by shape otherwise (a ring while it is
 * downloaded); the name, size, date and uploader; under it why its download failed.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FileListRow(core: AppCore, serverId: String, room: OpenRoom, row: FileRow, formats: RoomFormats) {
    val ref = remember(serverId, row.url, row.name) { FileRef(serverId, row.url, row.name) }
    val tap = FilesRules.tap(row)
    val track = remember(serverId, row.url, row.name, room) { Track(serverId, row.url, row.name, MediaPlace(room, null, files = true)) }
    val actor = rememberFileActor(core, ref, play = { core.openMedia(OpenMedia(room, null, MediaKind.VIDEO, row.url, row.name)) })
    var menu by remember { mutableStateOf(false) }
    val disabled = FilesRules.disabled(row)
    val opens = FilesRules.opens(row)
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val state = actor.state.value
    val failure = (state as? DownloadState.Failed)?.error?.let { tr(it) }
    // Only a download started from this row: a sound's own says it on its sheet.
    SayFailure(core.failureVoices, ref, failure.takeIf { actor.tries.value > 0 }, actor.tries.value)
    val loading = str(R.string.sidebar_thread_loading)
    val save = str(R.string.mobile_files_save)
    val share = str(R.string.mobile_files_share)
    val onTap: () -> Unit = {
        when (tap) {
            FileTap.VIEW -> core.openMedia(PictureRows.media(row, room))
            FileTap.VIDEO -> actor.play()
            // The player's sheet shows while it is the app's sound ([FilesPlayer]).
            FileTap.PLAY -> core.audio?.let { a -> if (a.state.value?.track != track) a.toggle(track) }
            FileTap.OPEN -> actor.act(FileAction.OPEN)
            FileTap.NONE -> Unit
        }
    }
    Column {
    Box {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .readerBackFrom(row.url)
                .semantics(mergeDescendants = true) {
                    if (state is DownloadState.Running) stateDescription = loading
                    // The long press's menu for those who cannot hold.
                    if (opens) {
                        customActions = listOf(
                            CustomAccessibilityAction(save) { actor.act(FileAction.SAVE); true },
                            CustomAccessibilityAction(share) { actor.act(FileAction.SHARE); true },
                        )
                    }
                }
                .combinedClickable(
                    enabled = opens,
                    role = Role.Button,
                    onClickLabel = str(R.string.room_render_open_file),
                    onLongClickLabel = str(R.string.mobile_files_menu),
                    onLongClick = { menu = true },
                    onClick = onTap,
                )
                .heightIn(min = 56.dp)
                .padding(horizontal = 16.dp, vertical = 8.dp),
        ) {
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                if (state is DownloadState.Running) {
                    // The row says it, without the numbers.
                    Box(Modifier.clearAndSetSemantics {}) { DownloadRing(state, loading, Modifier.size(32.dp)) }
                } else if (FilesRules.thumbnail(row)) {
                    Thumbnail(serverId, row.url)
                } else if (row.shape == FileShape.IMAGE) {
                    // A picture too large for a thumbnail: a picture's mark, not a file's.
                    Icon(
                        AppIcons.Image,
                        contentDescription = str(R.string.preview_image),
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(28.dp),
                    )
                } else {
                    KindMark(
                        when (row.shape) {
                            FileShape.AUDIO -> CardKind.AUDIO
                            FileShape.VIDEO -> CardKind.VIDEO
                            else -> CardKind.OTHER
                        },
                    )
                }
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    FilesRules.encryptedMark(row)?.let { EncryptedMark(tr(it)) }
                    val title = FilesRules.placeholder(row)?.let { tr(it) } ?: row.name
                    Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                val time = row.uploadedMs?.let { ThreadRules.lastReplyTime(it, formats.today, formats.zone, formats.time, formats.stamp) }
                val meta = listOfNotNull(fileSize(row.size.toLong()), time, FilesRules.uploader(row)).joinToString(" · ")
                Text(meta, style = MaterialTheme.typography.labelSmall, color = quiet, maxLines = 2, overflow = TextOverflow.Ellipsis)
                disabled?.let { Text(tr(it), style = MaterialTheme.typography.labelSmall, color = quiet) }
            }
        }
        DropdownMenu(expanded = menu && opens, onDismissRequest = { menu = false }) {
            DropdownMenuItem(text = { Text(save) }, leadingIcon = { Icon(AppIcons.Save, null) }, onClick = {
                menu = false
                actor.act(FileAction.SAVE)
            })
            DropdownMenuItem(text = { Text(share) }, leadingIcon = { Icon(AppIcons.Share, null) }, onClick = {
                menu = false
                actor.act(FileAction.SHARE)
            })
        }
    }
    // Outside the row's own stop; said by [SayFailure], so not live.
    failure?.let {
        Text(
            it,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.error,
            modifier = Modifier.padding(start = 76.dp, end = 16.dp, bottom = 8.dp),
        )
    }
    }
}

/** A picture's thumbnail through the app's picture loader (the timeline's bounds). */
@Composable
private fun Thumbnail(serverId: String, url: String) {
    val picture = rememberPicture(serverId, url, 48.dp)
    val image = ((picture.value as? PictureState.Loaded)?.picture as? Picture.Bitmap)?.image
    if (image != null) {
        androidx.compose.foundation.Image(image, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.size(48.dp))
    } else {
        Icon(AppIcons.Image, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(28.dp))
    }
}
