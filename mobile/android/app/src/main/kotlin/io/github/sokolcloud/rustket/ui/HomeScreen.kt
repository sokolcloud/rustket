package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import io.github.sokolcloud.rustket.app.ErrorText
import io.github.sokolcloud.rustket.app.HomeText
import io.github.sokolcloud.rustket.app.RestoreRules
import io.github.sokolcloud.rustket.app.StatusLine
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.SyncStatus

/**
 * The account screen, from the room list's top bar: who is signed in where, the connection,
 * sign-out, removing the workspace and (debug builds) the diagnostics.
 */
@Composable
fun AccountScreen(
    core: AppCore,
    entry: AccountEntry,
    timed: TimedSnapshot,
    onRemove: () -> Unit,
    padding: PaddingValues,
) {
    val snapshot = timed.snapshot
    val counting = snapshot.connection is Connection.Reconnecting || snapshot.sync is SyncStatus.Retrying
    val now = rememberNow(core.clock, enabled = counting)
    val elapsed = (now - timed.receivedAtMs).coerceAtLeast(0)
    val connection = StatusText.connection(snapshot.phase, snapshot.connection, elapsed)
    val sync = StatusText.sync(snapshot.sync, snapshot.connection, elapsed)

    val info by entry.infoFlow.collectAsStateWithLifecycle()
    val signingOut by entry.signingOut.collectAsStateWithLifecycle()

    ScreenColumn(padding) {
        // The top bar keeps the workspace switcher; the screen says what it is.
        Text(
            str(R.string.account_title),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.semantics { heading() },
        )
        val me = snapshot.me
        HomeText.who(me, info)?.let {
            Text(str(R.string.mobile_home_signed_in_as, it), style = MaterialTheme.typography.headlineSmall)
        }
        (me?.username ?: info.username)?.let {
            Text(str(R.string.mobile_confirm_username, it), style = MaterialTheme.typography.bodyMedium)
        }
        val label = core.label(entry)
        Text(label, style = MaterialTheme.typography.titleMedium)
        // The label is the address itself when the name does not tell this workspace apart.
        if (label != info.url) {
            Text(info.url, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Status(connection)
                if (connection.retry) {
                    TextButton(onClick = { core.reconnect(entry.serverId) }) { Text(str(R.string.connection_retry)) }
                }
                sync?.let { Status(it) }
            }
        }
        LogoutButton(core, entry.serverId, signingOut)
        OutlinedButton(onClick = onRemove, modifier = Modifier.fillMaxWidth()) {
            Text(str(R.string.status_menu_remove_server))
        }
        if (core.debug) {
            TextButton(onClick = { core.showDiagnostics(true) }) { Text(str(R.string.diag_title)) }
        }
    }
}

/** `logout(false)`, locked while it runs (a second tap would be refused as not signed in). */
@Composable
private fun LogoutButton(core: AppCore, serverId: String, signingOut: Boolean) {
    OutlinedButton(
        onClick = { core.logout(serverId) },
        enabled = !signingOut,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(str(R.string.status_menu_logout))
    }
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
        ErrorLine(tr(text("mobile.account.failed", "error" to ErrorText.of(error))))
        Button(onClick = { core.reconnect(serverId) }) { Text(str(R.string.login_retry)) }
    }
}
