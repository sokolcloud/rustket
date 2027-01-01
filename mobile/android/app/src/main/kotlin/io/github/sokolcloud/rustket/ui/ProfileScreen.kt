package io.github.sokolcloud.rustket.ui

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CredentialKind
import io.github.sokolcloud.rustket.app.CredentialRules
import io.github.sokolcloud.rustket.app.KeyRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.ProfileInput
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.ProfileModel
import io.github.sokolcloud.rustket.app.ProfileRules
import io.github.sokolcloud.rustket.app.ProfileSaid
import io.github.sokolcloud.rustket.app.ProfileState
import io.github.sokolcloud.rustket.app.ProfileWrite
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.OwnProfile
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

/**
 * The own profile ([ProfileModel]): the avatar with "Choose a picture" (the system's photo
 * picker; the picture is sent as picked) and "Use default"; name, nickname and bio as the facade
 * gives them (an input when editable, disabled when locked, read-only when cut), each with the
 * facade's check of what was typed under it; the user name shown, not edited; the e-mail and the
 * password, each changed in [CredentialSheet]; Save and Discard; the account's deletion ([DeleteAccountSheet]). Every control takes a tap only while no write runs and the facade can send.
 * Back with unsaved edits asks first ([AppCore.backFrom]).
 */
@Composable
fun ProfileScreen(core: AppCore, entry: AccountEntry, me: Me?, padding: PaddingValues) {
    val model = entry.profile
    // Drawn: the model reads the profile (again after a process death; a rotation keeps it open).
    LaunchedEffect(model) { core.showProfile(entry.serverId) }
    val state by model.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    // Registered with the screen, so that an answer that comes back after a rotation finds it.
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? ->
        if (uri != null) {
            core.pickAvatar(entry.serverId, ContentPicked(context.applicationContext.contentResolver, uri, context.packageName + ".files"))
        }
    }
    ScreenColumn(padding, rememberScrollState()) {
        val profile = state.profile
        when {
            profile != null -> Body(core, entry, model, state, profile, me) {
                launchOr(core) { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
            }
            // Signed out, or the own record not there yet: said, nothing to edit.
            state.readFailure != null -> Quiet(tr(state.readFailure!!))
            else -> LoadingBar(Modifier.fillMaxWidth().padding(vertical = 16.dp))
        }
    }
    if (state.asking) {
        val scrolls = LargeFont.titleScrolls(LocalDensity.current.fontScale, LocalWindowLayout.current.heightDp)
        AlertDialog(
            onDismissRequest = { core.answerProfileDiscard(entry.serverId, false) },
            title = if (scrolls) null else ({ Text(str(R.string.admin_unsaved_title)) }),
            text = {
                DialogText {
                    if (scrolls) Text(str(R.string.admin_unsaved_title), style = MaterialTheme.typography.headlineSmall, color = MaterialTheme.colorScheme.onSurface)
                    Text(str(R.string.mobile_profile_unsaved))
                }
            },
            confirmButton = {
                QuestionYes(entry.serverId, onClick = { core.answerProfileDiscard(entry.serverId, true) }) {
                    Text(str(R.string.admin_discard), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { core.answerProfileDiscard(entry.serverId, false) }) { Text(str(R.string.mobile_composer_keep_editing)) }
            },
        )
    }
    // The own keys' reset: its warning first (in memory only), then the sheet's second factor.
    val askingReset by entry.keys.resetAsk.collectAsStateWithLifecycle()
    if (askingReset) KeyResetWarning(core, entry)
    // The sheet that changes the password or the e-mail, or resets the keys (a secure window over this screen).
    CredentialSheet(core, entry)
    // The sheet that deletes the account (a secure window too).
    DeleteAccountSheet(core, entry)
}

/**
 * The reset's warning, in the desktop's words: older encrypted messages unreadable for this
 * account until members share the rooms' keys again, signed out on every device, not undoable.
 * "Reset E2E password" opens the second factor's turn; it is off while the state is not known.
 */
@Composable
private fun KeyResetWarning(core: AppCore, entry: AccountEntry) {
    val timed by entry.timed.collectAsStateWithLifecycle()
    val offered = KeyRules.section(timed.snapshot.encryption, KeyRules.signedIn(timed.snapshot.phase)).reset
    AlertDialog(
        onDismissRequest = { core.cancelKeyReset(entry.serverId) },
        title = { Text(str(R.string.e2e_account_reset_title)) },
        text = {
            DialogText {
                for (line in KeyRules.resetWarning()) Text(tr(line))
            }
        },
        confirmButton = {
            QuestionYes(entry.serverId, onClick = { core.confirmKeyReset(entry.serverId) }, enabled = offered) {
                Text(str(R.string.e2e_account_reset), color = if (offered) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
            }
        },
        dismissButton = { TextButton(onClick = { core.cancelKeyReset(entry.serverId) }) { Text(str(R.string.e2e_cancel)) } },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Body(core: AppCore, entry: AccountEntry, model: ProfileModel, state: ProfileState, profile: OwnProfile, me: Me?, choose: () -> Unit) {
    val serverId = entry.serverId
    // Writes need the connection; typing and opening the sheets do not.
    val enabled = model.takesATap(state)
    val editable = model.editable(state)
    if (ProfileRules.notConnected(state)) Quiet(str(R.string.mobile_invite_not_connected))
    AvatarPart(core, serverId, model, state, profile, me, enabled, choose)
    HorizontalDivider(Modifier.padding(vertical = 4.dp))
    if (ProfileRules.allLocked(profile)) Quiet(str(R.string.account_profile_locked))
    val first = remember { FocusRequester() }
    val firstStop = rememberReaderStop()
    val firstField = ProfileInput.entries.firstOrNull { ProfileRules.field(profile, it).state == FieldState.EDITABLE }
    for (input in ProfileInput.entries) FieldPart(model, state, profile, input, editable, if (input == firstField) Modifier.focusRequester(first).readerStop(firstStop) else Modifier)
    ReadOnlyPart(profile)
    EmailPart(core, serverId, state, profile, editable)
    PasswordPart(core, serverId, state, profile, editable)
    if (state.busy == ProfileWrite.SAVE) Busy(str(R.string.mobile_profile_saving))
    state.said?.takeIf { it.write == ProfileWrite.SAVE }?.let { Said(it) }
    val changed = editable && ProfileRules.discardAsks(state.form, profile)
    // Wraps at a large font scale instead of pushing a button off the screen. With nothing left to
    // discard or save both buttons are off: the keyboard goes back to the first field.
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        modifier = Modifier.fillMaxWidth().focusGoesOn(changed, field = firstStop) { if (firstField != null) first.requestFocus() },
    ) {
        TextButton(
            onClick = model::discard,
            enabled = changed,
            modifier = Modifier.heightIn(min = 48.dp),
        ) { Text(str(R.string.account_revert)) }
        Button(
            onClick = model::save,
            enabled = enabled && ProfileRules.canSave(state.check, sending = state.busy != null),
            modifier = Modifier.heightIn(min = 48.dp),
        ) { Text(str(R.string.account_save)) }
    }
    HorizontalDivider(Modifier.padding(vertical = 4.dp))
    DeletePart(core, entry, state, profile, editable)
}

/** The avatar at a larger size, "Choose a picture" and "Use default" (absent, with the "locked" line, where changing it is off). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AvatarPart(
    core: AppCore,
    serverId: String,
    model: ProfileModel,
    state: ProfileState,
    profile: OwnProfile,
    me: Me?,
    enabled: Boolean,
    choose: () -> Unit,
) {
    Caption(str(R.string.account_avatar))
    Avatar(serverId, me?.avatarUrl, me?.name ?: me?.username ?: profile.username.orEmpty(), KindIcon.DIRECT, 96.dp, core.clock)
    if (profile.avatar.change) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = choose, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(str(R.string.mobile_profile_choose_picture))
            }
            OutlinedButton(onClick = model::resetAvatar, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(str(R.string.account_avatar_reset))
            }
        }
    } else {
        Quiet(str(R.string.account_avatar_locked))
    }
    if (state.busy == ProfileWrite.AVATAR || state.busy == ProfileWrite.RESET) Busy(str(R.string.mobile_profile_avatar_saving))
    state.said?.takeIf { it.write != ProfileWrite.SAVE }?.let { Said(it) }
}

/**
 * One of name, nickname and bio: an input within its limit (a counter where the facade names
 * one) with the facade's error under it as the user types; disabled with the "locked" line when
 * locked; read-only with "Too long to edit here." when the facade cut the stored value.
 */
@Composable
private fun FieldPart(model: ProfileModel, state: ProfileState, profile: OwnProfile, input: ProfileInput, enabled: Boolean, modifier: Modifier) {
    val field = ProfileRules.field(profile, input)
    val label = str(
        when (input) {
            ProfileInput.NAME -> R.string.account_name
            ProfileInput.NICKNAME -> R.string.account_nickname
            ProfileInput.BIO -> R.string.account_bio
        },
    )
    val single = input != ProfileInput.BIO
    val shown = ProfileRules.shown(state.form, profile, input)
    when (field.state) {
        FieldState.EDITABLE -> {
            val max = ProfileRules.max(field)
            // The field's own value (its cursor), seeded from the model, which keeps the text across
            // a rotation and follows a stored value that changed while the field is untouched.
            var value by remember(input) { mutableStateOf(TextFieldValue(shown, TextRange(shown.length))) }
            // The model's text as it is when this runs, never the value of an older composition: a
            // keystroke made since is in both already and stays.
            LaunchedEffect(shown) {
                val now = ProfileRules.shown(model.state.value.form, model.state.value.profile ?: profile, input)
                if (value.text != now) value = TextFieldValue(now, TextRange(now.length))
            }
            val error = ProfileRules.error(state.check, input)?.let { tr(ProfileRules.errorKey(it)) }
            OutlinedTextField(
                value = value,
                onValueChange = {
                    val fitted = ProfileRules.fit(value.text, it.text, max)
                    value = if (fitted == it.text) it else TextFieldValue(fitted, TextRange(fitted.length))
                    // Each edit reaches the model as it is made, compared with what the model holds now
                    // (not an older composition's value). The field shows what the model holds: a
                    // keystroke it refused (a write started, sending stopped) does not stay on screen.
                    val held = { ProfileRules.shown(model.state.value.form, model.state.value.profile ?: profile, input) }
                    if (fitted != held()) {
                        model.type(input, fitted)
                        val now = held()
                        if (now != fitted) value = TextFieldValue(now, TextRange(now.length))
                    }
                },
                enabled = enabled,
                label = { Text(label) },
                isError = error != null,
                supportingText = if (error != null || ProfileRules.counted(field)) {
                    {
                        Column {
                            error?.let { FieldErrorLine(it, answer = null) }
                            if (ProfileRules.counted(field)) Text(tr(text("mobile.status.counter", "n" to value.text.length, "max" to max)))
                        }
                    }
                } else {
                    null
                },
                singleLine = single,
                minLines = if (single) 1 else 3,
                keyboardOptions = KeyboardOptions(
                    capitalization = if (single) KeyboardCapitalization.Words else KeyboardCapitalization.Sentences,
                    imeAction = if (single) ImeAction.Next else ImeAction.Default,
                ),
                // The typing place stays above the keyboard.
                modifier = Modifier.fillMaxWidth().then(modifier).cursorInView(value).tabLeaves().fieldError(error, answer = false),
            )
        }
        FieldState.LOCKED -> {
            val locked = str(R.string.account_locked)
            OutlinedTextField(
                value = shown,
                onValueChange = {},
                enabled = false,
                label = { Text(label) },
                supportingText = { Text(locked) },
                singleLine = single,
                trailingIcon = { Icon(AppIcons.Locked, contentDescription = null) },
                modifier = Modifier.fillMaxWidth().semantics { stateDescription = locked },
            )
        }
        FieldState.CUT -> {
            val cut = str(R.string.mobile_profile_cut)
            OutlinedTextField(
                value = shown,
                onValueChange = {},
                readOnly = true,
                label = { Text(label) },
                supportingText = { Text(cut) },
                singleLine = single,
                modifier = Modifier.fillMaxWidth().semantics { stateDescription = cut },
            )
        }
    }
}

/** The user name: shown, changed elsewhere. */
@Composable
private fun ReadOnlyPart(profile: OwnProfile) {
    profile.username?.let { name ->
        Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { heading() }) {
            Caption(str(R.string.account_username))
            Text(name, style = MaterialTheme.typography.bodyLarge)
            Quiet(str(R.string.mobile_profile_username_elsewhere))
        }
    }
}

/** The e-mail with whether it is verified, and "Change e-mail" where the server allows it (else the "locked" line). */
@Composable
private fun EmailPart(core: AppCore, serverId: String, state: ProfileState, profile: OwnProfile, enabled: Boolean) {
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { heading() }) {
        Caption(str(R.string.account_email))
        profile.email?.let { email ->
            Text(email.address, style = MaterialTheme.typography.bodyLarge)
            Quiet(str(if (email.verified) R.string.account_email_verified else R.string.account_email_unverified))
        }
        if (!CredentialRules.offered(profile, CredentialKind.EMAIL)) Quiet(tr(CredentialRules.lockedText(CredentialKind.EMAIL)))
    }
    if (CredentialRules.offered(profile, CredentialKind.EMAIL)) {
        OutlinedButton(onClick = { core.openCredentials(serverId, CredentialKind.EMAIL) }, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(str(R.string.mobile_profile_change_email))
        }
    }
    if (state.busy == ProfileWrite.EMAIL) Busy(str(R.string.mobile_profile_changing_email))
}

/** "Change password" where the server allows it, else why not (an account without a password here: that it has none). */
@Composable
private fun PasswordPart(core: AppCore, serverId: String, state: ProfileState, profile: OwnProfile, enabled: Boolean) {
    Caption(str(R.string.account_change_password))
    if (CredentialRules.offered(profile, CredentialKind.PASSWORD)) {
        OutlinedButton(onClick = { core.openCredentials(serverId, CredentialKind.PASSWORD) }, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(str(R.string.mobile_profile_change_password))
        }
    } else {
        Quiet(tr(CredentialRules.lockedText(profile, CredentialKind.PASSWORD)))
    }
    if (state.busy == ProfileWrite.PASSWORD) Busy(str(R.string.mobile_profile_changing_password))
}

/** "Delete my account…" where the server allows it, else who can do it: a person looking for it finds the way either way. */
@Composable
private fun DeletePart(core: AppCore, entry: AccountEntry, state: ProfileState, profile: OwnProfile, enabled: Boolean) {
    Caption(str(R.string.legal_delete_title))
    Quiet(str(R.string.legal_delete_help))
    val running = state.busy == ProfileWrite.DELETE
    val sheet by remember(entry) { entry.deletion.state.map { it.open }.distinctUntilChanged() }.collectAsStateWithLifecycle(initialValue = true)
    // The sheet says it itself. Once it is closed the line comes here, is said and brought into view with
    // the button: only when this window has the focus back, since the screen moves then by itself.
    val shown = running && !sheet
    val front = LocalWindowInfo.current.isWindowFocused
    // Once for each deletion: the window's focus also comes back after a dialog or the notification shade.
    var bring by remember(shown) { mutableStateOf(false) }
    LaunchedEffect(shown, front) { if (shown && front) bring = true }
    Column(Modifier.intoViewWhen(true.takeIf { bring }, settled = true), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        // Above the button: the part is the screen's last, a line under it would be past the edge.
        if (shown) Progress(str(R.string.mobile_delete_running), live = true)
        if (profile.deletion.allowed) {
            // Enabled while the deletion runs: the keyboard comes back to it from the sheet.
            OutlinedButton(
                onClick = { if (SubmitRules.takesTap(running, enabled)) core.openDeletion(entry.serverId) },
                enabled = SubmitRules.enabled(running, enabled),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text(str(R.string.legal_delete_open))
            }
        } else {
            Quiet(str(R.string.legal_delete_not_allowed))
        }
    }
}

@Composable
private fun Caption(label: String) {
    Text(
        label,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 4.dp).semantics { heading() },
    )
}

@Composable
private fun Quiet(label: String) {
    Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** How the last write ended: an error in the error colour, announced when it appears. */
@Composable
private fun Said(said: ProfileSaid) {
    Text(
        tr(said.text),
        style = MaterialTheme.typography.bodyMedium,
        color = if (said.error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** A write under way, announced when it starts. */
@Composable
private fun Busy(label: String) {
    Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(label) }
}
