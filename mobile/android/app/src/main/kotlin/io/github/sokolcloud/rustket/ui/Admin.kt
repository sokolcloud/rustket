package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.ShareActivity
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AddPeopleModel
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CardLine
import io.github.sokolcloud.rustket.app.Chosen
import io.github.sokolcloud.rustket.app.ClipboardRules
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.app.InviteReport
import io.github.sokolcloud.rustket.app.InviteRules
import io.github.sokolcloud.rustket.app.InviteLinkRules
import io.github.sokolcloud.rustket.app.MemberRules
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.PanelKind
import io.github.sokolcloud.rustket.app.ShownLink
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.UserCardModel
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.RoomActions
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.UserCard
import java.util.Date
import kotlinx.coroutines.launch

// A member's actions on their card

/**
 * How the last member action ended, inside the card (a notice would be drawn under the sheet),
 * brought into view when it is said: the card's column may be scrolled to its last row.
 */
@Composable
internal fun CardSaid(line: CardLine) {
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(line) { requester.bringIntoView() }
    Text(
        tr(line.text),
        color = if (line.error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier
            .fillMaxWidth()
            .bringIntoViewRequester(requester)
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/**
 * The actions the card offers on the member ([UserCardModel.actions]), one row each, then "Report
 * user" where the card offers it ([UserCardModel.canReport]: the report sheet, the card closing):
 * while one runs its row shows a busy mark and no row takes a tap, also while the card is read
 * again after it (they are read out as disabled but keep the focus, which a disabled row loses). Muting, removing and blocking ask first, naming the person (and the room for
 * the first two; blocking from a room says what becomes of their messages there), in a dialog whose text scrolls.
 */
@Composable
internal fun MemberActionRows(core: AppCore, model: UserCardModel, card: UserCard) {
    val state by model.state.collectAsStateWithLifecycle()
    val actions = model.actions(state)
    val report = model.canReport(state)
    var asking by rememberSaveable(model) { mutableStateOf<MemberAction?>(null) }
    if (actions.isEmpty() && !report) return
    val room = model.rid?.let { core.roomHeader(OpenRoom(model.serverId, it)) }
    val team = room?.kind is RoomKind.Team
    val busyText = str(R.string.mobile_details_busy)
    val takes = model.takesATap(state)
    Column(Modifier.fillMaxWidth().padding(top = 8.dp)) {
        for (a in actions) {
            val color = if (MemberRules.destructive(a)) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(role = Role.Button) {
                        if (takes) {
                            if (MemberRules.confirms(a)) asking = a else model.run(a)
                        }
                    }
                    .semantics(mergeDescendants = true) { if (state.busy == a) stateDescription = busyText else if (!takes) disabled() }
                    .heightIn(min = 48.dp)
                    .padding(horizontal = 16.dp),
            ) {
                Text(tr(MemberRules.label(a, team)), style = MaterialTheme.typography.bodyLarge, color = color, modifier = Modifier.weight(1f))
                if (state.busy == a) CircularProgressIndicator(Modifier.size(24.dp))
            }
        }
        if (report) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(enabled = model.takesATap(state), role = Role.Button) { core.reportFromCard(model) }
                    .heightIn(min = 48.dp)
                    .padding(horizontal = 16.dp),
            ) {
                Text(str(R.string.moderation_act_report_user), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
            }
        }
    }
    asking?.let { a ->
        val user = card.name.ifEmpty { card.username }
        val roomName = room?.name?.takeIf { it.isNotEmpty() }
        val question = model.question(a, card, user, roomName ?: tr(MemberRules.thisRoom(a))) ?: return
        AlertDialog(
            onDismissRequest = { asking = null },
            text = { DialogText { Text(tr(question)) } },
            confirmButton = {
                QuestionYes(a, onClick = {
                    asking = null
                    model.run(a)
                }) {
                    Text(tr(MemberRules.label(a, team)), color = if (MemberRules.destructive(a)) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
                }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text(str(R.string.room_panel_cancel)) } },
        )
    }
}

// The members screen's entries

/** "Add users" and "Invite link" above the members, as the facade offers them ([RoomActions.invite], [RoomActions.inviteLink]). */
@Composable
internal fun MembersAdminRows(core: AppCore, room: OpenRoom, actions: RoomActions) {
    if (actions.invite) AdminRow(AppIcons.Add, str(R.string.room_panel_add_users)) { core.openPanel(room, PanelKind.ADD_PEOPLE) }
    if (actions.inviteLink) AdminRow(AppIcons.Link, str(R.string.room_panel_invite_link)) { core.openInviteLink(room) }
}

@Composable
private fun AdminRow(icon: ImageVector, label: String, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp),
    ) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.width(24.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.primary, modifier = Modifier.weight(1f))
    }
}

