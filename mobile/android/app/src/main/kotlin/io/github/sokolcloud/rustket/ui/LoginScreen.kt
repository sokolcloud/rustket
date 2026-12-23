package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.app.DeleteRules
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.LoginErrorAt
import io.github.sokolcloud.rustket.app.LoginRules
import io.github.sokolcloud.rustket.app.LoginText
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginOptions
import io.github.sokolcloud.rustket.ffi.LoginScreen
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt
import java.util.Date
import kotlinx.coroutines.delay

/** The login screen, drawn from the account's `LoginScreen` state. */
@Composable
fun LoginScreen(core: AppCore, entry: AccountEntry, snapshot: AccountSnapshot, padding: PaddingValues) {
    val login = snapshot.login ?: return
    val id = entry.serverId
    val inFlight by entry.inFlight.collectAsStateWithLifecycle()
    val error by entry.error.collectAsStateWithLifecycle()
    val locked = LoginRules.locked(login, inFlight > 0)
    BackHandler(enabled = LoginRules.backCancelsLogin(login)) { core.cancelLogin(id) }

    ScreenColumn(padding) {
        Text(str(R.string.login_title, login.siteName), style = MaterialTheme.typography.headlineSmall, modifier = Modifier.semantics { heading() })
        Text(
            entry.info.url,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        // During and after this account's deletion, or after its own keys' reset: their words, whatever reason the server gave.
        val deleted by entry.deleted.collectAsStateWithLifecycle()
        val deleting by entry.deletion.running.collectAsStateWithLifecycle()
        val unsure by entry.deletionUnsure.collectAsStateWithLifecycle()
        val keysReset by entry.keysReset.collectAsStateWithLifecycle()
        (snapshot.phase as? AccountPhase.SignedOut)?.let { phase ->
            // A line of its own for each: "is being deleted" and "was deleted" can follow each other quickly.
            DeleteRules.signedOutLine(deleted, deleting, unsure, phase.reason, keysReset)?.let { key(it) { Notice(tr(it)) } }
        }
        if (LoginRules.errorAt(login) == LoginErrorAt.TOP) FormError(error)
        val prompt = login.twoFactor
        val browser = login.browser
        if (prompt != null) TwoFactorPanel(core, entry, prompt, error, locked)
        if (browser != null) BrowserPanel(core, entry, browser, error, locked)
        if (prompt == null && browser == null) OptionsPanel(core, id, login, error, locked)
    }
}

/** Why the last try failed: directly above the button that tries again, and in view. */
@Composable
private fun FormError(error: LocalizedText?) {
    if (error != null) Box(Modifier.intoViewWhen(error)) { ErrorLine(tr(error)) }
}

/** Why the account is signed out: said when it appears (the screen may change under the person). */
@Composable
private fun Notice(text: String) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(text, modifier = Modifier.padding(12.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun OptionsPanel(core: AppCore, id: String, login: LoginScreen, error: LocalizedText?, locked: Boolean) {
    val options = login.options
    val optionsError = login.optionsError
    // "Retry" goes away with the tap: only then is the loading said.
    var retried by remember { mutableStateOf(false) }
    if (optionsError != null) {
        ErrorLine(tr(text("mobile.login.options_failed", "error" to ErrorText.of(optionsError))))
        OutlinedButton(
            onClick = {
                retried = true
                core.reloadLoginOptions(id)
            },
            enabled = !locked,
        ) {
            Text(str(R.string.login_retry))
        }
    }
    if (options == null) {
        if (optionsError == null) Progress(str(R.string.mobile_login_options_loading), live = retried)
        return
    }
    if (options.form) PasswordForm(core, id, options, error, locked)
    if (options.form) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
            HorizontalDivider(modifier = Modifier.weight(1f))
            Text(str(R.string.login_or), modifier = Modifier.padding(horizontal = 12.dp))
            HorizontalDivider(modifier = Modifier.weight(1f))
        }
    }
    for (service in options.services) {
        OutlinedButton(
            onClick = { core.beginBrowserLogin(id, service) },
            enabled = !locked,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(str(R.string.login_continue_with, service.label))
        }
    }
    OutlinedButton(
        onClick = { core.beginBrowserLogin(id, null) },
        enabled = !locked,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(str(R.string.login_browser))
    }
}

@Composable
private fun PasswordForm(core: AppCore, id: String, options: LoginOptions, error: LocalizedText?, locked: Boolean) {
    // The user name survives a rotation; the password lives only in this composition (not in
    // the saved state) and is cleared as soon as it is sent.
    var user by rememberSaveable { mutableStateOf("") }
    val password = remember { TextFieldState() }
    val passwordFocus = remember { FocusRequester() }
    val complete = user.isNotBlank() && password.text.isNotEmpty()
    val signingIn = str(R.string.mobile_login_signing_in)
    val say = rememberSay()
    fun send() {
        if (!SubmitRules.takesTap(locked, complete)) return
        val secret = password.text.toString()
        password.clearText()
        core.loginPassword(id, user.trim(), secret)
    }
    OutlinedTextField(
        value = user,
        onValueChange = { user = it },
        modifier = Modifier.fillMaxWidth().wholeInView().semantics { contentType = ContentType.Username + ContentType.EmailAddress },
        enabled = fieldEnabled(locked),
        readOnly = locked,
        singleLine = true,
        label = { Text(str(if (options.ldap) R.string.login_ldap_user else R.string.login_user)) },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Email,
            imeAction = ImeAction.Next,
        ),
    )
    SecretField(
        password,
        str(R.string.login_password),
        locked,
        passwordFocus,
        error = error?.takeIf { LoginRules.refusesField(LoginErrorAt.PASSWORD, it) },
        onDone = {
            // From the keyboard the button is not the one with the focus: its busy state would not be read.
            if (SubmitRules.takesTap(locked, complete)) say(signingIn)
            send()
        },
    )
    FormError(error)
    SubmitButton(
        str(R.string.login_sign_in),
        signingIn,
        busy = locked,
        enabled = complete,
        onClick = ::send,
        // A failed try emptied the password, which turns the button off: on to what is to be typed again.
        modifier = Modifier.fillMaxWidth().focusGoesOn(SubmitRules.enabled(locked, complete)) { passwordFocus.requestFocus() },
    )
}

