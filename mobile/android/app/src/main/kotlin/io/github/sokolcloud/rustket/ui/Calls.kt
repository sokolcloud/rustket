package io.github.sokolcloud.rustket.ui

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.Browser
import android.widget.Toast
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CallButton
import io.github.sokolcloud.rustket.app.CallOpen
import io.github.sokolcloud.rustket.app.CallRules
import io.github.sokolcloud.rustket.app.CallSheetState
import io.github.sokolcloud.rustket.app.CallsModel
import io.github.sokolcloud.rustket.app.CardModel
import io.github.sokolcloud.rustket.app.ConfirmGate
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LayoutRules
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SheetButton
import io.github.sokolcloud.rustket.app.SheetModel
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.VideoCallCard
import io.github.sokolcloud.rustket.ffi.VideoCallFace

// Video calls: mobile/android/README.md, "Video calls". Nothing here is saved state.

/** What the cards of a room's screen need beside their rows: the connection, the joins under way and the two taps. */
class CallContext(
    val online: Boolean,
    val joining: Set<String>,
    val join: (String) -> Unit,
    /** Opens the sheet that starts a call in the room. */
    val start: () -> Unit,
)

@Composable
fun rememberCallContext(core: AppCore, entry: AccountEntry, room: OpenRoom, online: Boolean): CallContext {
    val joining by entry.calls.joining.collectAsStateWithLifecycle()
    return remember(core, entry, room, online, joining) {
        CallContext(online, joining, join = { entry.calls.join(room, it) }, start = { core.openCall(room) })
    }
}

/**
 * The card of a video call under its system line ([CallRules.card]): the head of one height in
 * every state, and a footer only where there is a button. A long press opens the row's menu
 * ([openMenu], read out as [menuLabel]). [which]: who started the call and when, for the button's
 * name; [toRow] gives the keyboard's focus to the row when the button it was in goes.
 */
@Composable
fun CallCardView(
    serverId: String,
    call: VideoCallCard,
    cx: CallContext,
    which: String?,
    openMenu: (() -> Unit)?,
    menuLabel: String,
    toRow: () -> Unit,
    clock: () -> Long,
    modifier: Modifier = Modifier,
) {
    val card = CallRules.card(call, joining = call.callId in cx.joining, online = cx.online)
    val menu by rememberUpdatedState(openMenu)
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        shape = RoundedCornerShape(8.dp),
        modifier = modifier
            .focusGoesOn(card.button, lost = toRow)
            .padding(start = 24.dp, end = 24.dp, bottom = 6.dp)
            .widthIn(max = 320.dp)
            .fillMaxWidth()
            .pointerInput(Unit) { detectTapGestures(onLongPress = { menu?.invoke() }) },
    ) {
        Column {
            CardHead(card, openMenu, menuLabel)
            card.button?.let { button ->
                CardFooter(serverId, button, card, which, clock) {
                    when (button) {
                        CallButton.JOIN -> cx.join(call.callId)
                        CallButton.AGAIN, CallButton.BACK -> cx.start()
                    }
                }
            }
        }
    }
}

