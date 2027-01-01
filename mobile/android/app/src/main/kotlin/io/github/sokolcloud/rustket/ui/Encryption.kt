package io.github.sokolcloud.rustket.ui

import android.content.ClipData
import android.os.Build
import android.os.PersistableBundle
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentDataType
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDataType
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.EncryptedRoomBody
import io.github.sokolcloud.rustket.app.EncryptionBanner
import io.github.sokolcloud.rustket.app.EncryptionBannerKind
import io.github.sokolcloud.rustket.app.EncryptionLine
import io.github.sokolcloud.rustket.app.EncryptionModel
import io.github.sokolcloud.rustket.app.EncryptionQuestion
import io.github.sokolcloud.rustket.app.EncryptionRules
import io.github.sokolcloud.rustket.app.KeyRules
import io.github.sokolcloud.rustket.app.KeysModel
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.LeaveAsk
import io.github.sokolcloud.rustket.app.LeaveStep
import io.github.sokolcloud.rustket.app.QuestionArming
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import kotlinx.coroutines.launch

/**
 * The account's encryption banner above its room list (docs/mobile.md, "End-to-end
 * encryption"), from `AccountSnapshot.encryption` and nothing else. Nothing in the states
 * without one.
 */
@Composable
fun EncryptionBannerLine(core: AppCore, entry: AccountEntry, timed: TimedSnapshot) {
    val model = entry.encryption
    val hidden by model.bannerHidden.collectAsStateWithLifecycle()
    val retrying by model.retrying.collectAsStateWithLifecycle()
    val e = timed.snapshot.encryption
    val banner = EncryptionRules.banner(e, hidden, retrying) ?: return
    EncryptionBannerView(
        banner,
        onAction = {
            when (val open = EncryptionRules.opens(e)) {
                null -> model.retry()
                else -> core.openEncryption(entry.serverId, open)
            }
        },
        onLater = model::later,
    )
}

/**
 * The banner as one row. The passphrase is needed: the words open its sheet, a cross is "Later".
 * A generated one waits to be saved: the whole row opens the save screen, nothing hides it. The
 * keys failed: why, and Retry at the end, off while a retry runs, under the words where they
 * have too little width beside it ([LargeFont.retryUnder]). The administrator turned encryption off: the words alone.
 */
@Composable
internal fun EncryptionBannerView(banner: EncryptionBanner, onAction: () -> Unit, onLater: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val (back, front) = when (banner.kind) {
        EncryptionBannerKind.ENTER -> scheme.tertiaryContainer to scheme.onTertiaryContainer
        EncryptionBannerKind.SAVE -> scheme.secondaryContainer to scheme.onSecondaryContainer
        EncryptionBannerKind.FAILED -> scheme.errorContainer to scheme.onErrorContainer
        EncryptionBannerKind.READ_ONLY -> scheme.surfaceContainerHigh to scheme.onSurfaceVariant
    }
    val scale = LocalDensity.current.fontScale
    val action = banner.action?.let { tr(it) }
    val opens = banner.kind == EncryptionBannerKind.ENTER || banner.kind == EncryptionBannerKind.SAVE
    val retry = @Composable { place: Modifier ->
        TextButton(onClick = onAction, enabled = banner.actionEnabled, modifier = place.heightIn(min = 48.dp)) { Text(action.orEmpty()) }
    }
    Surface(color = back, contentColor = front, modifier = Modifier.fillMaxWidth()) {
        ByWidth { width ->
            val failed = banner.kind == EncryptionBannerKind.FAILED
            val under = failed && LargeFont.retryUnder(scale, width.value)
            val beside = banner.later || (failed && !under)
            Column {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(end = if (beside) 4.dp else 0.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier
                            .weight(1f)
                            .then(if (opens) Modifier.clickable(onClickLabel = action, role = Role.Button, onClick = onAction).heightIn(min = 48.dp) else Modifier)
                            .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }
                            .padding(start = 16.dp, end = if (beside) 4.dp else 16.dp, top = 8.dp, bottom = if (under) 0.dp else 8.dp),
                    ) {
                        Icon(
                            if (failed) AppIcons.Error else AppIcons.EncryptionKey,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Column(Modifier.weight(1f)) {
                            Text(tr(banner.text), style = MaterialTheme.typography.bodyMedium)
                            banner.detail?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall) }
                        }
                        if (banner.kind == EncryptionBannerKind.SAVE) {
                            // Leaves the Spanish words one line at a 130 % font, 360 dp wide (from Android 14 on).
                            Spacer(Modifier.width(4.dp))
                            Icon(AppIcons.Folded, contentDescription = null, modifier = Modifier.size(18.dp))
                        }
                    }
                    if (banner.later) {
                        IconButton(onClick = onLater, modifier = Modifier.size(48.dp)) {
                            Icon(AppIcons.Close, contentDescription = str(R.string.e2e_later), modifier = Modifier.size(20.dp))
                        }
                    }
                    if (failed && !under) retry(Modifier)
                }
                if (under) retry(Modifier.align(Alignment.End).padding(end = 4.dp))
            }
        }
    }
}

