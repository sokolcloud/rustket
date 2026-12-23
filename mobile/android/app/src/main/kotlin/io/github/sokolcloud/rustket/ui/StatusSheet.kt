package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SelectableDates
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ClearPick
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.OwnStatusModel
import io.github.sokolcloud.rustket.app.OwnStatusState
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.StatusPart
import io.github.sokolcloud.rustket.app.StatusRules
import io.github.sokolcloud.rustket.app.StatusWrite
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.ClearAfter
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.StatusOptions
import java.time.Instant
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset

/**
 * The own avatar with its presence dot (the room list's top bar, the account screen's header):
 * [me]'s picture through the app's loader, a dot of the presence others see.
 */
@Composable
fun OwnAvatar(serverId: String, me: Me, size: androidx.compose.ui.unit.Dp, clock: () -> Long) {
    Avatar(serverId, me.avatarUrl, me.name ?: me.username.orEmpty(), KindIcon.DIRECT, size, clock, presence = me.status)
}

/** The presence the user chose, from the options the status model last read (no read of its own); null when not known. */
@Composable
fun chosenPresence(entry: AccountEntry): PresenceStatus? {
    val state by entry.status.state.collectAsStateWithLifecycle()
    return state.options?.chosen
}

/**
 * The account screen's header: avatar with presence, name, `@username`, the presence and the
 * status text, "Clears …" while the status has an expiry ahead; a tap opens the status sheet.
 */