/** The icon, the title and the second line, whose place is kept when it says nothing: one node to TalkBack, with the faces' names. */
@Composable
private fun CardHead(card: CardModel, openMenu: (() -> Unit)?, menuLabel: String) {
    val title = tr(card.title)
    val second = card.second?.let { tr(it) }
    val spoken = SpokenRules.callCard(title, second, card.faces.map { it.name })
    val lines = CallRules.titleLines(LocalDensity.current.fontScale)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clearAndSetSemantics {
                contentDescription = spoken
                if (openMenu != null) {
                    onLongClick(label = menuLabel) {
                        openMenu()
                        true
                    }
                }
            }
            .padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        Icon(
            if (card.off) AppIcons.VideoCallOff else AppIcons.VideoCall,
            contentDescription = null,
            tint = if (card.off) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(28.dp),
        )
        Spacer(Modifier.width(10.dp))
        Box(contentAlignment = Alignment.CenterStart, modifier = Modifier.weight(1f)) {
            // The place both lines take, which the card keeps; what there is to say stands in its middle, as the icon does.
            Column {
                Text("", style = MaterialTheme.typography.bodyMedium, minLines = lines)
                // Nothing to say: one line's place, whatever the font.
                Text("", style = MaterialTheme.typography.labelSmall, minLines = if (second == null) 1 else lines)
            }
            Column {
                Text(
                    title,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = lines,
                    overflow = TextOverflow.Ellipsis,
                )
                if (second != null) {
                    Text(
                        second,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = lines,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/** The button and, beside Join, the faces: they are the ones to go when the line has no room for both. */
@Composable
private fun CardFooter(serverId: String, button: CallButton, card: CardModel, which: String?, clock: () -> Long, onClick: () -> Unit) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        maxLines = 1,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 10.dp, end = 10.dp, bottom = 10.dp),
    ) {
        val label = tr(CallRules.label(button))
        // Several calls may stand in a room.
        val named = SpokenRules.menuTitle(label, which.orEmpty())
        val height = Modifier.align(Alignment.CenterVertically).heightIn(min = 48.dp)
        if (button == CallButton.JOIN) {
            val joining = tr(text("mobile.call.joining"))
            // Enabled while busy: a tap then sends nothing, but makes this call the newest one asked for (CallsModel.join).
            Button(onClick = onClick, modifier = height.semantics { if (card.busy) stateDescription = joining }) {
                Box(Modifier.size(18.dp)) {
                    if (card.busy) {
                        CircularProgressIndicator(Modifier.size(18.dp).clearAndSetSemantics {}, color = LocalContentColor.current, strokeWidth = 2.dp)
                    } else {
                        Icon(AppIcons.VideoCall, contentDescription = null, modifier = Modifier.size(18.dp))
                    }
                }
                Spacer(Modifier.width(8.dp))
                Text(label, modifier = Modifier.semantics { contentDescription = named })
            }
        } else {
            OutlinedButton(onClick = onClick, modifier = height) { Text(label, modifier = Modifier.semantics { contentDescription = named }) }
        }
        if (card.faces.isNotEmpty()) Faces(serverId, card.faces, clock, Modifier.align(Alignment.CenterVertically))
    }
}

/** The first people who joined; the card's head names them ([SpokenRules.callCard]). */
@Composable
private fun Faces(serverId: String, faces: List<VideoCallFace>, clock: () -> Long, modifier: Modifier) {
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), modifier = modifier.clearAndSetSemantics {}) {
        for (face in faces) Avatar(serverId, face.avatarUrl, face.name, KindIcon.DIRECT, 24.dp, clock)
    }
}

/** "Video call" in the room's top bar, where a call can be started and the bar has room for it ([LayoutRules.callInBar]). */
@Composable
fun CallAction(core: AppCore, screen: Screen.Room) {
    val session by core.session.collectAsStateWithLifecycle()
    val room = OpenRoom(screen.serverId, screen.rid)
    val s = session?.takeIf { it.key == room && it.thread == null } ?: return
    val header = s.timeline.collectAsStateWithLifecycle().value?.header
    val window = LocalWindowLayout.current
    val pane = LayoutRules.screenPaneDp(window.widthDp, window.heightDp, screen)
    if (!CallRules.inBar(header?.videoCall) || !LayoutRules.callInBar(pane, LocalDensity.current.fontScale)) return
    IconButton(onClick = { core.openCall(room) }) { Icon(AppIcons.VideoCall, contentDescription = str(R.string.videoconf_call)) }
}

