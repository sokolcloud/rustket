package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.RoomSettingsForm
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SettingsAsk
import io.github.sokolcloud.rustket.app.SettingsRules
import io.github.sokolcloud.rustket.app.TextLimits

/**
 * The room's settings form ([io.github.sokolcloud.rustket.app.PanelKind.EDIT]): the name, the
 * topic, the announcement and the description as text fields (each text exactly as the room holds
 * it, sent exactly as left; typing and pasting stop at the facade's limits), the type and the switches the record carries, each locked one shown
 * and not editable; Save while something differs; the last outcome's sentence above Save (a
 * refusal of the name also under its field). Back with unsaved edits asks first ([AppCore.backFrom]).
 */
@Composable
fun SettingsScreen(core: AppCore, screen: Screen.Panel, form: RoomSettingsForm, padding: PaddingValues) {
    val state by form.state.collectAsStateWithLifecycle()
    val record = state.record
    val values = state.values
    if (record == null || values == null) {
        ScreenColumn(padding) {
            val e = state.loadError
            if (e == null) {
                Box48 { LoadingRing() }
            } else {
                ErrorLine(tr(e))
                TextButton(onClick = form::load, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.login_retry)) }
            }
        }
        // A restored form asks "Discard changes?" also before its record is back.
        Question(core, screen, form, state.asking)
        return
    }
    val locks = record.locks
    val open = !state.busy && !state.saved
    val lockedText = str(R.string.mobile_settings_locked)
    ScreenColumn(padding) {
        // The fields' own state, so that typing never waits for a flow; the form keeps them and
        // gives them new values ([generation]) after a read or a save. What the field holds goes
        // to the form as it is: nothing trimmed or reworked here; an edit that would pass the
        // facade's limit keeps only what fits of what it put in ([TextLimits.fit]), so that the
        // field never shows more than Save sends and the rest of the text is never cut.
        var name by remember(form, state.generation) { mutableStateOf(values.name) }
        val refused = state.nameLine?.let { tr(it) }
        OutlinedTextField(
            value = name,
            onValueChange = {
                name = TextLimits.fit(name, it, SettingsRules.MAX_NAME)
                form.name(name)
            },
            label = { Text(str(R.string.room_panel_name)) },
            singleLine = true,
            enabled = open && !locks.name,
            isError = refused != null,
            supportingText = refused?.let { l -> { Text(l) } },
            trailingIcon = lockIcon(locks.name),
            modifier = Modifier.fillMaxWidth().wholeInView().semantics { if (locks.name) stateDescription = lockedText }.fieldError(refused, answer = true),
        )
        RoomTextField(str(R.string.room_panel_topic), values.topic, state.generation, form, open, locks.topic, lockedText, form::topic)
        RoomTextField(str(R.string.room_panel_announcement), values.announcement, state.generation, form, open, locks.announcement, lockedText, form::announcement)
        RoomTextField(str(R.string.room_panel_description), values.description, state.generation, form, open, locks.description, lockedText, form::description)
        SettingSwitch(str(R.string.room_panel_private), str(R.string.room_panel_private_hint), values.private, open, locks.private, lockedText, form::private)
        SettingSwitch(str(R.string.room_panel_read_only), str(R.string.room_panel_read_only_hint), values.readOnly, open, locks.readOnly, lockedText, form::readOnly)
        if (SettingsRules.reactShown(values)) {
            SettingSwitch(str(R.string.room_panel_react_when_read_only), null, values.reactWhenReadOnly, open, locks.reactWhenReadOnly, lockedText, form::reactWhenReadOnly)
        }
        SettingSwitch(str(R.string.room_panel_hide_system_messages), null, values.hideSystemMessages, open, locks.hideSystemMessages, lockedText, form::hideSystemMessages)
        // The one voice of a refused name too: its field may be off screen.
        val above = SettingsRules.aboveSave(state)
        // One block: what a Save answered pushes the button down, and both come into view.
        Column(Modifier.intoViewWhen(above?.text), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            above?.let { l ->
                if (l.error) {
                    ErrorLine(tr(l.text), live = false, modifier = Modifier.readerAnswer(l, tr(l.text)))
                } else {
                    Text(tr(l.text), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                }
            }
            // Beside the refusal: the server saved the fields before the one it refused.
            if (state.partlySaved) {
                Text(str(R.string.mobile_settings_partly_saved), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
            SubmitButton(
                label = str(R.string.room_panel_save),
                busyLabel = str(R.string.mobile_settings_saving),
                busy = state.busy,
                enabled = SettingsRules.offersSave(state),
                onClick = form::save,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
    Question(core, screen, form, state.asking)
}

/** The form's question on screen: the type change's, or "Discard changes?". */
@Composable
private fun Question(core: AppCore, screen: Screen.Panel, form: RoomSettingsForm, asking: SettingsAsk?) {
    when (asking) {
        SettingsAsk.MAKE_PRIVATE, SettingsAsk.MAKE_PUBLIC -> {
            val private = asking == SettingsAsk.MAKE_PRIVATE
            AlertDialog(
                onDismissRequest = { form.confirm(false) },
                title = { Text(str(if (private) R.string.mobile_settings_make_private else R.string.mobile_settings_make_public)) },
                text = {
                    DialogText { Text(str(if (private) R.string.mobile_settings_make_private_body else R.string.mobile_settings_make_public_body)) }
                },
                confirmButton = {
                    QuestionYes(asking, onClick = { form.confirm(true) }) {
                        Text(
                            str(if (private) R.string.mobile_settings_make_private_button else R.string.mobile_settings_make_public_button),
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                },
                dismissButton = { TextButton(onClick = { form.confirm(false) }) { Text(str(R.string.room_panel_cancel)) } },
            )
        }
        SettingsAsk.DISCARD -> DiscardQuestion(str(R.string.mobile_settings_unsaved)) { core.answerDiscard(screen, it) }
        null -> {}
    }
}

/** Asked before a form over a room closes with what was written in it: [words], and [answer] whether it goes. */
@Composable
internal fun DiscardQuestion(words: String, answer: (Boolean) -> Unit) = AlertDialog(
    onDismissRequest = { answer(false) },
    title = { Text(str(R.string.admin_unsaved_title)) },
    text = { DialogText { Text(words) } },
    confirmButton = {
        QuestionYes(words, onClick = { answer(true) }) { Text(str(R.string.admin_discard), color = MaterialTheme.colorScheme.error) }
    },
    dismissButton = {
        TextButton(onClick = { answer(false) }) { Text(str(R.string.mobile_composer_keep_editing)) }
    },
)

@Composable
private fun Box48(content: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 96.dp), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) { content() }
}

/** The lock mark of a field the user may not change. */
private fun lockIcon(locked: Boolean): (@Composable () -> Unit)? =
    if (locked) ({ Icon(AppIcons.Locked, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant) }) else null

/**
 * A room's text: several lines, the record's text put in as it is and what the user leaves sent as
 * it is (no single-line field: line breaks, tabs, indentation and blank lines stay).
 */
@Composable
private fun RoomTextField(
    label: String,
    value: String,
    generation: Int,
    form: RoomSettingsForm,
    open: Boolean,
    locked: Boolean,
    lockedText: String,
    onChange: (String) -> Unit,
) {
    var text by remember(form, generation) { mutableStateOf(value) }
    OutlinedTextField(
        value = text,
        onValueChange = {
            // Kept within the facade's limit here too (only what the edit put in is cut): the field
            // shows exactly what Save sends.
            text = TextLimits.fit(text, it, SettingsRules.MAX_TEXT)
            onChange(text)
        },
        label = { Text(label) },
        enabled = open && !locked,
        minLines = 2,
        maxLines = 8,
        trailingIcon = lockIcon(locked),
        modifier = Modifier.fillMaxWidth().wholeInView().tabLeaves().semantics { if (locked) stateDescription = lockedText },
    )
}

/** A switch of a room's settings; not [open]: disabled, [locked]: with its lock mark. */
@Composable
internal fun SettingSwitch(label: String, help: String?, checked: Boolean, open: Boolean, locked: Boolean = false, lockedText: String = "", onChange: (Boolean) -> Unit) {
    val enabled = open && !locked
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
            help?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Spacer(Modifier.width(16.dp))
        if (locked) {
            // Read out with the row (its on or off stays the switch's own state).
            Icon(AppIcons.Locked, contentDescription = lockedText, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.width(8.dp))
        }
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}