// Adding people

/**
 * "Add users" ([PanelKind.ADD_PEOPLE]): the outcome of the last call on top, the people picker (its
 * chips scroll within a few rows), "Add". While the call runs the screen says so; leaving it does
 * not stop the call.
 */
@Composable
fun AddPeopleScreen(core: AppCore, entry: AccountEntry, model: AddPeopleModel, padding: PaddingValues) {
    val state by model.state.collectAsStateWithLifecycle()
    val chosen by model.picker.chosen.collectAsStateWithLifecycle()
    ScreenColumn(padding) {
        if (state.busy) {
            Text(
                str(R.string.mobile_invite_adding),
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        // Each answer is said, also the same one again. "Add" is at the bottom: how it ended comes into view.
        val answer = state.tries.takeUnless { state.busy }
        state.error?.let { e -> Box(Modifier.intoViewWhen(e)) { ErrorLine(tr(e), live = false, modifier = Modifier.readerAnswer(answer, tr(e))) } }
        state.report?.let { r -> Report(r, state.busy, answer, state.waitLeftMs, model::tryAgain) }
        PeoplePickerPart(core, entry.serverId, model.picker, str(R.string.room_panel_choose_users), enabled = !state.busy, chipsMaxHeight = 168.dp)
        SubmitButton(
            label = str(R.string.room_panel_add_users),
            // Shorter than the line on top, which says that it goes on by itself.
            busyLabel = str(R.string.mobile_details_busy),
            busy = state.busy,
            // Not during the rate limit's wait (the model refuses too): the server would stop at once.
            enabled = state.waitLeftMs <= 0 && chosen.isNotEmpty(),
            onClick = model::add,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/** An invite's outcome: one sentence, said and brought into view when the call ended; who was added, who was not and why, and when it stopped: why, who may have been added, who was not tried ("Try again"). */
@Composable
private fun ColumnScope.Report(r: InviteReport, busy: Boolean, answer: Int?, waitLeftMs: Long, onTryAgain: () -> Unit) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        // The one line that is said: the lists hold a countdown. The button is off the screen then.
        val summary = tr(InviteRules.summary(r))
        Text(
            summary,
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.intoViewWhen(r.takeUnless { busy }).readerAnswer(answer, summary),
        )
        if (r.added.isNotEmpty()) {
            Heading(str(R.string.mobile_invite_added))
            r.added.forEach { Name(it) }
        }
        if (r.failed.isNotEmpty()) {
            Heading(str(R.string.mobile_invite_failed))
            r.failed.forEach { (who, why) -> Name(who, tr(why)) }
        }
        r.stopped?.let { why ->
            Text(
                tr(text("mobile.invite.stopped", "why" to why)),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(top = 8.dp),
            )
        }
        r.unsure?.let { who ->
            Heading(str(R.string.mobile_invite_unsure))
            Name(who, str(R.string.mobile_invite_unsure_help))
        }
        if (r.notTried.isNotEmpty()) {
            Heading(str(R.string.mobile_invite_not_tried))
            r.notTried.forEach { Name(it) }
            val waiting = waitLeftMs > 0
            val working = str(R.string.mobile_details_busy)
            OutlinedButton(
                onClick = { if (SubmitRules.takesTap(busy, !waiting)) onTryAgain() },
                enabled = SubmitRules.enabled(busy, !waiting),
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).semantics { if (busy) stateDescription = working },
            ) {
                Text(str(R.string.mobile_invite_try_again))
            }
            if (waiting) {
                Text(tr(InviteRules.waitLine(waitLeftMs)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun Heading(label: String) {
    Text(label, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(top = 8.dp).semantics { heading() })
}

/** A person of the outcome: the title they were chosen by and `@username`, with [why] under them. */
@Composable
private fun Name(who: Chosen, why: String? = null) {
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}.heightIn(min = 48.dp).padding(vertical = 4.dp)) {
        Row {
            Text(who.title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            if (who.title != "@${who.username}") {
                Spacer(Modifier.width(8.dp))
                Text("@${who.username}", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        why?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

// The invite link

/**
 * The room's invite link as a sheet over the members ([AppCore.inviteLink]): progress, the failure
 * with Retry, or the link with its expiry and uses left, "Copy" (marked sensitive for the
 * system's clipboard preview) and "Share". The link is held only by the model: nothing of it is
 * remembered across a configuration change or saved. The sheet is a secure window (no screenshot,
 * no Recents thumbnail) and the link is not selectable.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InviteLinkHost(core: AppCore) {
    val model by core.inviteLink.collectAsStateWithLifecycle()
    val m = model ?: return
    val state by m.state.collectAsStateWithLifecycle()
    // Whether this sheet said "Link copied" (a notice would be under the sheet); not the link.
    var copied by remember(m) { mutableStateOf(false) }
    // A secure window: neither a screenshot nor the Recents thumbnail keeps the link.
    AppSheet(
        onDismissRequest = core::closeInviteLink,
        modifier = Modifier.sheetTitle(str(R.string.room_panel_invite_link)),
        sheetState = rememberSheetState(skipPartiallyExpanded = true),
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).sheetSides().padding(horizontal = 16.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(str(R.string.room_panel_invite_link), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            val link = state.link
            val failure = state.failure
            when {
                link != null -> LinkBody(core, link, copied) { copied = it }
                failure != null -> {
                    ErrorLine(tr(failure))
                    TextButton(onClick = m::retry) { Text(str(R.string.login_retry)) }
                }
                else -> LoadingBar(Modifier.fillMaxWidth())
            }
        }
    }
}

@Composable
private fun LinkBody(core: AppCore, link: ShownLink, copied: Boolean, onCopied: (Boolean) -> Unit) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val locale = LocalConfiguration.current.locales[0]
    // Not selectable: the link leaves the sheet only through Copy (marked sensitive) and Share.
    Text(link.url, style = MaterialTheme.typography.bodyLarge)
    val is24 = LocalIs24.current
    val format = remember(locale, is24) { android.icu.text.DateFormat.getInstanceForSkeleton("yMMMd" + ClockRules.hours(is24), locale) }
    Text(
        tr(InviteLinkRules.caption(link) { ms -> format.format(Date(ms)) }),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    val shareTitle = str(R.string.mobile_files_share)
    TwoButtons { each ->
        OutlinedButton(
            onClick = {
                scope.launch {
                    val clip = ClipData.newPlainText(null, link.url)
                    // The system's clipboard preview does not show it (API 33: `EXTRA_IS_SENSITIVE`).
                    clip.description.extras = PersistableBundle().apply { putBoolean(InviteLinkRules.SENSITIVE_EXTRA, true) }
                    clipboard.setClipEntry(ClipEntry(clip))
                    if (ClipboardRules.confirmation(Build.VERSION.SDK_INT, link = true) != null) onCopied(true)
                }
            },
            modifier = each.heightIn(min = 48.dp),
        ) {
            Icon(AppIcons.Copy, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(str(R.string.room_panel_copy))
        }
        OutlinedButton(
            onClick = {
                val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link.url)
                try {
                    // Not to Rustket itself.
                    val chooser = Intent.createChooser(send, shareTitle)
                        .putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, ShareActivity::class.java)))
                    context.startActivity(chooser)
                } catch (_: ActivityNotFoundException) {
                    // No app takes text: nothing to share with.
                }
            },
            modifier = each.heightIn(min = 48.dp),
        ) {
            Icon(AppIcons.Share, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(shareTitle)
        }
    }
    if (copied) {
        Text(
            str(R.string.room_panel_link_copied),
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
}