/**
 * The account screen's row "End-to-end encryption" with the state in words; a tap opens the
 * passphrase sheet or the save screen in the two states that have one.
 */
@Composable
fun EncryptionRow(core: AppCore, entry: AccountEntry, e: Encryption) {
    val open = EncryptionRules.opens(e)
    val title = str(R.string.e2e_account_title)
    val state = tr(EncryptionRules.stateText(e))
    val base = Modifier.fillMaxWidth().heightIn(min = 48.dp)
    val modifier = if (open == null) {
        base.semantics(mergeDescendants = true) {}
    } else {
        base.clickable(role = Role.Button) { core.openEncryption(entry.serverId, open) }
    }
    Row(modifier = modifier, verticalAlignment = Alignment.CenterVertically) {
        Icon(AppIcons.EncryptionKey, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(state, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/**
 * The account screen's own keys, under its encryption row, as [KeyRules.section] offers them for
 * the account's state: "Change E2E password", or the desktop's line that the passphrase must be
 * entered first.
 */
@Composable
fun KeySectionRows(core: AppCore, entry: AccountEntry, e: Encryption, signedIn: Boolean) {
    val section = KeyRules.section(e, signedIn)
    if (section.change) {
        TextButton(onClick = { core.openPassphraseChange(entry.serverId) }, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(str(R.string.e2e_account_change_title))
        }
    }
    section.changeUnavailable?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    if (section.reset) {
        TextButton(onClick = { core.askKeyReset(entry.serverId) }, modifier = Modifier.heightIn(min = 48.dp)) {
            Text(str(R.string.e2e_account_reset), color = MaterialTheme.colorScheme.error)
        }
    }
}

/** The passphrase sheet, the save screen and the change's sheet of the account on screen, while they are open. */
@Composable
fun EncryptionHost(core: AppCore, entry: AccountEntry, timed: TimedSnapshot?) {
    val insecure = timed?.snapshot?.insecure == true
    val unlock by entry.encryption.unlock.collectAsStateWithLifecycle()
    val save by entry.encryption.save.collectAsStateWithLifecycle()
    val change by entry.keys.change.collectAsStateWithLifecycle()
    // "Forgot your E2E password?" where the reset is offered.
    val forgot = timed?.snapshot?.let { s -> KeyRules.section(s.encryption, KeyRules.signedIn(s.phase)).reset } == true
    if (unlock.open) UnlockSheet(entry.encryption, insecure, onForgot = if (forgot) ({ core.askKeyReset(entry.serverId) }) else null)
    val secrets by core.secrets.collectAsStateWithLifecycle()
    if (save.open) SaveScreen(core, entry.encryption, insecure, EncryptionRules.untilClosed(secrets))
    if (change.open) ChangeSheet(entry.keys)
}

/**
 * The passphrase change's sheet (`encryption_change_passphrase`): the desktop's title, the new
 * passphrase and its confirmation in secure fields as the passphrase sheet's, the facade's six
 * rules ticking as the first field changes (each read out as met or not), the mismatch line, and
 * "Change password" only where [KeyRules.canChange]. A failure is the sheet's line (after a lost
 * answer: that it may have been applied); success closes it with the desktop's sentence. A secure
 * window; the values are held by the model only.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChangeSheet(model: KeysModel) {
    val s by model.change.collectAsStateWithLifecycle()
    // Over a typed text only a button and Back close it, as the report's sheet.
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || KeyRules.closesByGesture(model.change.value) },
    )
    AppSheet(
        onDismissRequest = { if (KeyRules.closesByGesture(model.change.value)) model.closeChange() },
        modifier = Modifier.sheetTitle(str(R.string.e2e_account_change_title)),
        sheetState = sheet,
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        SheetStays(sheet, !KeyRules.closesByGesture(s), onBack = model::closeChange)
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .sheetSides()
                .padding(horizontal = 16.dp)
                .padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(str(R.string.e2e_account_change_title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                if (s.cleared && !s.busy) ClearedLine()
                PassphraseField(
                    s.typed.value,
                    s.busy,
                    held = { model.change.value.typed.value },
                    take = model::typeNew,
                    label = str(R.string.e2e_account_new_label),
                    error = null,
                    imeAction = ImeAction.Next,
                    onDone = null,
                )
                val met = str(R.string.mobile_profile_rule_met)
                val notMet = str(R.string.mobile_profile_rule_not_met)
                for (line in KeyRules.ruleLines(s.rules)) {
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
                PassphraseField(
                    s.confirm.value,
                    s.busy,
                    held = { model.change.value.confirm.value },
                    take = model::typeConfirm,
                    label = str(R.string.e2e_account_confirm_label),
                    error = KeyRules.mismatch(s)?.let { tr(it) },
                    onDone = model::submitChange,
                )
                s.said?.let { ErrorLine(tr(it)) }
                s.detail?.let { ErrorLine(tr(it)) }
                if (s.busy) Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.mobile_e2e_changing_password)) }
            }
            TwoButtons { each ->
                OutlinedButton(onClick = model::closeChange, modifier = each.heightIn(min = 48.dp)) {
                    Text(str(R.string.e2e_cancel))
                }
                Button(onClick = model::submitChange, enabled = SubmitRules.enabled(s.busy, KeyRules.canChange(s)), modifier = each.heightIn(min = 48.dp)) {
                    Text(str(R.string.e2e_account_change))
                }
            }
        }
    }
}

/** Whether a screen of [entry]'s encryption covers the room (the room is not visible to the facade then). */
@Composable
fun encryptionCovers(entry: AccountEntry?): Boolean {
    entry ?: return false
    val unlock by entry.encryption.unlock.collectAsStateWithLifecycle()
    val save by entry.encryption.save.collectAsStateWithLifecycle()
    val change by entry.keys.change.collectAsStateWithLifecycle()
    return unlock.open || save.open || change.open
}

/**
 * The passphrase sheet (`encryption_unlock`): the desktop's title and body, one secure field
 * (hidden, with a show toggle; no autocorrect or suggestions; Done submits), "Enable encryption"
 * off while the field is empty, the unlock runs or the state is not known yet (`Loading`), and
 * "Later". A secure window. What is typed is held by the model only, in memory; the field's own
 * state is remembered, never saved.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun UnlockSheet(model: EncryptionModel, insecure: Boolean, onForgot: (() -> Unit)?) {
    val s by model.unlock.collectAsStateWithLifecycle()
    val field = remember { FocusRequester() }
    // Over a typed text only a button and Back close it, as the report's sheet.
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || EncryptionRules.closesByGesture(model.unlock.value) },
    )
    AppSheet(
        onDismissRequest = { if (EncryptionRules.closesByGesture(model.unlock.value)) model.closeUnlock() },
        modifier = Modifier.sheetTitle(str(R.string.e2e_enter_password_title)),
        sheetState = sheet,
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        SheetStays(sheet, !EncryptionRules.closesByGesture(s), onBack = model::closeUnlock)
        val stop = rememberReaderStop()
        val errorStop = rememberReaderStop()
        // The texts and the field scroll; the buttons stay under them, above the keyboard (a
        // landscape screen at a large font has room for a few lines only).
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .sheetSides()
                .padding(horizontal = 16.dp)
                .padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(str(R.string.e2e_enter_password_title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                Text(str(R.string.e2e_enter_password_body), style = MaterialTheme.typography.bodyMedium)
                if (s.cleared && !s.busy) ClearedLine()
                // Why the button is off though a passphrase is typed.
                if (s.waiting) Text(str(R.string.e2e_account_state_loading), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Box(Modifier.focusRequester(field)) {
                    PassphraseField(
                        s.typed.value,
                        s.busy,
                        held = { model.unlock.value.typed.value },
                        take = model::type,
                        label = str(R.string.e2e_password_label),
                        error = s.said?.let { tr(it) },
                        stop = stop,
                        refused = s.said,
                        errorStop = errorStop,
                        onDone = model::submit,
                    )
                }
                // After a wrong one: it cannot be recovered here, and what can be done.
                EncryptionRules.lostHint(s, resetOffered = onForgot != null)?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                if (onForgot != null) {
                    TextButton(onClick = onForgot, enabled = !s.busy, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.e2e_forgot_password)) }
                }
                s.detail?.let { ErrorLine(tr(it)) }
                if (insecure) InsecureNote()
                if (s.busy) Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.mobile_e2e_checking_password)) }
            }
            TwoButtons { each ->
                OutlinedButton(onClick = model::later, enabled = !s.busy, modifier = each.heightIn(min = 48.dp)) {
                    Text(str(R.string.e2e_later))
                }
                val on = SubmitRules.enabled(s.busy, !s.waiting && !s.typed.isEmpty)
                // A wrong passphrase empties the field, which turns the button off: back to it.
                Button(onClick = model::submit, enabled = on, modifier = each.heightIn(min = 48.dp).focusGoesOn(on, field = if (s.said != null) errorStop else stop) { field.requestFocus() }) {
                    Text(str(R.string.e2e_enable_encryption))
                }
            }
        }
    }
}

/**
 * The passphrase's secure field: its text state remembered (never saved) and seeded from the
 * model, which holds the value; each edit reaches the model before the field shows it, and a
 * value the model emptied (a wrong passphrase, the background) empties the field. While
 * the call runs ([busy]) the model takes no edit; with a keyboard the field is not disabled then
 * ([fieldEnabled]). Its autofill hint replaces the secure field's own "password"
 * ([EncryptionRules.AUTOFILL_HINT]): nothing to fill, nothing to save. [stop] sends a screen reader to it.
 */
@Composable
private fun PassphraseField(
    value: String,
    busy: Boolean,
    held: () -> String,
    take: (String) -> Boolean,
    label: String,
    error: String?,
    stop: ReaderStop? = null,
    refused: Any? = null,
    errorStop: ReaderStop = rememberReaderStop(),
    imeAction: ImeAction = ImeAction.Done,
    onDone: (() -> Unit)?,
) {
    val state = remember { TextFieldState(value) }
    var shown by remember { mutableStateOf(false) }
    LaunchedEffect(state, value) {
        val now = held()
        if (state.text.toString() != now) state.setTextAndPlaceCursorAtEnd(now)
    }
    val input = remember {
        InputTransformation {
            val typed = asCharSequence().toString()
            if (!take(typed)) {
                revertAllChanges()
            } else {
                val now = held()
                if (now != typed) replace(0, length, now)
            }
        }
    }
    val hint = ContentType(EncryptionRules.AUTOFILL_HINT)
    OutlinedSecureTextField(
        state = state,
        enabled = fieldEnabled(busy),
        // No autofill value at all: the framework then starts no session for this field, so
        // nothing typed here reaches a password manager.
        modifier = Modifier.fillMaxWidth().then(if (stop != null) Modifier.readerStop(stop) else Modifier).semantics { contentType = hint; contentDataType = ContentDataType.None }.fieldError(error, answer = refused != null).secretText(state, hidden = !shown),
        label = { Text(label) },
        trailingIcon = {
            IconButton(onClick = { shown = !shown }) {
                Icon(if (shown) AppIcons.Hide else AppIcons.Visibility, contentDescription = tr(EncryptionRules.toggleLabel(shown)))
            }
        },
        supportingText = error?.let { { FieldErrorLine(it, refused, errorStop) } },
        isError = error != null,
        inputTransformation = input,
        textObfuscationMode = if (shown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Password,
            imeAction = imeAction,
        ),
        // Without [onDone] the keyboard's own action (Next: the following field).
        onKeyboardAction = { default -> if (onDone != null) onDone() else default() },
    )
}

/** The desktop's insecure-server line: a warning, nothing is refused. */
@Composable
private fun InsecureNote() = WarningNote(str(R.string.e2e_insecure_server))

/** A line in the error colour behind its mark. */
@Composable
private fun WarningNote(text: String) {
    Row(verticalAlignment = Alignment.Top) {
        Icon(AppIcons.Error, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
    }
}

/**
 * The full screen that shows a generated passphrase (`encryption_passphrase`) until the person
 * confirms they saved it (`encryption_passphrase_saved`, after the desktop's once-only warning).
 * Its own window, secure (no screenshot, no picture in Recents) while it is open; Back and
 * "Later" leave it (the banner stays), except while "I saved my password" still holds it. The
 * passphrase is held by the model only, in memory, and is drawn as a monospace block that cannot
 * be selected (a selection's own "Copy" would write an unmarked clip): "Copy" is the one way to
 * the clipboard, and marks the clip sensitive. While the state is not known (`Loading`) a
 * progress stands in place of the block.
 */
@Composable
private fun SaveScreen(core: AppCore, model: EncryptionModel, insecure: Boolean, untilClosed: LocalizedText?) {
    val s by model.save.collectAsStateWithLifecycle()
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var copied by remember { mutableStateOf(false) }
    Dialog(
        onDismissRequest = model::closeSave,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            dismissOnClickOutside = false,
            securePolicy = SecureFlagPolicy.SecureOn,
            decorFitsSystemWindows = false,
        ),
    ) {
        BackHandler(enabled = s.holding) {}
        Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
            Box(Modifier.fillMaxSize().safeDrawingPadding(), contentAlignment = Alignment.TopCenter) {
                Column(
                    modifier = Modifier
                        .widthIn(max = Widths.Form)
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 24.dp, vertical = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(str(R.string.e2e_save_password_title), style = MaterialTheme.typography.headlineSmall, modifier = Modifier.semantics { heading() })
                    Text(str(R.string.e2e_save_password_body), style = MaterialTheme.typography.bodyLarge)
                    val passphrase = s.passphrase
                    when {
                        passphrase != null -> {
                            if (untilClosed != null) WarningNote(tr(untilClosed))
                            Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = MaterialTheme.shapes.medium, modifier = Modifier.fillMaxWidth()) {
                                Text(
                                    passphrase.value,
                                    fontFamily = FontFamily.Monospace,
                                    style = MaterialTheme.typography.bodyLarge,
                                    modifier = Modifier.padding(16.dp),
                                )
                            }
                            OutlinedButton(
                                onClick = {
                                    val text = model.copyText() ?: return@OutlinedButton
                                    scope.launch {
                                        clipboard.setClipEntry(ClipEntry(clipOf(null, text, EncryptionRules.clipExtras())))
                                        copied = EncryptionRules.copied(Build.VERSION.SDK_INT) != null
                                    }
                                },
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Icon(AppIcons.Copy, contentDescription = null)
                                Spacer(Modifier.width(8.dp))
                                Text(str(R.string.e2e_copy))
                            }
                            if (copied) {
                                Text(
                                    str(R.string.e2e_copied),
                                    style = MaterialTheme.typography.bodyMedium,
                                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                                )
                            }
                        }
                        s.readFailure != null -> {
                            ErrorLine(tr(s.readFailure!!))
                            s.readDetail?.let { ErrorLine(tr(it)) }
                            TextButton(onClick = model::retryRead, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.e2e_retry)) }
                        }
                        else -> LoadingBar(Modifier.fillMaxWidth().padding(vertical = 16.dp), str(R.string.e2e_account_state_loading))
                    }
                    if (insecure) InsecureNote()
                    s.said?.let { said ->
                        ErrorLine(tr(said))
                        s.detail?.let { ErrorLine(tr(it)) }
                        TextButton(onClick = model::confirmSaved, enabled = !s.saving, modifier = Modifier.heightIn(min = 48.dp)) {
                            Text(str(R.string.e2e_retry))
                        }
                    }
                    if (s.saving) Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.mobile_settings_saving)) }
                    TwoButtons { each ->
                        OutlinedButton(onClick = model::closeSave, enabled = !s.holding, modifier = each.heightIn(min = 48.dp)) {
                            Text(str(R.string.e2e_later))
                        }
                        Button(
                            onClick = model::askSaved,
                            enabled = SubmitRules.enabled(s.saving, s.passphrase != null),
                            modifier = each.heightIn(min = 48.dp),
                        ) { Text(str(R.string.e2e_i_saved)) }
                    }
                }
            }
        }
        if (s.confirming) {
            AlertDialog(
                onDismissRequest = model::dismissSaved,
                text = { DialogText { Text(tr(EncryptionRules.savedConfirmBody()), style = MaterialTheme.typography.bodyLarge) } },
                confirmButton = { QuestionYes(s.visit, onClick = model::confirmSaved) { Text(str(R.string.e2e_i_saved)) } },
                dismissButton = { TextButton(onClick = model::dismissSaved) { Text(str(R.string.e2e_cancel)) } },
            )
        }
    }
}

