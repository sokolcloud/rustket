package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ScreenRules
import io.github.sokolcloud.rustket.app.StartState
import io.github.sokolcloud.rustket.app.TimedSnapshot

/**
 * The app's frame: decides the screen from the core's state ([ScreenRules]), the top bar with
 * the workspace menu, the messages, and the dialogs that can show over any screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppShell(core: AppCore, diagnostics: @Composable () -> Unit) {
    ProvideTexts {
        val start by core.lifecycle.state.collectAsStateWithLifecycle()
        val nav by core.nav.collectAsStateWithLifecycle()
        val accounts by core.accounts.collectAsStateWithLifecycle()
        val ids = accounts.map { it.serverId }
        val entry = ScreenRules.selectedEntry(nav, accounts) { it.serverId }
        val timed: TimedSnapshot? = entry?.let { e -> key(e) { e.timed.collectAsStateWithLifecycle().value } }
        val screen = ScreenRules.decide(start, nav, ids, timed?.snapshot?.phase, core.debug)
        BackHandler(enabled = ScreenRules.back(nav, screen) != null) { core.back(screen) }

        if (screen == Screen.Diagnostics) {
            diagnostics()
            return@ProvideTexts
        }

        var removing by rememberSaveable { mutableStateOf<String?>(null) }
        val snackbar = remember { SnackbarHostState() }
        Messages(core, snackbar)

        Scaffold(
            topBar = {
                TopAppBar(
                    title = {
                        val title = when (screen) {
                            is Screen.AddServer -> str(R.string.add_server_title)
                            else -> entry?.let(core::label) ?: str(R.string.app_name)
                        }
                        // The title is the workspace switcher: no action beside it squeezes the
                        // name (long labels, large fonts).
                        if (start == StartState.Started && (accounts.isNotEmpty() || core.debug)) {
                            // Removing applies to the account on screen, not one hidden behind
                            // "add server".
                            val removable = entry?.takeIf { screen !is Screen.AddServer }
                            WorkspaceMenu(core, title, accounts, entry, removable, onRemove = { removing = it.serverId })
                        } else {
                            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    },
                )
            },
            snackbarHost = { SnackbarHost(snackbar) },
        ) { padding ->
            Body(core, screen, entry, timed, padding, onRemove = { removing = it })
        }

        // A confirmation shows over the account's screens, from its state (never from a notice
        // alone), keyed by its id so that a new one starts the accept delay again.
        val confirmation = timed?.snapshot?.login?.confirmation
        if (entry != null && confirmation != null && screen !is Screen.AddServer) {
            key(confirmation.id) { ConfirmDialog(core, entry, confirmation) }
        }
        val warning by core.warning.collectAsStateWithLifecycle()
        warning?.let { WarningDialog(it, onDismiss = core::dismissWarning) }
        val toRemove = removing?.let { id -> accounts.firstOrNull { it.serverId == id } }
        if (toRemove != null) {
            RemoveServerDialog(
                core.label(toRemove),
                onConfirm = {
                    removing = null
                    core.removeServer(toRemove.serverId)
                },
                onDismiss = { removing = null },
            )
        }
    }
}

@Composable
private fun Body(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    // Each account's screens are their own composition: nothing typed for one workspace (a
    // password, a code) may stay in a field when another workspace is shown.
    val account = when (screen) {
        is Screen.Restoring -> screen.serverId
        is Screen.WaitingForSecrets -> screen.serverId
        is Screen.Login -> screen.serverId
        is Screen.Home -> screen.serverId
        is Screen.Failed -> screen.serverId
        Screen.Starting, is Screen.StartFailed, is Screen.AddServer, Screen.Diagnostics -> null
    }
    key(account) { Screens(core, screen, entry, timed, padding, onRemove) }
}

@Composable
private fun Screens(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    when (screen) {
        Screen.Starting -> ScreenColumn(padding) { Progress(str(R.string.mobile_app_starting)) }
        is Screen.StartFailed -> ScreenColumn(padding) {
            ErrorLine(tr(screen.error))
            Button(onClick = core.lifecycle::retryStart) { Text(str(R.string.login_retry)) }
        }
        is Screen.AddServer -> AddServerScreen(
            core,
            screen.request,
            screen.cancellable,
            onCancel = core::closeAddServer,
            padding = padding,
        )
        is Screen.Restoring -> RestoringScreen(core, screen.serverId, padding)
        is Screen.WaitingForSecrets -> WaitingForSecretsScreen(core, screen.serverId, padding)
        is Screen.Failed -> FailedScreen(core, screen.serverId, screen.error, padding)
        is Screen.Login -> if (entry != null && timed != null) LoginScreen(core, entry, timed.snapshot, padding)
        is Screen.Home -> if (entry != null && timed != null) {
            HomeScreen(core, entry, timed, onRemove = { onRemove(entry.serverId) }, padding = padding)
        }
        Screen.Diagnostics -> Unit
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkspaceMenu(
    core: AppCore,
    title: String,
    accounts: List<AccountEntry>,
    selected: AccountEntry?,
    removable: AccountEntry?,
    onRemove: (AccountEntry) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    val menuLabel = str(R.string.mobile_menu_workspaces)
    Box {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.clickable(onClickLabel = menuLabel, role = Role.Button) { open = true },
        ) {
            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            ExposedDropdownMenuDefaults.TrailingIcon(expanded = open)
        }
        WorkspaceItems(core, open, onClose = { open = false }, accounts, selected, removable, onRemove)
    }
}

@Composable
private fun WorkspaceItems(
    core: AppCore,
    open: Boolean,
    onClose: () -> Unit,
    accounts: List<AccountEntry>,
    selected: AccountEntry?,
    removable: AccountEntry?,
    onRemove: (AccountEntry) -> Unit,
) {
    DropdownMenu(expanded = open, onDismissRequest = onClose) {
        for (account in accounts) {
            DropdownMenuItem(
                modifier = Modifier.semantics { this.selected = account === selected },
                text = {
                    Column {
                        Text(account.label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            account.info.url,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                leadingIcon = { RadioButton(selected = account === selected, onClick = null) },
                onClick = {
                    onClose()
                    core.select(account.serverId)
                },
            )
        }
        if (accounts.isNotEmpty()) HorizontalDivider()
        DropdownMenuItem(
            text = { Text(str(R.string.rail_add_server)) },
            onClick = {
                onClose()
                core.openAddServer()
            },
        )
        if (removable != null) {
            DropdownMenuItem(
                text = { Text(str(R.string.status_menu_remove_server)) },
                onClick = {
                    onClose()
                    onRemove(removable)
                },
            )
        }
        if (core.debug) {
            DropdownMenuItem(
                text = { Text(str(R.string.diag_title)) },
                onClick = {
                    onClose()
                    core.showDiagnostics(true)
                },
            )
        }
    }
}

/** Shows the core's messages one at a time; each is removed once it has been shown. */
@Composable
private fun Messages(core: AppCore, snackbar: SnackbarHostState) {
    val messages by core.messages.collectAsStateWithLifecycle()
    val first = messages.firstOrNull()
    val resolver = LocalTexts.current
    LaunchedEffect(first?.id) {
        if (first == null) return@LaunchedEffect
        snackbar.showSnackbar(resolver.resolve(first.text), withDismissAction = true, duration = SnackbarDuration.Long)
        core.consumeMessage(first.id)
    }
}
