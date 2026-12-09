package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.BuildLine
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
 * The account screen, from the room list's top bar: who is signed in where, the server's
 * version, the connection, the rule for marking rooms read (shared by every account), sign-out,
 * removing the workspace, the privacy policy and the third-party notices, (debug builds) the
 * diagnostics, and the line that names the build.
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
    val counting = snapshot.connection is Connection.Reconnecting || snapshot.sync is SyncStatus.Retrying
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
                    TextButton(onClick = { core.reconnect(entry.serverId) }) { Text(str(R.string.connection_retry)) }
                }
                sync?.let { Status(it) }
            }
        }
        val readRule by core.markReadOnOpen.collectAsStateWithLifecycle()
        readRule?.let { ReadRule(it, core::setMarkReadOnOpen) }
        LogoutButton(core, entry.serverId, signingOut)
        OutlinedButton(onClick = onRemove, modifier = Modifier.fillMaxWidth()) {
            Text(str(R.string.status_menu_remove_server))
        }
        PrivacyPolicy(core)
        TextButton(onClick = { core.openNotices(entry.serverId) }) { Text(str(R.string.legal_third_party)) }
        if (core.debug) {
            TextButton(onClick = { core.showDiagnostics(true) }) { Text(str(R.string.diag_title)) }
        }
        // Which build this is, for a tester to copy into a report.
        SelectionContainer {
            Text(
                BuildLine.text(core.versionName, core.revision),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** The app's privacy policy (Google Play asks for it inside the app), opened as the room's links are. */
@Composable
private fun PrivacyPolicy(core: AppCore) {
    val opener = rememberLinkOpener(core)
    TextButton(onClick = { opener.open(PRIVACY_POLICY_URL) }) { Text(str(R.string.legal_privacy)) }
}

/** Where the app's privacy policy is published. */
const val PRIVACY_POLICY_URL = "https://sokolcloud.github.io/rustket/privacy/"

/**
 * The rule for marking rooms read (`mark_read_on_open`, shared with every account and the
 * desktop, which the caption says): when a room is on screen ([onOpen] true), or once its
 * first unread message was.
 */
@Composable
private fun ReadRule(onOpen: Boolean, onChange: (Boolean) -> Unit) {
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(vertical = 8.dp).selectableGroup()) {
            Text(
                str(R.string.mobile_settings_read_rule),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp).semantics { heading() },
            )
            Text(
                str(R.string.mobile_settings_read_rule_scope),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
            )
            RuleLine(str(R.string.mobile_settings_read_rule_on_seen), !onOpen) { onChange(false) }
            RuleLine(str(R.string.mobile_settings_read_rule_on_open), onOpen) { onChange(true) }
        }
    }
}

@Composable
private fun RuleLine(label: String, selected: Boolean, onSelect: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .selectable(selected = selected, role = Role.RadioButton, onClick = onSelect)
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        RadioButton(selected = selected, onClick = null)
        Spacer(Modifier.width(16.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge)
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