/**
 * The sheet that starts a call of [entry] ([CallsModel]), over the screen it was opened from:
 * what will happen, the switches the provider takes, "Start call"; or why there can be none.
 * While the call is being started it takes no tap and does not close. After a start that failed
 * "Start call" waits, and each touch on the buttons' row meanwhile starts the wait again: the call may
 * exist, and quick taps must not start one each before the line that says so can be read. It waits
 * after "Retry" too, which stood in its place. While it is being joined
 * it can be left (Back, a drag, a tap outside), and the call opens all the same. "Cancel" stays
 * disabled then: it would not cancel the call.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CallSheetHost(entry: AccountEntry, clock: () -> Long) {
    val model = entry.calls
    val state by model.sheet.collectAsStateWithLifecycle()
    if (!state.open) return
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || CallRules.canLeave(model.sheet.value) },
    )
    ModalBottomSheet(onDismissRequest = model::dismiss, modifier = Modifier.sheetTitle(str(R.string.videoconf_start_title)), sheetState = sheet) {
        SheetStays(!CallRules.canLeave(state))
        val scroll = rememberScrollState()
        val shown = CallRules.sheet(state)
        Column(
            Modifier.fillMaxWidth().verticalScroll(scroll).sheetSides().padding(horizontal = 16.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.keyScroll(scroll) { scroll.viewportSize }, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val quiet = MaterialTheme.colorScheme.onSurfaceVariant
                Text(str(R.string.videoconf_start_title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                if (state.name.isNotEmpty()) {
                    Text(state.name, style = MaterialTheme.typography.bodyLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                shown.hint?.let { Text(tr(it), style = MaterialTheme.typography.bodyMedium, color = quiet) }
                shown.embedded?.let {
                    Text(tr(it), style = MaterialTheme.typography.bodyMedium, color = quiet, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                }
            }
            CallSheetBody(shown, state, model, clock)
        }
    }
}

@Composable
private fun CallSheetBody(shown: SheetModel, state: CallSheetState, model: CallsModel, clock: () -> Long) {
    val busy = state.busy
    val gate = remember(state.seq) { ConfirmGate() }
    gateClock(gate, state.waits.toULong(), clock)
    shown.mic?.let { CallSwitch(str(R.string.videoconf_mic), it, !busy, model::mic) }
    shown.cam?.let { CallSwitch(str(R.string.videoconf_cam), it, !busy, model::cam) }
    shown.problem?.let { problem ->
        // Said once, whole.
        Column(Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            problem.title?.let { Text(tr(it), style = MaterialTheme.typography.titleSmall) }
            // Without a title it is a failure, else how the server is set up.
            Text(
                tr(problem.body),
                style = MaterialTheme.typography.bodyMedium,
                color = if (problem.title == null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
    // Loading is said after "Retry" only: the sheet that opens says its title. A line of its own for each
    // step: one live line that changes soon after it was said stays silent.
    var retried by remember { mutableStateOf(false) }
    shown.progress?.let { key(it) { Progress(tr(it), live = busy || retried) } }
    // How the start ended.
    shown.said?.let { Box(Modifier.intoViewWhen(it)) { ErrorLine(tr(it)) } }
    val leave = remember { FocusRequester() }
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        modifier = Modifier.fillMaxWidth().touchesRestart(gate, clock).focusGoesOn(shown.buttons) { leave.requestFocus() },
    ) {
        val height = Modifier.heightIn(min = 48.dp)
        for (button in shown.buttons) {
            when (button) {
                SheetButton.CANCEL -> TextButton(onClick = model::dismiss, enabled = !busy, modifier = height.focusRequester(leave)) { Text(str(R.string.videoconf_cancel)) }
                SheetButton.CLOSE -> TextButton(onClick = model::dismiss, modifier = height.focusRequester(leave)) { Text(str(R.string.videoconf_close)) }
                SheetButton.RETRY -> Button(onClick = { retried = true; model.retry() }, modifier = height) { Text(str(R.string.login_retry)) }
                // Enabled while the call is started and in the wait after one that failed, so that it keeps the
                // focus; the lines above say why it takes no tap.
                SheetButton.START -> Button(
                    // Asked with the sheet as it is at the tap, not as it was last drawn.
                    onClick = {
                        if (SubmitRules.takesTap(busy, shown.canStart) && CallRules.waited(model.sheet.value, gate, clock())) model.start()
                    },
                    enabled = SubmitRules.enabled(busy, shown.canStart),
                    modifier = height,
                ) { Text(str(R.string.videoconf_start)) }
            }
        }
    }
}

@Composable
private fun CallSwitch(label: String, on: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = onChange)
            .heightIn(min = 48.dp),
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
        Spacer(Modifier.width(16.dp))
        Switch(checked = on, onCheckedChange = null, enabled = enabled)
    }
}

/**
 * Opens the address of [open] ([AppCore.takeCall]) in the browser or the call's own app, in a
 * task of its own: MainActivity is `singleTask`, and a tap on one of the app's notifications
 * would end a call above it. The browser takes a second Join of the app into the same tab. The
 * exceptions hold the intent, and it the address: they are not named, so that nothing logs them.
 */
fun Activity.openCall(core: AppCore, open: CallOpen) {
    val intent = Intent(Intent.ACTION_VIEW, open.url.toUri())
        .addCategory(Intent.CATEGORY_BROWSABLE)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        .putExtra(Browser.EXTRA_APPLICATION_ID, packageName)
    // The app's own notice would be under the browser. The activity's resources: they are in the app's language.
    if (open.embedded && core.takeCallHint()) Toast.makeText(this, getString(R.string.videoconf_embedded_hint_body), Toast.LENGTH_LONG).show()
    try {
        startActivity(intent)
    } catch (_: ActivityNotFoundException) {
        core.callNotOpened(open)
    } catch (_: SecurityException) {
        core.callNotOpened(open)
    }
}