@Composable
fun OwnHeader(core: AppCore, entry: AccountEntry, me: Me) {
    val serverId = entry.serverId
    val chosen = chosenPresence(entry)
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val label = str(R.string.mobile_account_set_status)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClickLabel = label, role = Role.Button) { core.openStatusSheet(serverId) },
    ) {
        OwnAvatar(serverId, me, 64.dp, core.clock)
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            val name = me.name?.takeIf { it.isNotBlank() } ?: me.username ?: me.userId
            Text(name, style = MaterialTheme.typography.headlineSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
            me.username?.let {
                Text("@$it", style = MaterialTheme.typography.bodyMedium, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            val status = listOfNotNull(tr(StatusRules.ownPresenceText(me.status, chosen)), me.statusText).joinToString(" · ")
            Text(status, style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis)
            ClearsLine(me, core.wallClock)
        }
    }
}

/** "Clears …" while [me]'s status has an expiry ahead (one already past is not shown: it has passed); [wallClock]: Unix ms. */
@Composable
private fun ClearsLine(me: Me, wallClock: () -> Long) {
    val at = me.statusExpiresAtMs ?: return
    val formats = rememberRoomFormats()
    val now = rememberNow(wallClock, enabled = true, periodMs = 30_000)
    if (!StatusRules.expiryAhead(at, now)) return
    Text(
        tr(StatusRules.clearsAtText(at, formats.today, formats.zone, formats.time, formats.stamp)),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** The row "Set a status" of the account screen. */
@Composable
fun SetStatusRow(core: AppCore, serverId: String) {
    OutlinedButton(onClick = { core.openStatusSheet(serverId) }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
        Text(str(R.string.mobile_account_set_status))
    }
}

/**
 * The status sheet of [entry] while it is open ([OwnStatusModel]): the presences offered (the
 * chosen one selected), the custom statuses, the status text with its counter and the recent
 * texts, "Clear after" where the server clears statuses, "Keep this status" while there is an
 * expiry. A tap writes only while no write runs and the facade can send (the
 * controls stay enabled under a write, which keeps the keyboard's focus). How a write ended stands under its
 * control ([StatusRules.saidAt]); a text that was set closes the sheet, which is said then.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun StatusSheetHost(core: AppCore, entry: AccountEntry, me: Me?) {
    val model = entry.status
    val state by model.state.collectAsStateWithLifecycle()
    val say = rememberSay()
    val texts by rememberUpdatedState(LocalTexts.current)
    val presence by rememberUpdatedState(me?.let { StatusRules.ownPresenceText(it.status, state.options?.chosen) })
    // Before the return: the sheet has closed by then.
    LaunchedEffect(model) {
        model.textSet.collect { typed ->
            SpokenRules.statusSet(texts.resolve(text("status_menu.status")), typed, presence?.let(texts::resolve))?.let(say)
        }
    }
    if (!state.open) return
    val sheet = rememberSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = { core.closeStatusSheet(entry.serverId) }, sheetState = sheet) {
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(str(R.string.status_menu_status), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            val options = state.options
            when {
                options != null -> SheetBody(core, model, state, options, me)
                state.readFailure != null -> ErrorLine(tr(state.readFailure!!))
                else -> LoadingBar(Modifier.fillMaxWidth().padding(vertical = 16.dp))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SheetBody(core: AppCore, model: OwnStatusModel, state: OwnStatusState, options: StatusOptions, me: Me?) {
    // Writes need the connection; typing and "Clear after" do not.
    val enabled = model.offersWrites(state)
    val editable = model.editable(state)
    val now = rememberNow(core.wallClock, enabled = me?.statusExpiresAtMs != null, periodMs = 30_000)
    val keeps = me != null && StatusRules.expiryAhead(me.statusExpiresAtMs, now)
    val at = StatusRules.saidAt(state, keeps)
    if (!options.canSend || !state.connected) Quiet(tr(text("mobile.invite.not_connected")))
    if (state.busy != null) Busy()
    state.readFailure?.let { ErrorLine(tr(it)) }
    // Under what was tapped, or here when that is not on screen.
    if (at == StatusPart.TOP) Said(state)

    Column(Modifier.selectableGroup()) {
        for (s in options.offered) {
            val label = tr(StatusRules.labelKey(s))
            ChoiceRow(label, selected = options.chosen == s, enabled = enabled, dot = s) { model.setStatus(s) }
            if (at == StatusPart.PRESENCE && state.about == StatusWrite.Presence(s)) Said(state)
        }
    }
    if (options.custom.isNotEmpty()) {
        Caption(str(R.string.status_menu_custom_statuses))
        for (c in options.custom) {
            PlainRow(c.name, enabled = enabled, dot = c.status) { model.setCustom(c.id) }
            if (at == StatusPart.CUSTOM && state.about == StatusWrite.Custom(c.id)) Said(state)
        }
    }
    if (options.textAllowed) {
        HorizontalDivider(Modifier.padding(vertical = 4.dp))
        TextPart(model, state, options, me, enabled)
        if (at == StatusPart.TEXT) Said(state)
        if (options.recentTexts.isNotEmpty()) {
            Caption(str(R.string.mobile_status_recent))
            for (t in options.recentTexts) {
                PlainRow(t, enabled = enabled, dot = null) { model.useRecent(t) }
                if (at == StatusPart.RECENT && (state.about as? StatusWrite.Text)?.text == t) Said(state)
            }
        }
    }
    if (options.clearAfter) {
        HorizontalDivider(Modifier.padding(vertical = 4.dp))
        Caption(str(R.string.quiet_clear_after))
        ClearChips(core, model, state.clear, editable)
        if (at == StatusPart.CLEAR) Said(state)
    }
    if (me != null && keeps) {
        HorizontalDivider(Modifier.padding(vertical = 4.dp))
        ClearsLine(me, core.wallClock)
        OutlinedButton(onClick = model::keep, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Text(str(R.string.quiet_keep_status))
        }
        if (at == StatusPart.KEEP) Said(state)
    }
}

/** The status text: a field limited to `text_max` with its counter, Set and "Clear status message"; a cut text shown, not edited. */
@Composable
private fun TextPart(model: OwnStatusModel, state: OwnStatusState, options: StatusOptions, me: Me?, enabled: Boolean) {
    Caption(str(R.string.status_menu_status_text))
    val current = me?.statusText
    val max = options.textMax.toInt()
    if (me?.statusTextCut == true) {
        Text(current.orEmpty(), style = MaterialTheme.typography.bodyLarge)
        Quiet(str(R.string.mobile_status_text_cut))
    } else {
        val shown = state.typed ?: current.orEmpty()
        // The field's own value (its cursor), seeded from the model, which keeps the text across a rotation.
        var field by remember { mutableStateOf(TextFieldValue(shown, TextRange(shown.length))) }
        // The model's own changes (a write's answer, another text): the field takes the model's text
        // as it is when this runs, never the value of an older composition (a keystroke made since
        // is in both already and stays).
        LaunchedEffect(shown) {
            val now = model.state.value.typed ?: current.orEmpty()
            if (field.text != now) field = TextFieldValue(now, TextRange(now.length))
        }
        val canSubmit = enabled && state.typed != null && StatusRules.canSubmit(shown, current, false, max)
        OutlinedTextField(
            value = field,
            onValueChange = {
                val fitted = StatusRules.fitText(field.text, it.text, max)
                field = if (fitted == it.text) it else TextFieldValue(fitted, TextRange(fitted.length))
                // Each edit reaches the model as it is made. The field shows what the model holds
                // now: a keystroke it refused (a write started) does not stay on screen.
                if (!model.type(fitted)) {
                    val now = model.state.value.typed ?: current.orEmpty()
                    field = TextFieldValue(now, TextRange(now.length))
                }
            },
            enabled = options.canSend && fieldEnabled(state.busy != null),
            readOnly = state.busy != null,
            placeholder = { Text(str(R.string.status_menu_text_placeholder)) },
            supportingText = { Text(tr(text("mobile.status.counter", "n" to field.text.length, "max" to max))) },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { if (canSubmit) model.submitText() }),
            // The typing place stays above the keyboard.
            modifier = Modifier.fillMaxWidth().cursorInView(field).fieldHint(field.text, str(R.string.status_menu_text_placeholder)),
        )
        Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
            // "Set" alone does not say what: its field is another stop.
            val set = tr(text("mobile.preview.named", "label" to str(R.string.later_custom_set), "name" to str(R.string.status_menu_status_text)))
            Button(
                onClick = model::submitText,
                enabled = SubmitRules.enabled(state.busy is StatusWrite.Text && state.typed != null, canSubmit),
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text(str(R.string.later_custom_set), modifier = Modifier.clearAndSetSemantics { contentDescription = set })
            }
        }
    }
    if (!current.isNullOrEmpty()) {
        TextButton(onClick = model::clearText, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(str(R.string.status_menu_clear_text))
        }
    }
}

/** "Clear after": Never, the presets and a date and time of the user's choice (future only); a second tap on a pick takes it back. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ClearChips(core: AppCore, model: OwnStatusModel, pick: ClearPick?, enabled: Boolean) {
    // Survives a rotation and the language's recreation (a date is not private).
    var picking by rememberSaveable { mutableStateOf(false) }
    val formats = rememberRoomFormats()
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        val presets = listOf(
            ClearPick.Never to R.string.quiet_clear_never,
            ClearPick.After(ClearAfter.MIN30) to R.string.quiet_clear_30m,
            ClearPick.After(ClearAfter.HOUR1) to R.string.quiet_clear_1h,
            ClearPick.After(ClearAfter.HOUR4) to R.string.quiet_clear_4h,
            ClearPick.After(ClearAfter.TODAY) to R.string.quiet_clear_today,
            ClearPick.After(ClearAfter.THIS_WEEK) to R.string.quiet_clear_week,
        )
        for ((p, label) in presets) {
            FilterChip(
                selected = pick == p,
                onClick = { model.pickClear(if (pick == p) null else p) },
                label = { Text(str(label)) },
                leadingIcon = chosenCheck(pick == p),
                enabled = enabled,
                modifier = Modifier.heightIn(min = 48.dp),
            )
        }
        val at = pick as? ClearPick.At
        FilterChip(
            selected = at != null,
            onClick = { if (at != null) model.pickClear(null) else picking = true },
            label = {
                Text(
                    if (at != null) {
                        tr(text("quiet.clear_until", "time" to formats.stamp(at.atMs)))
                    } else {
                        str(R.string.later_preset_custom)
                    },
                )
            },
            leadingIcon = chosenCheck(at != null),
            enabled = enabled,
            modifier = Modifier.heightIn(min = 48.dp),
        )
    }
    if (picking) {
        DateTimePicker(
            wallClock = core.wallClock,
            onPicked = { ms ->
                picking = false
                if (ms != null) model.pickClear(ClearPick.At(ms)) else model.pastTime()
            },
            onDismiss = { picking = false },
        )
    }
}

/** A date (today or later), then a time; [onPicked] gets the moment in the device's zone, null when it is not in the future. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DateTimePicker(wallClock: () -> Long, onPicked: (Long?) -> Unit, onDismiss: () -> Unit) {
    val zone = remember { ZoneId.systemDefault() }
    val today = remember { StatusRules.pickerToday(wallClock(), zone) }
    // The date picker counts days at UTC midnight.
    val firstDay = remember { StatusRules.pickerDay(today) }
    val dates = rememberDatePickerState(
        initialSelectedDateMillis = firstDay,
        initialDisplayedMonthMillis = firstDay,
        selectableDates = object : SelectableDates {
            override fun isSelectableDate(utcTimeMillis: Long): Boolean = StatusRules.selectableDay(utcTimeMillis, today)

            override fun isSelectableYear(year: Int): Boolean = year >= today.year
        },
    )
    // The picked day as an epoch day, kept across a rotation.
    var day by rememberSaveable { mutableStateOf<Long?>(null) }
    val chosen = day?.let(java.time.LocalDate::ofEpochDay)
    if (chosen == null) {
        DatePickerDialog(
            onDismissRequest = onDismiss,
            confirmButton = {
                TextButton(
                    onClick = {
                        dates.selectedDateMillis?.let { day = Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate().toEpochDay() }
                    },
                    enabled = dates.selectedDateMillis != null,
                ) { Text(str(R.string.later_custom_set)) }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_cancel)) } },
        ) {
            DatePicker(state = dates, title = { Text(str(R.string.mobile_status_pick_time), modifier = Modifier.padding(16.dp)) })
        }
    } else {
        val start = remember { StatusRules.pickerStartTime(wallClock(), zone) }
        val time = rememberTimePickerState(start.hour, start.minute, is24Hour = LocalIs24.current)
        AlertDialog(
            onDismissRequest = onDismiss,
            title = { Text(str(R.string.mobile_status_pick_time)) },
            text = { TimePicker(state = time) },
            confirmButton = {
                TextButton(onClick = { onPicked(StatusRules.customAt(chosen, LocalTime.of(time.hour, time.minute), zone, wallClock())) }) {
                    Text(str(R.string.later_custom_set))
                }
            },
            dismissButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_cancel)) } },
        )
    }
}

/** A presence to pick: a radio button, its dot and label; [selected] only from the facade's `chosen`. */
@Composable
private fun ChoiceRow(label: String, selected: Boolean, enabled: Boolean, dot: PresenceStatus, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .selectable(selected = selected, enabled = enabled, role = Role.RadioButton, onClick = onClick)
            .padding(vertical = 4.dp),
    ) {
        RadioButton(selected = selected, onClick = null, enabled = enabled)
        Spacer(Modifier.width(12.dp))
        Dot(dot)
        Spacer(Modifier.width(12.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}

/** A custom status (its presence in words under it, as the dot says only by its colour) or a recent text: a tap sets it. */
@Composable
private fun PlainRow(label: String, enabled: Boolean, dot: PresenceStatus?, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { if (!enabled) disabled() }
            .padding(vertical = 4.dp),
    ) {
        if (dot != null) {
            Dot(dot)
            Spacer(Modifier.width(12.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(
                label,
                style = MaterialTheme.typography.bodyLarge,
                color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (dot != null) Text(tr(StatusRules.labelKey(dot)), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun Dot(status: PresenceStatus) {
    Box(Modifier.size(12.dp).clip(CircleShape).background(presenceColor(status)))
}

@Composable
private fun Caption(label: String) {
    Text(
        label,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 8.dp).semantics { heading() },
    )
}

@Composable
private fun Quiet(label: String) {
    Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** How the last write ended: an error in the error colour, announced when it appears and brought into view. */
@Composable
private fun Said(state: OwnStatusState) {
    val said = state.said ?: return
    Text(
        tr(said.text),
        style = MaterialTheme.typography.bodyMedium,
        color = if (said.error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.intoViewWhen(said).semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** The write under way, announced when it starts. */
@Composable
private fun Busy() {
    Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.mobile_status_saving)) }
}
