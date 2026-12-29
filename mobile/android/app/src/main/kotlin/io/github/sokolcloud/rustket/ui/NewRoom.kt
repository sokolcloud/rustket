package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.FormRules
import io.github.sokolcloud.rustket.app.NameState
import io.github.sokolcloud.rustket.app.NewKind
import io.github.sokolcloud.rustket.app.NewRules
import io.github.sokolcloud.rustket.app.NewScreen
import io.github.sokolcloud.rustket.app.PeoplePicker
import io.github.sokolcloud.rustket.app.PickRow
import io.github.sokolcloud.rustket.app.PickerItem
import io.github.sokolcloud.rustket.app.PickerLines
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.ffi.RoomKind

/** The room list's "new" button (drawn only while the abilities allow an entry). */
@Composable
internal fun NewButton(onClick: () -> Unit) {
    FloatingActionButton(onClick = onClick) {
        Icon(AppIcons.Add, contentDescription = str(R.string.sidebar_create))
    }
}

/** The entries of the "new" button: those the abilities allow ([NewRules.entries]). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NewSheet(entries: List<NewKind>, onPick: (NewKind) -> Unit, onDismiss: () -> Unit) {
    // No title is drawn: its name is the button's that opened it.
    val title = str(R.string.sidebar_create)
    AppSheet(onDismissRequest = onDismiss, modifier = Modifier.sheetTitle(title), sheetState = rememberSheetState(skipPartiallyExpanded = true)) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .sheetSides()
                .padding(bottom = 16.dp),
        ) {
            for (kind in entries) {
                val icon = when (kind) {
                    NewKind.DIRECT -> RoomKind.Direct
                    NewKind.CHANNEL -> RoomKind.Channel
                    NewKind.PRIVATE -> RoomKind.Private
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button) { onPick(kind) }
                        .heightIn(min = 56.dp)
                        .padding(horizontal = 24.dp, vertical = 8.dp),
                ) {
                    Icon(AppIcons.kind(RowRules.kind(icon)), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Spacer(Modifier.width(16.dp))
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(tr(NewRules.title(kind)), style = MaterialTheme.typography.bodyLarge)
                        Text(
                            tr(NewRules.help(kind)),
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

/** "New direct message": the people picker, then Start, which opens the room in this screen's place. */
@Composable
fun NewDirectScreen(core: AppCore, serverId: String, screen: NewScreen.Direct, padding: PaddingValues) {
    val chosen by screen.picker.chosen.collectAsStateWithLifecycle()
    ScreenColumn(padding) {
        Text(
            tr(NewRules.help(NewKind.DIRECT)),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        PeoplePickerPart(core, serverId, screen.picker, str(R.string.create_room_dm_users), enabled = true)
        Button(
            onClick = core::startDirect,
            enabled = chosen.isNotEmpty(),
            modifier = Modifier.fillMaxWidth(),
        ) { Text(str(R.string.mobile_new_start)) }
    }
}

/** The form of a new channel or private group. */
@Composable
fun NewRoomScreen(core: AppCore, serverId: String, screen: NewScreen.Room, padding: PaddingValues) {
    val form = screen.form
    val state by form.state.collectAsStateWithLifecycle()
    val enabled = !state.busy
    ScreenColumn(padding) {
        Text(
            tr(NewRules.help(screen.key.kind)),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        // The fields' own state, so that typing never waits for a flow; the form keeps them.
        var name by remember(form) { mutableStateOf(state.name) }
        val nameField = rememberFieldPlace()
        val nameLine = FormRules.nameLine(state.nameState)?.let { tr(it) }
        val refused = nameLine?.takeIf { FormRules.nameBad(state.nameState) }
        val checking = state.nameState is NameState.Checking
        val checkingText = str(R.string.mobile_new_checking)
        OutlinedTextField(
            value = name,
            onValueChange = {
                if (!state.busy) {
                    name = TextLimits.fit(name, it, FormRules.MAX_NAME)
                    form.name(name)
                }
            },
            label = { Text(str(R.string.create_room_name)) },
            placeholder = { Text(str(R.string.create_room_name_placeholder)) },
            singleLine = true,
            enabled = fieldEnabled(state.busy),
            readOnly = fieldReadOnly(state.busy),
            isError = FormRules.nameBad(state.nameState),
            supportingText = when {
                checking -> ({ Text(checkingText) })
                refused != null -> ({ FieldErrorLine(refused, answer = null) })
                nameLine != null -> ({ Text(nameLine) })
                else -> null
            },
            trailingIcon = if (checking) ({ CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp) }) else null,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
            modifier = Modifier.fillMaxWidth().then(nameField.here).wholeInView().fieldError(refused, answer = false),
        )
        val failed = state.nameState as? NameState.Failed
        // Goes as the members' below ([PeoplePickerPart]).
        val retry = nameField.goingButton(failed?.canRetry == true, form::retryCheck)
        if (failed != null) {
            TextButton(onClick = retry.onClick, enabled = failed.canRetry, modifier = retry.modifier) { Text(str(R.string.login_retry)) }
        }
        var topic by remember(form) { mutableStateOf(state.topic) }
        OutlinedTextField(
            value = topic,
            onValueChange = {
                if (!state.busy) {
                    topic = TextLimits.fit(topic, it, FormRules.MAX_TOPIC)
                    form.topic(topic)
                }
            },
            label = { Text(str(R.string.create_room_topic)) },
            placeholder = { Text(str(R.string.create_room_topic_placeholder)) },
            enabled = fieldEnabled(state.busy),
            readOnly = fieldReadOnly(state.busy),
            maxLines = 4,
            modifier = Modifier.fillMaxWidth().wholeInView().tabLeaves(),
        )
        PeoplePickerPart(core, serverId, form.members, str(R.string.create_room_members), enabled)
        SwitchWithHelp(
            str(R.string.create_room_read_only),
            str(R.string.create_room_read_only_help),
            state.readOnly,
            enabled = enabled && !state.broadcast,
            onChange = form::readOnly,
        )
        SwitchWithHelp(
            str(R.string.create_room_broadcast),
            str(R.string.create_room_broadcast_help),
            state.broadcast,
            enabled = enabled,
            onChange = form::broadcast,
        )
        // A private group's "Encrypted", where the facade offers it (on and locked where forced).
        FormRules.encryptSwitch(form.isPrivate, state.abilities, state.encrypted)?.let { sw ->
            SwitchWithHelp(
                str(R.string.room_panel_encrypted),
                tr(FormRules.encryptHelp(sw)),
                sw.on,
                enabled = enabled && !sw.locked,
                onChange = form::encrypted,
            )
        }
        state.error?.let { ErrorLine(tr(it)) }
        SubmitButton(
            label = str(R.string.create_room_create),
            busyLabel = str(R.string.mobile_new_creating),
            busy = state.busy,
            enabled = FormRules.canCreate(state),
            onClick = form::create,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun SwitchWithHelp(label: String, help: String, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onChange)
            .heightIn(min = 48.dp)
            .padding(vertical = 4.dp),
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, style = MaterialTheme.typography.bodyLarge)
            Text(help, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Spacer(Modifier.width(16.dp))
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

/**
 * The people picker: the chosen people as chips (each with its remove button), a search field
 * over people, and the people found for the text on screen ([PickerLines]). [chipsMaxHeight]:
 * the chips' wrapping rows scroll within this height (many chips keep the field in reach).
 */
@Composable
internal fun ColumnScope.PeoplePickerPart(
    core: AppCore,
    serverId: String,
    picker: PeoplePicker,
    title: String,
    enabled: Boolean,
    chipsMaxHeight: Dp = Dp.Unspecified,
) {
    val chosen by picker.chosen.collectAsStateWithLifecycle()
    val find by picker.search.state.collectAsStateWithLifecycle()
    Text(title, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(top = 4.dp))
    if (chosen.isNotEmpty()) {
        val bounded = if (chipsMaxHeight == Dp.Unspecified) Modifier else Modifier.heightIn(max = chipsMaxHeight).verticalScroll(rememberScrollState())
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth().then(bounded)) {
            for (person in chosen) {
                val remove = str(R.string.mobile_new_remove, person.title)
                // Not a selected chip: "Remove Alice" would be read as selected.
                AssistChip(
                    onClick = { picker.remove(person.username) },
                    enabled = enabled,
                    label = { Text(person.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    trailingIcon = { Icon(AppIcons.Close, contentDescription = null, modifier = Modifier.size(18.dp)) },
                    colors = AssistChipDefaults.assistChipColors(
                        containerColor = MaterialTheme.colorScheme.secondaryContainer,
                        labelColor = MaterialTheme.colorScheme.onSecondaryContainer,
                        trailingIconContentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                        disabledContainerColor = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.12f),
                    ),
                    border = null,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = remove },
                )
            }
        }
    }
    val full = chosen.size >= picker.max
    if (full) {
        Text(
            str(R.string.mobile_new_full),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
    var typed by remember(picker) { mutableStateOf(picker.typed.value) }
    val field = rememberFieldPlace()
    OutlinedTextField(
        value = typed,
        onValueChange = {
            if (enabled) {
                typed = TextLimits.cut(it, NewRules.MAX_PICKER_TEXT)
                picker.type(typed)
            }
        },
        label = { Text(str(R.string.create_room_members_placeholder)) },
        singleLine = true,
        enabled = fieldEnabled(!enabled),
        readOnly = fieldReadOnly(!enabled),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        modifier = Modifier.fillMaxWidth().then(field.here),
    )
    val lines = remember(find, typed, chosen) { PickerLines.of(find, typed, chosen, picker.me()) }
    // "Retry" goes while the server is asked again: the focus and a screen reader to the field, not to Back, which closes the form.
    val retry = field.goingButton(lines.any { it is PickerItem.Partial && it.canRetry }, picker::retry)
    Column(modifier = Modifier.fillMaxWidth()) {
        for (line in lines) {
            when (line) {
                is PickerItem.Person -> PickLine(core, serverId, line.row, enabled = enabled && (line.row.chosen || !full)) {
                    picker.toggle(line.row.person)
                }
                PickerItem.Asking -> FindAsking()
                is PickerItem.Partial -> FindPartial(line.canRetry, retry.modifier, retry.onClick)
                PickerItem.Nothing -> FindNothing()
            }
        }
    }
}

/** A person the picker offers: a tap chooses them, or takes a chosen one back. */
@Composable
private fun PickLine(core: AppCore, serverId: String, row: PickRow, enabled: Boolean, onToggle: () -> Unit) {
    val presence = row.status?.let { tr(RowRules.presenceText(it)) }
    val chosenText = str(R.string.mobile_new_chosen)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { if (row.chosen) stateDescription = chosenText }
            .toggleable(value = row.chosen, enabled = enabled, role = Role.Checkbox) { onToggle() }
            .heightIn(min = 48.dp)
            .padding(vertical = 6.dp),
    ) {
        Avatar(serverId, row.avatarUrl, row.person.title, RowRules.kind(RoomKind.Direct), 40.dp, core.clock, row.status, presence)
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(row.person.title, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                "@${row.person.username}",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (row.chosen) {
            Icon(AppIcons.Check, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
        }
    }
}
