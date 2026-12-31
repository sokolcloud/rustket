package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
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
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CodeStep
import io.github.sokolcloud.rustket.app.CredentialField
import io.github.sokolcloud.rustket.app.CredentialKind
import io.github.sokolcloud.rustket.app.CredentialModel
import io.github.sokolcloud.rustket.app.CredentialRules
import io.github.sokolcloud.rustket.app.CredentialState
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.Keys
import io.github.sokolcloud.rustket.app.ProfileState
import io.github.sokolcloud.rustket.app.RuleLine
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnProfile

/**
 * The sheet that changes the own password or e-mail address ([CredentialModel]), over the profile
 * screen. A password: "New password" and "Confirm new password" (hidden, each with a show
 * toggle), the server's rules under them, each marked met or not by the facade's check (absent
 * while the policy is not known: the server checks then), and the line that other devices are
 * signed out. An address: "New e-mail" with the line that it must be verified. Then (an
 * e-mailed code first: [CredentialRules.codeFirst]) the second factor the change needs: the current password, an authenticator code, or an e-mailed code that
 * only the person's tap asks for ("Send code", "Send a new code"). One change per tap.
 *
 * A secure window (no screenshot, no Recents thumbnail), as the invite link's sheet. What is
 * typed is held by the model only (in memory: kept over a rotation, gone after a process death);
 * the fields' own states are remembered, never saved. A trip to the background empties the secret
 * fields, which a line says, and hides them again; the sheet stays. The password, confirmation and current
 * password fields are secure fields, which offer no copy or cut; a code and the address are
 * plain fields (a code as on the login screen), each with its own autofill hint.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CredentialSheet(core: AppCore, entry: AccountEntry) {
    val model = entry.credentials
    val s by model.state.collectAsStateWithLifecycle()
    // The profile screen's one write slot: a save or an avatar write under way holds the change back.
    val screen by entry.profile.state.collectAsStateWithLifecycle()
    val kind = s.kind ?: return
    // "Retry" reads again what could not be read: the sheet's profile, the screen's, or both.
    val retry = {
        model.retryRead()
        entry.profile.retryRead()
    }
    val title = str(
        when (kind) {
            CredentialKind.PASSWORD -> R.string.mobile_profile_change_password
            CredentialKind.EMAIL -> R.string.mobile_profile_change_email
            CredentialKind.ENCRYPTION_RESET -> R.string.e2e_account_reset_title
        },
    )
    // Over a typed text only a button and Back close it, as the report's sheet.
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || CredentialRules.closesByGesture(model.state.value) },
    )
    val close = { core.closeCredentials(entry.serverId) }
    AppSheet(
        onDismissRequest = { if (CredentialRules.closesByGesture(model.state.value)) close() },
        modifier = Modifier.sheetTitle(title),
        sheetState = sheet,
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        SheetStays(sheet, !CredentialRules.closesByGesture(s), onBack = close)
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .sheetSides()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                title,
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.semantics { heading() },
            )
            val profile = s.profile
            when {
                profile != null -> SheetBody(model, s, kind, profile, screen, CredentialRules.canSubmit(s, entry.profile.takesATap(screen)), retry)
                s.readFailure != null -> ReadFailure(s.readFailure!!, s.loading, retry)
                else -> LoadingBar(Modifier.fillMaxWidth().padding(vertical = 16.dp))
            }
            // Always there: also where the form gave way to a line, over what was typed before.
            TextButton(onClick = close, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(str(R.string.app_cancel)) }
        }
    }
}

/** The profile could not be read: why, and "Retry". */
@Composable
private fun ReadFailure(why: LocalizedText, loading: Boolean, retry: () -> Unit) {
    ErrorLine(tr(why))
    TextButton(onClick = retry, enabled = !loading, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.login_retry)) }
}