@Composable
private fun TwoFactorPanel(core: AppCore, entry: AccountEntry, prompt: TwoFactorPrompt, error: LocalizedText?, locked: Boolean) {
    val id = entry.serverId
    val resending by entry.resending.collectAsStateWithLifecycle()
    // The code (or, for the Password method, the password) is cleared as soon as it is sent.
    var code by remember(prompt.method) { mutableStateOf("") }
    val secret = remember(prompt.method) { TextFieldState() }
    val codeFocus = remember { FocusRequester() }
    val isPassword = prompt.method == TwoFactorMethod.PASSWORD
    val complete = if (isPassword) secret.text.isNotEmpty() else code.isNotBlank()
    val checking = str(R.string.mobile_login_checking_code)
    val say = rememberSay()
    fun send() {
        if (!SubmitRules.takesTap(locked, complete)) return
        val answer = if (isPassword) secret.text.toString() else code.trim()
        code = ""
        secret.clearText()
        core.submitCode(id, answer)
    }
    val sendFromKeyboard = {
        if (SubmitRules.takesTap(locked, complete)) say(checking)
        send()
    }
    val refused = error?.takeIf { LoginRules.refusesField(LoginErrorAt.CODE, it) }
    val title = str(R.string.login_tfa_title)
    Column(Modifier.semantics { paneTitle = title }, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
        Text(tr(LoginText.twoFactorHelp(prompt)), style = MaterialTheme.typography.bodyMedium)
        // The expiry is a wall-clock time; the line turns into "expired" when it passes.
        var wallNow by remember { mutableLongStateOf(System.currentTimeMillis()) }
        LaunchedEffect(prompt.expiresAtMs) {
            wallNow = System.currentTimeMillis()
            val expires = prompt.expiresAtMs ?: return@LaunchedEffect
            if (expires > wallNow) {
                delay(expires - wallNow)
                wallNow = System.currentTimeMillis()
            }
        }
        val locale = LocalConfiguration.current.locales[0]
        val is24 = LocalIs24.current
        val timeFormat = remember(locale, is24) { android.icu.text.DateFormat.getInstanceForSkeleton(ClockRules.hours(is24), locale) }
        LoginText.codeExpiry(prompt, wallNow) { timeFormat.format(Date(it)) }?.let {
            // Said only when the time is up.
            val live = if (LoginRules.saysExpiry(it)) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier
            Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = live)
        }
        if (isPassword) {
            SecretField(secret, str(R.string.login_password), locked, codeFocus, refused, onDone = sendFromKeyboard)
        } else {
            val why = refused?.takeIf { code.isEmpty() }?.let { tr(it) }
            val hint = ContentType(LoginRules.codeHint(prompt.method))
            OutlinedTextField(
                value = code,
                onValueChange = { code = it },
                modifier = Modifier.fillMaxWidth().wholeInView().focusRequester(codeFocus).semantics {
                    contentType = hint
                    if (why != null) error(why)
                },
                enabled = fieldEnabled(locked),
                readOnly = locked,
                singleLine = true,
                isError = why != null,
                label = { Text(str(R.string.login_tfa_code)) },
                keyboardOptions = KeyboardOptions(
                    autoCorrectEnabled = false,
                    keyboardType = if (LoginRules.numericCode(prompt.method)) KeyboardType.Number else KeyboardType.Ascii,
                    imeAction = ImeAction.Done,
                ),
                keyboardActions = KeyboardActions(onDone = { sendFromKeyboard() }),
            )
        }
        FormError(error)
        SubmitButton(
            str(R.string.login_tfa_verify),
            checking,
            busy = locked,
            enabled = complete,
            onClick = ::send,
            modifier = Modifier.fillMaxWidth().focusGoesOn(SubmitRules.enabled(locked, complete)) { codeFocus.requestFocus() },
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (prompt.method == TwoFactorMethod.EMAIL) {
                val sending = str(R.string.mobile_profile_code_sending)
                TextButton(
                    onClick = { if (!resending) core.resendCode(id) },
                    modifier = Modifier.semantics { if (resending) stateDescription = sending },
                ) { Text(str(R.string.login_tfa_resend)) }
            }
            TextButton(onClick = { core.cancelLogin(id) }) { Text(str(R.string.login_cancel)) }
        }
    }
}