/**
 * The ask before a sign-out or a removal ([io.github.sokolcloud.rustket.app.LeaveGuard]): while
 * the facade is asked, a progress over the screen naming the account (Cancel); the warning while
 * a passphrase may wait, naming the account ("Sign out anyway" / "Remove anyway", Cancel, and
 * "Show password" with the desktop's texts while the account's state can show it, a sentence
 * that claims no more otherwise); the question about what was typed, naming the account; the
 * removal's own confirmation.
 */
@Composable
fun LeaveDialogs(core: AppCore) {
    val ask by core.leave.collectAsStateWithLifecycle()
    val a = ask ?: return
    val entry = core.entry(a.serverId)
    val snapshot = entry?.timed?.collectAsStateWithLifecycle()?.value?.snapshot
    LeaveDialog(
        a,
        label = entry?.let(core::label) ?: a.serverId,
        toSave = snapshot?.encryption == Encryption.PassphraseToSave,
        signedOut = snapshot?.phase is AccountPhase.SignedOut,
        onCancel = core::cancelLeave,
        onSave = core::leaveToSave,
        onAnyway = core::leaveAnyway,
        onRemove = core::confirmRemove,
    )
}

/** The dialog of [a]'s step, for the account called [label]. */
@Composable
internal fun LeaveDialog(
    a: LeaveAsk,
    label: String,
    toSave: Boolean,
    signedOut: Boolean,
    onCancel: () -> Unit,
    onSave: () -> Unit,
    onAnyway: () -> Unit,
    onRemove: () -> Unit,
) {
    when (a.step) {
        // The ask (at most PENDING_ASK_MS): the account it is for, a progress, and Cancel; it holds the screen.
        LeaveStep.ASKING -> AlertDialog(
            onDismissRequest = onCancel,
            title = { Text(label, maxLines = 2) },
            text = {
                DialogText {
                    Text(str(R.string.mobile_details_busy))
                    // The words are above it.
                    LoadingBar(Modifier.clearAndSetSemantics {}.fillMaxWidth().padding(vertical = 8.dp))
                }
            },
            confirmButton = {},
            dismissButton = { TextButton(onClick = onCancel) { Text(str(R.string.e2e_cancel)) } },
        )
        LeaveStep.WARNING -> {
            AlertDialog(
                onDismissRequest = onCancel,
                title = { Text(str(R.string.e2e_sign_out_warning_title)) },
                text = {
                    DialogText {
                        // The account it is about.
                        Text(label, style = MaterialTheme.typography.titleSmall, maxLines = 2)
                        Text(tr(EncryptionRules.leaveBody(a.leave, toSave, signedOut)), style = MaterialTheme.typography.bodyLarge)
                        EncryptionRules.leaveHint(toSave)?.let { hint ->
                            Text(
                                tr(hint),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (toSave) {
                            TextButton(onClick = onSave, modifier = Modifier.heightIn(min = 48.dp)) {
                                Text(str(R.string.e2e_banner_save_password_action))
                            }
                        }
                        if (a.saysUnsent) Text(tr(a.unsent.sentence()), style = MaterialTheme.typography.bodyLarge)
                    }
                },
                confirmButton = {
                    QuestionYes(a.id to a.step, onClick = onAnyway) {
                        Text(tr(EncryptionRules.leaveConfirm(a.leave)), color = MaterialTheme.colorScheme.error)
                    }
                },
                dismissButton = { TextButton(onClick = onCancel) { Text(str(R.string.e2e_cancel)) } },
            )
        }
        LeaveStep.UNSENT -> AlertDialog(
            onDismissRequest = onCancel,
            title = { WholeWords(tr(a.unsent.title())) },
            text = {
                DialogText {
                    Text(label, style = MaterialTheme.typography.titleSmall, maxLines = 2)
                    Text(tr(a.unsent.sentence()), style = MaterialTheme.typography.bodyLarge)
                }
            },
            confirmButton = {
                QuestionYes(a.id to a.step, onClick = onAnyway) {
                    Text(tr(EncryptionRules.leaveConfirm(a.leave)), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = onCancel) { Text(str(R.string.e2e_cancel)) } },
        )
        LeaveStep.CONFIRM -> RemoveServerDialog(
            label,
            unsent = a.unsent.takeIf { a.saysUnsent },
            onConfirm = onRemove,
            onDismiss = onCancel,
        )
    }
}

/**
 * An encrypted room's body ([EncryptionRules.body]): the key (a clock while the keys are
 * awaited), the title and the line, and the action that opens the sheet or the save screen.
 * Alone (no rows yet) it stands in the middle; [compact] above the rows it is one strip (the
 * title, one line, the action), so that the rows keep the screen; where the strip is too narrow
 * for both, the action goes under the text ([LargeFont.keyActionUnder]).
 */
@Composable
fun EncryptedBodyView(core: AppCore, serverId: String, body: EncryptedRoomBody, modifier: Modifier = Modifier, compact: Boolean = false) {
    val opens = body.opens
    if (compact) {
        val scale = LocalDensity.current.fontScale
        val height = LocalWindowLayout.current.heightDp
        val action = @Composable { place: Modifier ->
            if (body.action != null && opens != null) {
                TextButton(onClick = { core.openEncryption(serverId, opens) }, modifier = place.heightIn(min = 48.dp)) { Text(tr(body.action)) }
            }
        }
        Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = modifier) {
            ByWidth { width ->
                val under = LargeFont.keyActionUnder(scale, width.value, height)
                Column(Modifier.padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp)) {
                    // Measured after the button under it, which is never cut.
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.weight(1f, fill = false)) {
                        Icon(
                            if (opens == null) AppIcons.Pending else AppIcons.EncryptionKey,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(20.dp),
                        )
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f).padding(vertical = 4.dp).semantics(mergeDescendants = true) { heading() }) {
                            Text(
                                tr(body.title),
                                style = MaterialTheme.typography.titleSmall,
                                maxLines = LargeFont.keyTitleLines(scale, height),
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                tr(body.text),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = LargeFont.keyLines(scale, height),
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (!under) action(Modifier)
                    }
                    if (under) action(Modifier.align(Alignment.End))
                }
            }
        }
        return
    }
    Column(
        modifier = modifier.padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            if (opens == null) AppIcons.Pending else AppIcons.EncryptionKey,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(48.dp),
        )
        Text(
            tr(body.title),
            style = MaterialTheme.typography.titleMedium,
            textAlign = TextAlign.Center,
            modifier = Modifier.semantics { heading() },
        )
        Text(
            tr(body.text),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (body.action != null && opens != null) {
            Button(onClick = { core.openEncryption(serverId, opens) }, modifier = Modifier.heightIn(min = 48.dp)) { Text(tr(body.action)) }
        }
    }
}

