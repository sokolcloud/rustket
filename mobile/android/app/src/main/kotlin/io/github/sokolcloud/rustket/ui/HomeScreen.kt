package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.KeyRules
import io.github.sokolcloud.rustket.app.HomeText
import io.github.sokolcloud.rustket.app.RestoreRules
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.StatusLine
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.SyncStatus

/**
 * The account screen, from the room list's top bar: who is signed in where (with the own
 * status: [OwnHeader], "Set a status" and the sheet, [StatusSheetHost]), the way to the app's
 * settings ([AppSettingsScreen]: also the read rule, the legal texts, the diagnostics and the
 * build line), the server's version, the connection, sign-out and removing the workspace.
 */
@Composable
fun AccountScreen(
    core: AppCore,
    entry: AccountEntry,
    timed: TimedSnapshot,
    onRemove: () -> Unit,
    scroll: ScrollState,
    padding: PaddingValues,
) {
    val snapshot = timed.snapshot
    val counting = (snapshot.connection as? Connection.Reconnecting)?.retryInMs != null || snapshot.sync is SyncStatus.Retrying
    val now = rememberNow(core.clock, enabled = counting)
    val elapsed = (now - timed.receivedAtMs).coerceAtLeast(0)
    val connection = StatusText.connection(snapshot.phase, snapshot.connection, elapsed)
    val sync = StatusText.sync(snapshot.sync, snapshot.connection, elapsed)

    val info by entry.infoFlow.collectAsStateWithLifecycle()
    val signingOut by entry.signingOut.collectAsStateWithLifecycle()

    ScreenColumn(padding, scroll) {
        // The top bar keeps the workspace switcher; the screen says what it is.
        Text(
            str(R.string.account_title),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.semantics { heading() },
        )
        val me = snapshot.me
        if (me != null) {
            // Who is signed in, with the own status; a tap opens the status sheet.
            OwnHeader(core, entry, me)
            SetStatusRow(core, entry.serverId)
        } else {
            HomeText.who(me, info)?.let {
                Text(str(R.string.mobile_home_signed_in_as, it), style = MaterialTheme.typography.headlineSmall)
            }
            info.username?.let {
                Text(str(R.string.mobile_confirm_username, it), style = MaterialTheme.typography.bodyMedium)
            }
        }
        OutlinedButton(onClick = { core.openProfile(entry.serverId) }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Text(str(R.string.mobile_account_edit_profile))
        }
        OutlinedButton(onClick = { core.openAppSettings(entry.serverId) }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Text(str(R.string.settings_title))
        }
        // The account's end-to-end encryption: its state, and the sheet or the save screen where it has one.
        EncryptionRow(core, entry, snapshot.encryption)
        KeySectionRows(core, entry, snapshot.encryption, signedIn = KeyRules.signedIn(snapshot.phase))
        val label = core.label(entry)
        Text(label, style = MaterialTheme.typography.titleMedium)
        // The label is the address itself when the name does not tell this workspace apart.
        if (label != info.url) {
            Text(info.url, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        info.serverVersion?.let {
            Text(
                str(R.string.mobile_add_server_version, it),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Status(connection)
                if (connection.retry) {
                    RetryButton(core, entry)
                }
                sync?.let { Status(it) }
            }
        }
        LogoutButton(core, entry.serverId, signingOut)
        OutlinedButton(onClick = onRemove, modifier = Modifier.fillMaxWidth()) {
            Text(str(R.string.status_menu_remove_server))
        }
    }
}

/**
 * `logout(false)`, locked while it runs (a second tap would be refused as not signed in); first
 * the ask and the warning while a generated encryption passphrase waits ([AppCore.askLogout]).
 */
@Composable
private fun LogoutButton(core: AppCore, serverId: String, signingOut: Boolean) {
    val leave by core.leave.collectAsStateWithLifecycle()
    // Not disabled under its question either: the keyboard's focus comes back to it.
    SubmitButton(
        label = str(R.string.mobile_account_sign_out),
        busyLabel = str(R.string.mobile_account_signing_out),
        busy = signingOut,
        enabled = true,
        onClick = { if (leave == null) core.askLogout(serverId) },
        modifier = Modifier.fillMaxWidth(),
        outlined = true,
    )
}

@Composable
private fun Status(line: StatusLine) {
    Text(tr(line.text), style = MaterialTheme.typography.bodyLarge)
    line.detail?.let {
        Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/**
 * A saved account reads its token; `logout` is the way out if the store hangs, offered only
 * once the restore has lasted a while ([RestoreRules.offerLogout]).
 */
@Composable
fun RestoringScreen(core: AppCore, serverId: String, padding: PaddingValues) {
    val signingOut = core.entry(serverId)?.signingOut?.collectAsStateWithLifecycle()?.value ?: false
    val since = remember(serverId) { core.clock() }
    val now = rememberNow(core.clock, enabled = true, periodMs = 500)
    val offer = RestoreRules.offerLogout(now - since)
    ScreenColumn(padding) {
        Progress(str(R.string.mobile_account_restoring))
        if (offer) LogoutButton(core, serverId, signingOut)
    }
}

/**
 * The token is stored but unreadable now: retry, or sign out here (the token is forgotten,
 * not revoked) and sign in again from the login screen that follows.
 */
@Composable
fun WaitingForSecretsScreen(core: AppCore, serverId: String, padding: PaddingValues) {
    val signingOut = core.entry(serverId)?.signingOut?.collectAsStateWithLifecycle()?.value ?: false
    ScreenColumn(padding) {
        Text(str(R.string.mobile_account_waiting_secrets), style = MaterialTheme.typography.bodyLarge)
        Button(onClick = { core.reconnect(serverId) }) { Text(str(R.string.login_retry)) }
        LogoutButton(core, serverId, signingOut)
    }
}

@Composable
fun FailedScreen(core: AppCore, serverId: String, error: ErrorInfo, padding: PaddingValues) {
    ScreenColumn(padding) {
        ErrorLine(tr(SpokenRules.failed(error)), live = false)
        Button(onClick = { core.reconnect(serverId) }) { Text(str(R.string.login_retry)) }
    }
}
