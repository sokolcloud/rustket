package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ConfirmGate
import io.github.sokolcloud.rustket.app.CredentialRules
import io.github.sokolcloud.rustket.app.DeleteModel
import io.github.sokolcloud.rustket.app.DeleteRules
import io.github.sokolcloud.rustket.app.DeletionState
import io.github.sokolcloud.rustket.app.InputKind
import io.github.sokolcloud.rustket.app.OwnerRooms
import io.github.sokolcloud.rustket.app.SubmitRules

/**
 * The sheet that deletes the own account ([DeleteModel]), over the profile screen: the current
 * password, or the user name of a person without one, then "Delete account"; the last owner of
 * rooms reads which ones change hands or go, and confirms again with a button of its own that
 * waits. Names the server and the user. Only the buttons delete: the keyboard's "Done" closes the
 * keyboard.
 *
 * A secret's sheet as [CredentialSheet]: a secure window; what is typed is held by the model only
 * and the field's own state is remembered, never saved; a trip to the background empties a
 * password and hides its field again, which a line says.
 *
 * For a screen reader and the keyboard: the texts above the field are one stop that the arrow keys
 * scroll; the warning is said once, whole; where the field gives way to it the keyboard goes to
 * the texts when they scroll, else to "Cancel", never to "Delete anyway"; back again to the field.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DeleteAccountSheet(core: AppCore, entry: AccountEntry) {
    val model = entry.deletion
    val s by model.state.collectAsStateWithLifecycle()
    // The profile screen's one write slot: another write under way holds the deletion back.
    val screen by entry.profile.state.collectAsStateWithLifecycle()
    if (!s.open) return
    // Over a typed text only a button and Back close it, as the report's sheet.
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || DeleteRules.closesByGesture(model.state.value) },
    )
    AppSheet(
        onDismissRequest = { if (DeleteRules.closesByGesture(model.state.value)) core.closeDeletion(entry.serverId) },
        modifier = Modifier.sheetTitle(str(R.string.legal_delete_title)),
        sheetState = sheet,
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        SheetStays(sheet, !DeleteRules.closesByGesture(s), onBack = { core.closeDeletion(entry.serverId) })
        val scroll = rememberScrollState()
        // A sheet longer than the screen (a large font) shows the warning from its start.
        val warned = s.owner != null
        LaunchedEffect(warned) { if (warned) scroll.scrollTo(0) }
        val off = DeleteRules.switchedOff(s, screen)
        val texts = remember { FocusRequester() }
        val field = remember { FocusRequester() }
        val cancel = remember { FocusRequester() }
        val fieldStop = rememberReaderStop()
        val errorStop = rememberReaderStop()
        Column(
            Modifier
                .focusGoesOn(listOf(off, warned, screen.profile == null, screen.readFailure == null, s.confirm), field = fieldStop.takeUnless { off || warned }) {
                    when {
                        off -> cancel.requestFocus()
                        !warned -> field.requestFocus()
                        scroll.maxValue > 0 -> texts.requestFocus()
                        else -> cancel.requestFocus()
                    }
                }
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(scroll)
                .sheetSides()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val rooms = s.owner
            Column(Modifier.focusRequester(texts).keyScroll(scroll) { scroll.viewportSize }, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(str(R.string.legal_delete_title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                // Which account: a person may have one of the same name on two servers.
                Text(str(R.string.mobile_confirm_server, entry.info.url), style = MaterialTheme.typography.bodyMedium)
                screen.profile?.username?.let { Text(str(R.string.mobile_confirm_username, it), style = MaterialTheme.typography.bodyMedium) }
                if (!off) {
                    Quiet(str(R.string.legal_delete_help))
                    if (rooms != null) OwnerWarning(rooms)
                }
            }
            if (off) {
                ErrorLine(str(R.string.legal_delete_not_allowed))
                // Nothing to go back to: also over a warning, which is not on screen now, one tap closes.
                Buttons(s, cancel, onCancel = model::close) {}
                return@Column
            }
            if (rooms == null && s.cleared && !s.sending) ClearedLine()
            if (rooms == null) ConfirmField(model, s, field, fieldStop, errorStop)
            s.said?.let { Box(Modifier.intoViewWhen(it)) { ErrorLine(tr(it)) } }
            if (s.sending) Progress(str(R.string.mobile_delete_running), live = true)
            // Never off without a reason on screen, as the credentials' sheet.
            DeleteRules.heldBack(s, screen)?.let { why ->
                Quiet(tr(why))
                if (screen.profile == null && screen.readFailure != null) {
                    // Goes away with its tap: the keyboard goes on to the field (above).
                    TextButton(onClick = entry.profile::retryRead, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(str(R.string.login_retry))
                    }
                }
            }
            val canSubmit = DeleteRules.canSubmit(s, entry.profile.takesATap(screen))
            // Two buttons, not one with two texts: a second tap on the first never agrees to the warning.
            if (rooms == null) {
                Buttons(s, cancel, onCancel = model::cancel) {
                    // A refusal that emptied the password turns the button off: on to the field.
                    DeleteButton(str(R.string.legal_delete_confirm), s.sending, canSubmit, field = if (s.error != null) errorStop else fieldStop, lost = { field.requestFocus() }) { model.submit(relinquish = false) }
                }
            } else {
                val gate = remember { ConfirmGate() }
                val now = gateClock(gate, s.visit.toULong(), core.clock)
                // Above "Cancel", at the start: "Delete account" was at the end of the last line, and
                // a person who goes on tapping there must not agree to a warning not read. In a sheet
                // longer than the screen the two can still meet: each touch here starts the wait again.
                Column(Modifier.fillMaxWidth().touchesRestart(gate, core.clock), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    DeleteButton(
                        str(R.string.legal_delete_anyway),
                        s.sending,
                        canSubmit && gate.acceptEnabled(s.visit.toULong(), now),
                        lost = { cancel.requestFocus() },
                    ) {
                        if (gate.acceptEnabled(s.visit.toULong(), core.clock())) model.submit(relinquish = true)
                    }
                    CancelButton(s, cancel, onClick = model::cancel)
                }
            }
        }
    }
}

/** What happens to the rooms the person is the last owner of; said when it takes the field's place, as one text. */
@Composable
private fun OwnerWarning(rooms: OwnerRooms) {
    Column(
        Modifier.fillMaxWidth().semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (line in DeleteRules.ownerLines(rooms)) Text(tr(line), style = MaterialTheme.typography.bodyMedium)
    }
}