@Composable
private fun SheetBody(model: CredentialModel, s: CredentialState, kind: CredentialKind, profile: OwnProfile, screen: ProfileState, canSubmit: Boolean, retry: () -> Unit) {
    if (CredentialRules.rights(profile, kind) != FieldState.EDITABLE) {
        Quiet(tr(CredentialRules.lockedText(profile, kind)))
        return
    }
    val factor = s.factor
    val submit = { if (canSubmit) model.submit() }
    // The keyboard's Done where the button is off: a rule not met is said at its field.
    val done = { if (canSubmit) model.submit() else model.sayUnmet() }
    val ime = { field: CredentialField -> if (CredentialRules.lastField(kind, factor) == field) ImeAction.Done else ImeAction.Next }
    val codeFirst = CredentialRules.codeFirst(kind, factor)
    val proof = remember { FocusRequester() }
    val proofStop = rememberReaderStop()
    val errorStop = rememberReaderStop()
    if (s.cleared && !s.sending) ClearedLine()
    if (codeFirst) Proof(model, s, profile, proof, proofStop, errorStop, ime(CredentialField.PROOF), done)
    when (kind) {
        CredentialKind.PASSWORD -> {
            Input(model, s, CredentialField.NEW_PASSWORD, str(R.string.account_new_password), ime(CredentialField.NEW_PASSWORD), done, errorStop)
            Input(model, s, CredentialField.CONFIRM, str(R.string.account_confirm_password), ime(CredentialField.CONFIRM), done, errorStop)
            Rules(CredentialRules.rules(s.policy, s.check))
        }
        CredentialKind.EMAIL -> {
            Input(model, s, CredentialField.ADDRESS, str(R.string.mobile_profile_new_email), ime(CredentialField.ADDRESS), done, errorStop)
            Quiet(str(R.string.account_email_change_hint))
        }
        // The warning was confirmed before: only its last sentence, above the second factor.
        CredentialKind.ENCRYPTION_RESET -> Text(str(R.string.e2e_account_reset_confirm), style = MaterialTheme.typography.bodyMedium)
    }
    if (!codeFirst) Proof(model, s, profile, proof, proofStop, errorStop, ime(CredentialField.PROOF), done)
    if (s.again) ErrorLine(str(R.string.mobile_refusal_second_factor_required))
    if (kind == CredentialKind.PASSWORD) Text(str(R.string.mobile_profile_password_signs_out), style = MaterialTheme.typography.bodyMedium)
    s.said?.let { ErrorLine(tr(it)) }
    s.maybe?.let { ErrorLine(tr(it)) }
    if (s.sending) {
        Busy(
            str(
                when (kind) {
                    CredentialKind.PASSWORD -> R.string.mobile_profile_changing_password
                    CredentialKind.EMAIL -> R.string.mobile_profile_changing_email
                    CredentialKind.ENCRYPTION_RESET -> R.string.mobile_e2e_resetting
                },
            ),
        )
    }
    // Why the button is off though the form may be complete: never off without a reason on screen.
    // A failed read (the sheet's or the screen's) with "Retry"; any other reason as a quiet line.
    CredentialRules.heldBack(s, screen)?.let { why ->
        if (CredentialRules.retries(s, screen)) ReadFailure(why, s.loading || screen.loading, retry) else Quiet(tr(why))
    }
    val reset = kind == CredentialKind.ENCRYPTION_RESET
    val on = SubmitRules.enabled(s.sending, canSubmit)
    val onSubmit = remember { HasFocus() }
    // At once: a second Enter on the sheet's handle would close it with all that was typed.
    FocusGoesAtOnce(on, onSubmit) { proof.requestFocus() }
    Button(
        onClick = submit,
        enabled = on,
        colors = if (reset) ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error, contentColor = MaterialTheme.colorScheme.onError) else ButtonDefaults.buttonColors(),
        // A refusal that emptied the second factor turns the button off: on to it.
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).onFocusChanged { onSubmit.now = it.hasFocus }.focusGoesOn(on, field = if (s.fieldError != null) errorStop else proofStop) { proof.requestFocus() },
    ) {
        Text(
            str(
                when (kind) {
                    CredentialKind.PASSWORD -> R.string.mobile_profile_change_password
                    CredentialKind.EMAIL -> R.string.mobile_profile_change_email
                    CredentialKind.ENCRYPTION_RESET -> R.string.e2e_account_reset
                },
            ),
        )
    }
}

/** The second factor's turn: what it asks for, an e-mailed code's button, and its field; [focus] and [stop] (a screen reader's) ask for the field, or for the button while there is none. */
@Composable
private fun Proof(model: CredentialModel, s: CredentialState, profile: OwnProfile, focus: FocusRequester, stop: ReaderStop, errorStop: ReaderStop, ime: ImeAction, onDone: () -> Unit) {
    val factor = s.factor
    if (factor == null || factor == CredentialFactor.NONE) return
    // Said once a code was sent: a line of its own that says where it went.
    val sent = s.code == CodeStep.SENT
    CredentialRules.proofHelp(factor, s.code, profile.username)?.let { key(sent) { Quiet(tr(it), live = sent) } }
    if (CredentialRules.asksForCode(factor)) {
        SubmitButton(
            tr(CredentialRules.codeButton(s.code)),
            str(R.string.mobile_profile_code_sending),
            busy = s.code == CodeStep.SENDING,
            enabled = !s.sending && !s.loading,
            onClick = model::requestCode,
            modifier = Modifier.heightIn(min = 48.dp).then(if (CredentialRules.showsProof(factor, s.code)) Modifier else Modifier.focusRequester(focus).readerStop(stop)),
            outlined = true,
        )
        s.codeSaid?.let { ErrorLine(tr(it)) }
        CredentialRules.codeStepError(s)?.let { ErrorLine(tr(it)) }
    }
    if (CredentialRules.showsProof(factor, s.code)) {
        // Its own field per factor: a prompt for another factor starts empty and, for the
        // current password, hidden.
        key(factor) {
            Input(model, s, CredentialField.PROOF, tr(CredentialRules.proofLabel(factor)), ime, onDone, errorStop, focus, stop)
        }
    }
}

/**
 * One field of the sheet, as [CredentialRules.input] makes it: a secure field (no copy, no cut,
 * hidden with a show toggle) for a password, a plain one for a code or the address; its keyboard,
 * autofill hint and bound from the same rules. Its text state is remembered (never saved) and
 * seeded from the model, which holds the text: the model's value wins (a proof emptied after a
 * wrong code, a keystroke it did not take).
 */
