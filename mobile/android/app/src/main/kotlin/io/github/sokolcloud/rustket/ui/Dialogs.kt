package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ConfirmGate
import io.github.sokolcloud.rustket.app.LinkRoute
import io.github.sokolcloud.rustket.ffi.AccountConfirmation
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay

/**
 * "Sign in as …?" for a confirmation of the account's state. Accept works only after the
 * dialog has been on screen with the app in front for [ConfirmGate.DEFAULT_DELAY_MS]; a tap
 * outside does nothing, back refuses.
 */
@Composable
fun ConfirmDialog(core: AppCore, entry: AccountEntry, confirmation: AccountConfirmation) {
    val gate = remember { ConfirmGate() }
    var now by remember { mutableLongStateOf(core.clock()) }
    // A login call of this account in flight (this answer included) locks both buttons.
    val inFlight by entry.inFlight.collectAsStateWithLifecycle()
    val answering = inFlight > 0
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(confirmation.id, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            try {
                gate.shown(confirmation.id, core.clock())
                while (true) {
                    now = core.clock()
                    val wait = gate.msUntilEnabled(confirmation.id, now)
                    if (wait == 0L) break
                    delay(wait)
                }
                awaitCancellation()
            } finally {
                gate.hidden()
                now = core.clock()
            }
        }
    }
    val enabled = gate.acceptButtonEnabled(confirmation.id, now, answering)
    fun answer(accept: Boolean) {
        if (!gate.takesAnswer(accept, confirmation.id, core.clock(), answering)) return
        core.confirmAccount(entry.serverId, confirmation.id, accept)
    }
    AlertDialog(
        onDismissRequest = { answer(false) },
        properties = DialogProperties(dismissOnClickOutside = false),
        title = { Text(str(R.string.deeplink_confirm_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(str(R.string.deeplink_confirm_question), style = MaterialTheme.typography.bodyLarge)
                confirmation.username?.let { Text(str(R.string.mobile_confirm_username, it)) }
                confirmation.name?.let { Text(str(R.string.deeplink_confirm_display_name, it)) }
                Text(str(R.string.mobile_confirm_server, entry.info.url))
                Text(
                    str(R.string.mobile_confirm_warning),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { answer(true) }, enabled = enabled) { Text(str(R.string.deeplink_confirm_sign_in)) }
        },
        dismissButton = {
            TextButton(onClick = { answer(false) }, enabled = !answering) { Text(str(R.string.app_cancel)) }
        },
    )
}

@Composable
fun RemoveServerDialog(label: String, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(str(R.string.app_remove_title)) },
        text = { Text(str(R.string.app_remove_body, label)) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(str(R.string.app_remove_confirm)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_cancel)) } },
    )
}

@Composable
fun WarningDialog(warning: LinkRoute.Warning, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(tr(warning.title)) },
        text = { Text(tr(warning.body)) },
        confirmButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_close)) } },
    )
}
