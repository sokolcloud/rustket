package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.RoomPhase
import io.github.sokolcloud.rustket.app.RoomScreenRules
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.SearchState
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
        BackHandler(enabled = ScreenRules.back(nav, screen) != null) { core.backFrom(screen) }
        // The account screen keeps its place while the notices or the diagnostics are in front
        // (and across rotation); opened again, it starts at the top.
        val accountScroll = rememberSaveable(nav.accountScreen, saver = ScrollState.Saver) { ScrollState(0) }

        if (screen == Screen.Diagnostics) {
            diagnostics()
            return@ProvideTexts
        }

        var removing by rememberSaveable { mutableStateOf<String?>(null) }
        var prefsOpen by rememberSaveable { mutableStateOf(false) }
        // The sheet belongs to the list: leaving it (a link opening a room) closes it.
        LaunchedEffect(screen is Screen.Home) { if (screen !is Screen.Home) prefsOpen = false }
        val snackbar = remember { SnackbarHostState() }
        Messages(core, snackbar)
        val search = entry?.let { e -> key(e) { e.search.collectAsStateWithLifecycle().value } }
        val roomState = when {
            entry == null -> null
            screen is Screen.Room -> roomState(core, entry, screen.rid)
            screen is Screen.Thread -> roomState(core, entry, screen.rid)
            screen is Screen.ThreadList -> roomState(core, entry, screen.rid)
            else -> null
        }

        Scaffold(
            topBar = {
                val switcher: @Composable () -> Unit = {
                    val title = when (screen) {
                        is Screen.AddServer -> str(R.string.add_server_title)
                        else -> entry?.let(core::label) ?: str(R.string.app_name)
                    }
                    // The title is the workspace switcher.
                    if (start == StartState.Started && (accounts.isNotEmpty() || core.debug)) {
                        // Removing applies to the account on screen, not one hidden behind
                        // "add server" or a room.
                        val removable = entry?.takeIf { screen !is Screen.AddServer && screen !is Screen.Room && screen !is Screen.Thread && screen !is Screen.ThreadList }
                        WorkspaceMenu(core, title, accounts, entry, removable, onRemove = { removing = it.serverId })
                    } else {
                        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                when {
                    screen is Screen.Home && entry != null && search != null -> SearchBar(core, entry, search)
                    screen is Screen.Home && entry != null -> TopAppBar(
                        title = switcher,
                        actions = {
                            IconAction(AppIcons.Search, str(R.string.sidebar_search)) { core.openSearch(entry.serverId) }
                            IconAction(AppIcons.Tune, str(R.string.mobile_rooms_view_title)) { prefsOpen = true }
                            IconAction(AppIcons.Account, str(R.string.account_title)) { core.openAccountScreen(entry.serverId) }
                        },
                    )
                    screen is Screen.Room && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { RoomTitle(core, screen.serverId, roomState) },
                        actions = { ThreadsAction(core, screen) },
                    )
                    screen is Screen.Thread && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { ThreadTitle(core, screen) },
                        actions = { ThreadBellAction(core, screen) },
                    )
                    screen is Screen.ThreadList && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { ThreadListTitle(roomState) },
                    )
                    screen is Screen.Account -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = switcher,
                    )
                    screen is Screen.Notices -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = {
                            Text(
                                str(R.string.legal_third_party),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    else -> TopAppBar(title = switcher)
                }
            },
            // Above the keyboard, where a sentence can be read.
            snackbarHost = { SnackbarHost(snackbar, modifier = Modifier.imePadding()) },
        ) { padding ->
            // The room is covered by a dialog of the app (it is not visible then).
            val warningShown = core.warning.collectAsStateWithLifecycle().value != null
            val covered = timed?.snapshot?.login?.confirmation != null || warningShown || removing != null
            Body(core, screen, entry, timed, roomState, covered, accountScroll, padding, onRemove = { removing = it })
        }
        val prefs by core.prefs.collectAsStateWithLifecycle()
        val shownPrefs = prefs
        if (prefsOpen && shownPrefs != null && screen is Screen.Home) {
            PrefsSheet(shownPrefs, onChange = core::setPrefs, onDismiss = { prefsOpen = false })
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

/** The room screen's room, from the account's list or the row that was tapped. */
@Composable
private fun roomState(core: AppCore, entry: AccountEntry, rid: String): RoomScreenState = key(entry) {
    val view by entry.view.collectAsStateWithLifecycle()
    val openRow by entry.openRow.collectAsStateWithLifecycle()
    val session by core.session.collectAsStateWithLifecycle()
    val phase = session?.takeIf { it.key == OpenRoom(entry.serverId, rid) }?.phase?.collectAsStateWithLifecycle()?.value
    RoomScreenRules.state(rid, view, openRow, held = phase == RoomPhase.Open)
}

@Composable
private fun IconAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    IconButton(onClick = onClick) { Icon(icon, contentDescription = label) }
}

