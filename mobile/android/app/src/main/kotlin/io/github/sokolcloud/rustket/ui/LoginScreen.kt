package io.github.sokolcloud.rustket.ui

import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.LoginRules
import io.github.sokolcloud.rustket.app.LoginText
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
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
        Text(str(R.string.login_title, login.siteName), style = MaterialTheme.typography.headlineSmall)
        Text(
            entry.info.url,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        (snapshot.phase as? AccountPhase.SignedOut)?.reason?.let { reason ->
            StatusText.signedOut(reason)?.let { Notice(tr(it)) }
        }
        error?.let { ErrorLine(tr(it)) }
        val prompt = login.twoFactor
        val browser = login.browser
        if (prompt != null) TwoFactorPanel(core, entry, prompt, locked)
        if (browser != null) BrowserPanel(core, entry, browser, locked)
        if (prompt == null && browser == null) OptionsPanel(core, id, login, locked)
    }
}

@Composable
private fun Notice(text: String) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(text, modifier = Modifier.padding(12.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun OptionsPanel(core: AppCore, id: String, login: LoginScreen, locked: Boolean) {
    val options = login.options
    val optionsError = login.optionsError
    if (optionsError != null) {
        ErrorLine(tr(text("mobile.login.options_failed", "error" to ErrorText.of(optionsError))))
        OutlinedButton(onClick = { core.reloadLoginOptions(id) }, enabled = !locked) {
            Text(str(R.string.login_retry))
        }
    }
    if (options == null) {
        if (optionsError == null) Progress(str(R.string.mobile_login_options_loading))
        return
    }
    if (options.form) PasswordForm(core, id, options, locked)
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
private fun PasswordForm(core: AppCore, id: String, options: LoginOptions, locked: Boolean) {
    // The user name survives a rotation; the password lives only in this composition (not in
    // the saved state) and is cleared as soon as it is sent.
    var user by rememberSaveable { mutableStateOf("") }
    val password = remember { TextFieldState() }
    val canSend = !locked && user.isNotBlank() && password.text.isNotEmpty()
    fun send() {
        if (!canSend) return
        val secret = password.text.toString()
        password.clearText()
        core.loginPassword(id, user.trim(), secret)
    }
    OutlinedTextField(
        value = user,
        onValueChange = { user = it },
        modifier = Modifier.fillMaxWidth(),
        enabled = !locked,
        singleLine = true,
        label = { Text(str(if (options.ldap) R.string.login_ldap_user else R.string.login_user)) },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Email,
            imeAction = ImeAction.Next,
        ),
    )
    SecretField(password, str(R.string.login_password), enabled = !locked, onDone = ::send)
    if (locked) {
        Progress(str(R.string.login_sign_in))
    } else {
        Button(onClick = { send() }, enabled = canSend, modifier = Modifier.fillMaxWidth()) {
            Text(str(R.string.login_sign_in))
        }
    }
}

@Composable
private fun TwoFactorPanel(core: AppCore, entry: AccountEntry, prompt: TwoFactorPrompt, locked: Boolean) {
    val id = entry.serverId
    val resending by entry.resending.collectAsStateWithLifecycle()
    // The code (or, for the Password method, the password) is cleared as soon as it is sent.
    var code by remember(prompt.method) { mutableStateOf("") }
    val secret = remember(prompt.method) { TextFieldState() }
    val isPassword = prompt.method == TwoFactorMethod.PASSWORD
    val context = LocalContext.current
    val canSend = !locked && (if (isPassword) secret.text.isNotEmpty() else code.isNotBlank())
    fun send() {
        if (!canSend) return
        val answer = if (isPassword) secret.text.toString() else code.trim()
        code = ""
        secret.clearText()
        core.submitCode(id, answer)
    }
    Text(str(R.string.login_tfa_title), style = MaterialTheme.typography.titleMedium)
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
    val timeFormat = remember(context) { DateFormat.getTimeFormat(context) }
    LoginText.codeExpiry(prompt, wallNow) { timeFormat.format(Date(it)) }?.let {
        Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (isPassword) {
        SecretField(secret, str(R.string.login_password), enabled = !locked, onDone = ::send)
    } else {
        OutlinedTextField(
            value = code,
            onValueChange = { code = it },
            modifier = Modifier.fillMaxWidth(),
            enabled = !locked,
            singleLine = true,
            label = { Text(str(R.string.login_tfa_code)) },
            keyboardOptions = KeyboardOptions(
                autoCorrectEnabled = false,
                keyboardType = if (LoginRules.numericCode(prompt.method)) KeyboardType.Number else KeyboardType.Ascii,
                imeAction = ImeAction.Done,
            ),
            keyboardActions = KeyboardActions(onDone = { send() }),
        )
    }
    if (locked) {
        Progress(str(R.string.login_tfa_verify))
    } else {
        Button(onClick = { send() }, enabled = canSend, modifier = Modifier.fillMaxWidth()) {
            Text(str(R.string.login_tfa_verify))
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (prompt.method == TwoFactorMethod.EMAIL) {
            TextButton(onClick = { core.resendCode(id) }, enabled = !resending) { Text(str(R.string.login_tfa_resend)) }
        }
        TextButton(onClick = { core.cancelLogin(id) }) { Text(str(R.string.login_cancel)) }
    }
}

/** A password field whose text is never part of the saved state. */
@Composable
private fun SecretField(state: TextFieldState, label: String, enabled: Boolean, onDone: () -> Unit) {
    OutlinedSecureTextField(
        state = state,
        modifier = Modifier.fillMaxWidth(),
        enabled = enabled,
        label = { Text(label) },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
        onKeyboardAction = { onDone() },
    )
}

@Composable
private fun BrowserPanel(core: AppCore, entry: AccountEntry, completion: BrowserCompletion, locked: Boolean) {
    val pending by entry.browser.collectAsStateWithLifecycle()
    val id = entry.serverId
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(str(R.string.mobile_login_pending_title), style = MaterialTheme.typography.titleMedium)
            Text(tr(LoginText.pending(completion)), style = MaterialTheme.typography.bodyMedium)
            if (LoginText.offerContinue(completion, pending?.offerContinue == true)) {
                Text(str(R.string.login_saml_browser_hint), style = MaterialTheme.typography.bodyMedium)
                Button(onClick = { core.continueFromBrowser(id) }, enabled = !locked) {
                    Text(str(R.string.login_saml_browser_continue))
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (pending != null) {
                    OutlinedButton(onClick = { core.openBrowserAgain(id) }) { Text(str(R.string.login_open_again)) }
                }
                TextButton(onClick = { core.cancelLogin(id) }) { Text(str(R.string.login_cancel)) }
            }
        }
    }
}