/**
 * A password field whose text is never part of the saved state. While [locked] it takes no edit
 * ([fieldEnabled]). [focus] asks for it. [error]: why what it held was refused, until something is typed again.
 */
@Composable
private fun SecretField(state: TextFieldState, label: String, locked: Boolean, focus: FocusRequester, error: LocalizedText?, onDone: () -> Unit) {
    val held by rememberUpdatedState(locked)
    val input = remember { InputTransformation { if (held) revertAllChanges() } }
    val why = error?.takeIf { state.text.isEmpty() }?.let { tr(it) }
    OutlinedSecureTextField(
        state = state,
        enabled = fieldEnabled(locked),
        // Never shown (no toggle): accessibility reads bullets.
        modifier = Modifier.fillMaxWidth().wholeInView().focusRequester(focus).semantics { if (why != null) error(why) }.secretText(state, hidden = true),
        label = { Text(label) },
        isError = why != null,
        inputTransformation = input,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
        onKeyboardAction = { onDone() },
    )
}

@Composable
private fun BrowserPanel(core: AppCore, entry: AccountEntry, completion: BrowserCompletion, error: LocalizedText?, locked: Boolean) {
    val pending by entry.browser.collectAsStateWithLifecycle()
    val id = entry.serverId
    Card(modifier = Modifier.fillMaxWidth()) {
        val title = str(R.string.mobile_login_pending_title)
        Column(modifier = Modifier.semantics { paneTitle = title }.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            Text(tr(LoginText.pending(completion)), style = MaterialTheme.typography.bodyMedium)
            FormError(error)
            if (LoginText.offerContinue(completion, pending?.offerContinue == true)) {
                Text(str(R.string.login_saml_browser_hint), style = MaterialTheme.typography.bodyMedium)
                Button(onClick = { core.continueFromBrowser(id) }, enabled = !locked) {
                    Text(str(R.string.login_saml_browser_continue))
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (pending != null) {
                    OutlinedButton(onClick = { core.openBrowserAgain(id) }) { Text(str(R.string.login_open_again)) }
                }
                TextButton(onClick = { core.cancelLogin(id) }) { Text(str(R.string.login_cancel)) }
            }
        }
    }
}