@Composable
private fun Input(
    model: CredentialModel,
    s: CredentialState,
    field: CredentialField,
    label: String,
    ime: ImeAction,
    onDone: () -> Unit,
    errorStop: ReaderStop,
    focus: FocusRequester = remember { FocusRequester() },
    stop: ReaderStop? = null,
) {
    val kind = CredentialRules.input(field, s.factor)
    val value = s.form.of(field)
    // After a trip to the background ([CredentialState.hidden]) a field starts again from the
    // model's text (a secret one emptied) and hidden.
    val state = remember(field, kind, s.hidden) { TextFieldState(value) }
    var shown by remember(field, kind, s.hidden) { mutableStateOf(false) }
    // The model's own changes (a proof emptied, a form dropped): the field takes the model's text
    // as it is when this runs, never an older value (keystrokes made since are in both already).
    LaunchedEffect(state, value) {
        val now = model.state.value.form.of(field)
        if (state.text.toString() != now) state.setTextAndPlaceCursorAtEnd(now)
    }
    // Each edit reaches the model as it is made, in order, before the field shows it: refused (a
    // change being sent, a field drawn for another factor), it is undone; cut to the field's bound,
    // the field shows the cut. With a keyboard the field is not disabled meanwhile ([fieldEnabled]).
    // So no keystroke is lost between the field and the model.
    val input = remember(field, kind, s.hidden) {
        InputTransformation {
            val typed = asCharSequence().toString()
            if (!model.type(field, typed, kind)) {
                revertAllChanges()
            } else {
                val held = model.state.value.form.of(field)
                if (held != typed) replace(0, length, held)
            }
        }
    }
    val error = CredentialRules.error(s, field)?.let { tr(it) }
    val refused = s.fieldError?.takeIf { it.first == field }
    val supporting: (@Composable () -> Unit)? = error?.let { { FieldErrorLine(it, refused, errorStop) } }
    // The label is the field's own; the hint overrides a secure field's own "password".
    val hint = ContentType(CredentialRules.autofillHint(kind))
    val modifier = Modifier.fillMaxWidth().focusRequester(focus).then(if (stop != null) Modifier.readerStop(stop) else Modifier).semantics { contentType = hint }.fieldError(error, answer = refused != null)
    val options = KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        keyboardType = when (CredentialRules.keys(kind)) {
            Keys.PASSWORD -> KeyboardType.Password
            Keys.NUMBER -> KeyboardType.Number
            Keys.ASCII -> KeyboardType.Ascii
            Keys.EMAIL -> KeyboardType.Email
        },
        imeAction = ime,
    )
    if (CredentialRules.secure(kind)) {
        OutlinedSecureTextField(
            state = state,
            enabled = fieldEnabled(s.sending),
            modifier = modifier.secretText(state, hidden = !shown),
            label = { Text(label) },
            trailingIcon = { ShowToggle(shown) { shown = it } },
            supportingText = supporting,
            isError = error != null,
            inputTransformation = input,
            textObfuscationMode = if (shown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
            keyboardOptions = options,
            onKeyboardAction = { if (ime == ImeAction.Done) onDone() else it() },
        )
    } else {
        OutlinedTextField(
            state = state,
            enabled = fieldEnabled(s.sending),
            modifier = modifier,
            label = { Text(label) },
            supportingText = supporting,
            isError = error != null,
            inputTransformation = input,
            lineLimits = TextFieldLineLimits.SingleLine,
            keyboardOptions = options,
            onKeyboardAction = { if (ime == ImeAction.Done) onDone() else it() },
        )
    }
}

/** Shows or hides a secret field's text: its name says what a tap does now. */
@Composable
internal fun ShowToggle(shown: Boolean, onChange: (Boolean) -> Unit) {
    IconButton(onClick = { onChange(!shown) }) {
        Icon(if (shown) AppIcons.Hide else AppIcons.Visibility, contentDescription = tr(EncryptionRules.toggleLabel(shown)))
    }
}

/** The server's rules, each marked met or not; absent while the policy is not known (the server checks then). */
@Composable
private fun Rules(rules: List<RuleLine>?) {
    if (rules == null) {
        Quiet(str(R.string.mobile_profile_policy_unknown))
        return
    }
    if (rules.isEmpty()) return
    Text(str(R.string.account_pw_policy_title), style = MaterialTheme.typography.bodyMedium)
    val met = str(R.string.mobile_profile_rule_met)
    val notMet = str(R.string.mobile_profile_rule_not_met)
    for (line in rules) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = if (line.met) met else notMet },
        ) {
            Icon(
                if (line.met) AppIcons.Check else AppIcons.Close,
                contentDescription = null,
                tint = if (line.met) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                modifier = Modifier.size(18.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(tr(line.text), style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun Quiet(label: String, live: Boolean = false) {
    val said = if (live) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier
    Text(label, modifier = said, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** The change under way, announced when it starts. */
@Composable
private fun Busy(label: String) {
    Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(label) }
}