/** "Cancel" and "Delete account" ([delete]). At a large font they wrap, with a gap between them. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Buttons(s: DeletionState, cancel: FocusRequester, onCancel: () -> Unit, delete: @Composable () -> Unit) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        CancelButton(s, cancel, onCancel)
        delete()
    }
}

/** A deletion on its way cannot be cancelled; Back and a drag still close the sheet. */
@Composable
private fun CancelButton(s: DeletionState, focus: FocusRequester, onClick: () -> Unit) {
    TextButton(onClick = onClick, enabled = !s.sending, modifier = Modifier.focusRequester(focus).heightIn(min = 48.dp)) { Text(str(R.string.app_cancel)) }
}

/**
 * While the deletion runs ([busy]) it stays enabled, which keeps the keyboard's focus, and takes no
 * tap: the line above says what runs. [lost]: it is turned off with the focus in it, [field] as in [focusGoesOn].
 */
@Composable
private fun DeleteButton(label: String, busy: Boolean, enabled: Boolean, field: ReaderStop? = null, lost: () -> Unit, onClick: () -> Unit) {
    Button(
        onClick = { if (SubmitRules.takesTap(busy, enabled)) onClick() },
        enabled = SubmitRules.enabled(busy, enabled),
        colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error, contentColor = MaterialTheme.colorScheme.onError),
        modifier = Modifier.heightIn(min = 48.dp).focusGoesOn(SubmitRules.enabled(busy, enabled), field = field, lost = lost),
    ) {
        Text(label)
    }
}

/**
 * The one field: the current password (a secure field, as the credentials sheet's) or the user
 * name (a plain one). The model holds the text and its value wins, as there.
 */
@Composable
private fun ConfirmField(model: DeleteModel, s: DeletionState, focus: FocusRequester, stop: ReaderStop, errorStop: ReaderStop) {
    val confirm = s.confirm
    // Another text asked for ([DeleteRules.confirmBy]) is another field: empty and hidden.
    val state = remember(s.visit, s.confirm, s.hidden) { TextFieldState(s.secret) }
    var shown by remember(s.visit, s.confirm, s.hidden) { mutableStateOf(false) }
    // The model's own changes (a wrong password emptied): its text as it is when this runs.
    LaunchedEffect(state, s.secret) {
        val now = model.state.value.secret
        if (state.text.toString() != now) state.setTextAndPlaceCursorAtEnd(now)
    }
    // Each edit reaches the model before the field shows it: refused, it is undone; cut, the field shows the cut.
    val input = remember(s.visit, s.confirm, s.hidden) {
        InputTransformation {
            val typed = asCharSequence().toString()
            if (!model.type(typed, confirm)) {
                revertAllChanges()
            } else {
                val held = model.state.value.secret
                if (held != typed) replace(0, length, held)
            }
        }
    }
    val label = tr(DeleteRules.fieldLabel(s.confirm))
    val error = s.error?.let { tr(it) }
    val supporting: (@Composable () -> Unit)? = error?.let { { FieldErrorLine(it, s.error, errorStop) } }
    val base = Modifier.fillMaxWidth().focusRequester(focus).readerStop(stop).fieldError(error, answer = true)
    val secure = DeleteRules.secure(s.confirm)
    val options = KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        keyboardType = if (secure) KeyboardType.Password else KeyboardType.Text,
        imeAction = ImeAction.Done,
    )
    if (secure) {
        val hint = ContentType(CredentialRules.autofillHint(InputKind.CURRENT_PASSWORD))
        OutlinedSecureTextField(
            state = state,
            modifier = base.semantics { contentType = hint }.secretText(state, hidden = !shown),
            enabled = fieldEnabled(s.sending),
            label = { Text(label) },
            trailingIcon = { ShowToggle(shown) { shown = it } },
            supportingText = supporting,
            isError = error != null,
            inputTransformation = input,
            textObfuscationMode = if (shown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
            keyboardOptions = options,
        )
    } else {
        OutlinedTextField(
            state = state,
            modifier = base,
            enabled = fieldEnabled(s.sending),
            label = { Text(label) },
            supportingText = supporting,
            isError = error != null,
            inputTransformation = input,
            lineLimits = TextFieldLineLimits.SingleLine,
            keyboardOptions = options,
        )
    }
}

@Composable
private fun Quiet(label: String) {
    Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