/** The search field in place of the top bar; back and the arrow close the search. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchBar(core: AppCore, entry: AccountEntry, search: SearchState) {
    val close = { core.closeSearch(entry.serverId) }
    BackHandler(onBack = close)
    // The field's own state, so that typing never waits for a flow; the core gets each change.
    var value by remember(entry) { mutableStateOf(TextFieldValue(search.query, TextRange(search.query.length))) }
    val focus = remember { FocusRequester() }
    // The keyboard comes up when the search opens, not again after a rotation or a room visit.
    LaunchedEffect(entry) {
        if (core.takeSearchFocus(entry.serverId)) focus.requestFocus()
    }
    TopAppBar(
        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back), close) },
        title = {
            TextField(
                value = value,
                onValueChange = {
                    value = it
                    core.typeSearch(entry.serverId, it.text)
                },
                placeholder = { Text(str(R.string.sidebar_search)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        },
        actions = {
            if (value.text.isNotEmpty()) {
                IconAction(AppIcons.Close, str(R.string.search_clear)) {
                    value = TextFieldValue("")
                    core.typeSearch(entry.serverId, "")
                    // Typing goes on in the field (also when it did not have the focus).
                    focus.requestFocus()
                }
            }
        },
    )
}

@Composable
private fun Body(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    roomState: RoomScreenState?,
    covered: Boolean,
    accountScroll: ScrollState,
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
        is Screen.Room -> screen.serverId
        is Screen.Thread -> screen.serverId
        is Screen.ThreadList -> screen.serverId
        is Screen.Account -> screen.serverId
        is Screen.Notices -> screen.serverId
        is Screen.Failed -> screen.serverId
        Screen.Starting, is Screen.StartFailed, is Screen.AddServer, Screen.Diagnostics -> null
    }
    key(account) { Screens(core, screen, entry, timed, roomState, covered, accountScroll, padding, onRemove) }
}

@Composable
private fun Screens(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    roomState: RoomScreenState?,
    covered: Boolean,
    accountScroll: ScrollState,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    // Held above the screens of this account: the list keeps its place while a room or the
    // account screen is in front, across rotation and a process restart; a new user signed in
    // here starts at the top.
    val user = entry?.let { e -> key(e) { e.infoFlow.collectAsStateWithLifecycle().value.username } }
    val listState = rememberSaveable(user, saver = LazyListState.Saver) { LazyListState() }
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
        is Screen.Home -> if (entry != null && timed != null) RoomListScreen(core, entry, timed, listState, padding)
        is Screen.Room -> if (roomState != null && entry != null) RoomScreen(core, entry, screen, roomState, covered, padding)
        // Keyed: another thread is a screen of its own.
        is Screen.Thread -> if (roomState != null && entry != null) {
            key(screen.key) { ThreadScreen(core, entry, screen, roomState, covered, padding) }
        }
        is Screen.ThreadList -> if (roomState != null && entry != null) ThreadListScreen(core, entry, screen, roomState, padding)
        is Screen.Account -> if (entry != null && timed != null) {
            AccountScreen(core, entry, timed, onRemove = { onRemove(entry.serverId) }, scroll = accountScroll, padding = padding)
        }
        is Screen.Notices -> NoticesScreen(padding)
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