/**
 * A clip of [text] with the description extras [extras] (the sensitive mark: the system's
 * clipboard preview does not show it, `EXTRA_IS_SENSITIVE` by its value below API 33).
 */
internal fun clipOf(label: String?, text: String, extras: Map<String, Boolean>): ClipData {
    val clip = ClipData.newPlainText(label, text)
    if (extras.isNotEmpty()) {
        clip.description.extras = PersistableBundle().apply { for ((k, v) in extras) putBoolean(k, v) }
    }
    return clip
}

/** The composer's line of an encrypted room ([EncryptionRules.composer]), with its action when it has one. */
@Composable
fun EncryptionComposerLine(core: AppCore, serverId: String, line: EncryptionLine) {
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }) {
                Icon(AppIcons.Locked, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(8.dp))
                Text(
                    tr(line.text),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            val opens = line.opens
            if (line.action != null && opens != null) {
                TextButton(onClick = { core.openEncryption(serverId, opens) }, modifier = Modifier.heightIn(min = 48.dp)) { Text(tr(line.action)) }
            }
        }
    }
}

/**
 * The question in the composer's place ([EncryptionRules.question]): why, the one button, and
 * under them what is [typed], which stays as it is. A screen reader reads it in this order. A low
 * window scrolls it.
 */
@Composable
fun QuestionPanel(question: EncryptionQuestion, typed: String, session: RoomSession, clock: () -> Long) {
    val takesTap = rememberQuestionArming(question.why, clock)
    val busy by session.agreeing.collectAsStateWithLifecycle()
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp)) {
            QuestionText(question)
            Button(
                onClick = { if (takesTap()) session.writeUnencrypted(question.why) },
                enabled = !busy,
                modifier = Modifier.align(Alignment.End).padding(top = 8.dp).heightIn(min = 48.dp),
            ) { Text(str(R.string.e2e_ask_agree)) }
            if (typed.isNotBlank()) {
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                Text(
                    typed,
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = TYPED_LINES,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** How much of the typed text the question leaves in sight. */
private const val TYPED_LINES = 4

/** The question's words, read as one before its button. */
@Composable
fun QuestionText(question: EncryptionQuestion) {
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }) {
        Text(tr(question.text), style = MaterialTheme.typography.bodyMedium)
        question.help?.let {
            Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

/** Whether a tap on the button of the question [why] (or of another thing it says yes to) counts now ([QuestionArming]): the window it stands in has had the user long enough. */
@Composable
fun rememberQuestionArming(why: Any?, clock: () -> Long): () -> Boolean {
    val window = LocalWindowInfo.current
    val arming = remember(why, window) { QuestionArming(clock) }
    LaunchedEffect(arming) { snapshotFlow { window.isWindowFocused }.collect(arming::seen) }
    return arming::takesTap
}

/** The key mark of an encrypted room's header, said as "Encrypted". */
@Composable
fun EncryptedRoomMark() {
    val label = str(R.string.e2e_encrypted_room)
    Icon(
        AppIcons.EncryptionKey,
        contentDescription = label,
        tint = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.size(12.dp).semantics { contentDescription = label },
    )
}
