package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.text.style.TextAlign
import io.github.sokolcloud.rustket.app.LastRoom
import io.github.sokolcloud.rustket.app.LayoutRules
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
import androidx.compose.material3.SnackbarResult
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.app.PaneNames
import io.github.sokolcloud.rustket.app.RoomSession
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.SheetRules
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Me
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.StatusRules
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.LastMedia
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.PickRules
import io.github.sokolcloud.rustket.app.RoomPhase
import io.github.sokolcloud.rustket.app.DirectoryRules
import io.github.sokolcloud.rustket.app.NewRules
import io.github.sokolcloud.rustket.app.NewScreen
import io.github.sokolcloud.rustket.app.RoomScreenRules
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.SearchState
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ScreenRules
import io.github.sokolcloud.rustket.app.StartState
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map

/**
 * The app's frame: decides the screen from the core's state ([ScreenRules]), the top bar with
 * the workspace menu, the messages, and the dialogs that can show over any screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppShell(core: AppCore, diagnostics: @Composable () -> Unit) {
    ProvideTexts { FileActionsHost(core) { Shell(core, diagnostics) } }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Shell(core: AppCore, diagnostics: @Composable () -> Unit) {
    run {
        val start by core.lifecycle.state.collectAsStateWithLifecycle()
        val nav by core.nav.collectAsStateWithLifecycle()
        val accounts by core.accounts.collectAsStateWithLifecycle()
        val ids = accounts.map { it.serverId }
        val entry = ScreenRules.selectedEntry(nav, accounts) { it.serverId }
        val timed: TimedSnapshot? = entry?.let { e -> key(e) { e.timed.collectAsStateWithLifecycle().value } }
        val terms by core.terms.collectAsStateWithLifecycle()
        val age by core.age.collectAsStateWithLifecycle()
        val screen = ScreenRules.decide(start, nav, ids, timed?.snapshot?.phase, core.debug, terms = terms.pending, age = age.closed)
        BackHandler(enabled = ScreenRules.back(nav, screen) != null) { core.backFrom(screen) }
        // The account screen keeps its place while the notices or the diagnostics are in front
        // (and across rotation); opened again, it starts at the top.
        val accountScroll = rememberSaveable(nav.accountScreen, saver = ScrollState.Saver) { ScrollState(0) }
        // The same of the app's settings (the notices and the diagnostics go over them; a new language remakes the activity).
        val settingsScroll = rememberSaveable(nav.appSettings, saver = ScrollState.Saver) { ScrollState(0) }

        if (screen == Screen.Diagnostics) {
            diagnostics()
            return@run
        }
        // The closed app's screen fills the window alone; the app's messages wait until it is open again.
        if (screen is Screen.AgeClosed) {
            AgeWindow(core, screen.why)
            return@run
        }
        // The terms fill the window alone: no list, no bar with the workspaces, no sheet or
        // dialog of an account over them.
        if (screen == Screen.Terms) {
            TermsWindow(core) { snackbar -> Messages(core, snackbar) }
            return@run
        }

        val window = rememberWindowLayout()
        val search = entry?.let { e -> key(e) { e.search.collectAsStateWithLifecycle().value } }
        // The room list's panes: beside the screen on a wide window (LayoutRules.twoPanes).
        val twoPanes = entry != null && timed != null && LayoutRules.twoPanes(window.widthDp, window.heightDp, screen)
        val listVisible = LayoutRules.listVisible(screen, twoPanes)
        var prefsOpen by rememberSaveable { mutableStateOf(false) }
        // The sheets belong to the list: whenever it is not on screen (a link opening a room on a
        // phone, a window too narrow for two panes, a remade activity at another screen) they
        // close, the first composition included. The "new" sheet and a room's sheet too.
        var newOpen by rememberSaveable { mutableStateOf(false) }
        LaunchedEffect(listVisible) {
            if (LayoutRules.listSheetsClose(listVisible)) {
                prefsOpen = false
                newOpen = false
                core.closeRoomSheet()
            }
        }
        // Beside a screen that is not the list, what the list opens first asks that screen
        // whether it may be left (its own question shows there; nothing opens while it holds).
        val beside = screen.takeIf { LayoutRules.listOpensAsk(twoPanes, it) }
        val listGate = remember(beside, core) { ListGate(beside, core::holdsLeave) }
        val snackbar = remember { SnackbarHostState() }
        val composerEdge = remember { ComposerEdge() }
        // Under the sheet that starts a call a message would be used up unseen.
        val calling = entry?.let { e -> key(e) { e.calls.sheet.collectAsStateWithLifecycle().value.open } } == true
        Messages(core, snackbar, hold = calling)
        val roomState = when {
            entry == null -> null
            screen is Screen.Room -> roomState(core, entry, screen.rid)
            screen is Screen.Thread -> roomState(core, entry, screen.rid)
            screen is Screen.ThreadList -> roomState(core, entry, screen.rid)
            // The search's bar names its room.
            screen is Screen.Search -> roomState(core, entry, screen.rid)
            screen is Screen.Panel -> roomState(core, entry, screen.rid)
            else -> null
        }
        // Held above the screens of this account: the list keeps its place while a room or the
        // account screen is in front, between one and two panes, across rotation and a process
        // restart; a new user signed in here starts at the top.
        val user = entry?.let { e -> key(e) { e.infoFlow.collectAsStateWithLifecycle().value.username } }
        val listState = key(entry?.serverId) { rememberSaveable(user, saver = LazyListState.Saver) { LazyListState() } }
        // The "new" button: on the list (not its search) while the abilities allow an entry; the
        // list keeps room under it for its last row.
        val newOffered = entry != null && search == null && timed != null && NewRules.offered(timed.snapshot.abilities)
        val onPrefs = { prefsOpen = true }
        val onNew = { newOpen = true }
        // A top bar without a field gives way in a short window with the keyboard up
        // (LayoutRules.topBarShown); derived, so that only a change of the answer recomposes.
        val ime = WindowInsets.ime
        val density = LocalDensity.current
        val keyboardDp = { with(density) { ime.getBottom(density).toDp() }.value.toInt() }
        val barShown by remember(screen, window.heightDp, search != null, ime, density) {
            derivedStateOf { LayoutRules.topBarShown(screen, window.heightDp, keyboardDp(), listSearch = search != null) }
        }

        val names = paneNames(core, screen, entry, timed, roomState)
        val texts = LocalTexts.current
        val title = SpokenRules.paneTitle(screen, names, placeholder = twoPanes, resolve = texts::resolve)
        // The keyboard goes back to the room's row in the list ([LastRoom]).
        val lastRoom = remember { LastRoom() }
        // A screen reader goes back to the card a picture was opened from, or to the message of a text ([LastMedia]).
        val lastMedia = remember { LastMedia() }
        SideEffect {
            lastRoom.seen(screen, twoPanes)
            lastMedia.seen(screen)
        }
        // Beside the list, a screen that takes another's place takes the reader's place with it: it
        // goes on in the same pane, not at the top of the list.
        val backStop = rememberReaderStop()
        val barField = rememberFieldPlace()
        var opened by remember { mutableStateOf<Screen?>(null) }
        LaunchedEffect(screen) {
            val first = opened == null
            opened = screen
            if (twoPanes && !first) backStop.takeLost()
            if (screen !is Screen.Viewer && screen !is Screen.Video && screen !is Screen.SelectText && screen !is Screen.Pick) {
                delay(CARDS_MS)
                lastMedia.forget()
            }
        }
        // Keyed: the place of what follows does not depend on what is above it. A `Scaffold` keeps the key of its
        // place as it was when it was made, and what its screens save goes by that: one made before the first
        // account was there (a server just added) saved the typed user name where the turned activity did not look.
        key("frame") { CompositionLocalProvider(LocalWindowLayout provides window) {
            CompositionLocalProvider(LocalLastRoom provides lastRoom, LocalLastMedia provides lastMedia, LocalBackStop provides backStop, LocalBarField provides barField, LocalComposerEdge provides composerEdge) { Box(Modifier.fillMaxSize()) {
                Row(Modifier.fillMaxSize()) {
                    // The list pane's place is always here, empty in one pane, so that the
                    // screen's pane keeps its place (and its state) when the panes change.
                    Box(if (twoPanes) Modifier.fillMaxHeight() else Modifier) {
                        if (twoPanes && entry != null && timed != null) {
                            val listBarShown by remember(entry, window.heightDp, search != null, ime, density) {
                                derivedStateOf {
                                    LayoutRules.topBarShown(Screen.Home(entry.serverId), window.heightDp, keyboardDp(), listSearch = search != null)
                                }
                            }
                            Row(Modifier.fillMaxHeight()) {
                                ListPane(
                                    core, screen, start, accounts, entry, timed, search, listState,
                                    barShown = listBarShown,
                                    newOffered = newOffered,
                                    onPrefs = onPrefs,
                                    onNew = onNew,
                                    gate = listGate,
                                    // The list's own side: the end inset belongs to the other pane.
                                    modifier = Modifier
                                        .width(LayoutRules.listPaneDp(window.widthDp).dp)
                                        .fillMaxHeight()
                                        .consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.End))
                                        .pane(SpokenRules.paneTitle(Screen.Home(entry.serverId), names, resolve = texts::resolve)),
                                )
                                VerticalDivider()
                            }
                        }
                    }
                    Scaffold(
                        // Beside the list, the start inset is the list's.
                        modifier = Modifier
                            .weight(1f)
                            .then(if (twoPanes) Modifier.consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Start)) else Modifier)
                            .pane(null)
                            .then(if (title != null) Modifier.namedPane(title) else Modifier),
                        topBar = {
                            when {
                                !barShown -> Unit
                                // Beside the list, nothing is open: no bar over the placeholder.
                                twoPanes && screen is Screen.Home -> Unit
                                screen is Screen.Home && entry != null -> {
                                    ListBar(core, screen, start, accounts, entry, timed, search, onPrefs)
                                }
                                else -> ScreenBar(core, screen, start, accounts, entry, roomState)
                            }
                        },
                        floatingActionButton = {
                            if (!twoPanes && listVisible && newOffered) NewButton(onNew)
                        },
                        // Above the keyboard and a room's composer, where a sentence can be read; in two panes in the
                        // screen's pane, clear of the list's "+".
                        snackbarHost = { SnackbarHost(snackbar, modifier = Modifier.aboveComposer(composerEdge)) },
                    ) { padding ->
                        // The room is covered by a dialog of the app (it is not visible then).
                        val warningShown = core.warning.collectAsStateWithLifecycle().value != null
                        val leaving = core.leave.collectAsStateWithLifecycle().value != null
                        val covered = timed?.snapshot?.login?.confirmation != null || warningShown || leaving || encryptionCovers(entry)
                        if (twoPanes && screen is Screen.Home) {
                            ChooseRoom(padding)
                        } else {
                            Body(
                                core, screen, entry, timed, roomState, covered, accountScroll, settingsScroll, listState,
                                newOffered && listVisible, padding, onRemove = core::askRemove,
                            )
                        }
                    }
                }
            } }
        } }
        val prefs by core.prefs.collectAsStateWithLifecycle()
        val shownPrefs = prefs
        // The room list's sheet of a room's actions, while the list is on screen (closed above
        // when the navigation takes the list away).
        if (listVisible) RoomSheetHost(core)
        // The own status's sheet, over its account screen (leaving that screen closes it).
        if (screen is Screen.Account && entry != null && entry.serverId == screen.serverId) {
            // Its date and time pickers follow the window's height.
            CompositionLocalProvider(LocalWindowLayout provides window) { key(entry) { StatusSheetHost(core, entry, timed?.snapshot?.me) } }
        }
        // A user's card, over the screen it was opened from (a change of the navigation closes it).
        UserCardHost(core)
        // The report sheet of the account on screen, over the screen it was opened from (a change of the navigation closes it).
        if (entry != null) key(entry) { ReportSheetHost(entry) }
        // The sheet that starts a video call, as the report sheet.
        if (entry != null) key(entry) { CallSheetHost(entry, core.clock) }
        // The account's connection, said when it is lost and when it is back (not over "add server", which is no screen of it).
        if (entry != null && timed != null && screen !is Screen.AddServer) key(entry) { ConnectionSay(entry, timed) }
        // The invite link over a room's members (a change of the navigation closes it, the link with it).
        InviteLinkHost(core)
        if (prefsOpen && shownPrefs != null && listVisible) {
            PrefsSheet(shownPrefs, onChange = core::setPrefs, onDismiss = { prefsOpen = false })
        }
        val newEntries = timed?.snapshot?.abilities?.let(NewRules::entries).orEmpty()
        if (newOpen && listVisible && entry != null && newEntries.isNotEmpty()) {
            NewSheet(
                newEntries,
                onPick = { kind ->
                    newOpen = false
                    listGate.open { core.openNew(entry.serverId, kind) }
                },
                onDismiss = { newOpen = false },
            )
        }

        // A confirmation shows over the account's screens, from its state (never from a notice
        // alone), keyed by its id so that a new one starts the accept delay again.
        val confirmation = timed?.snapshot?.login?.confirmation
        if (entry != null && confirmation != null && screen !is Screen.AddServer) {
            key(confirmation.id) { ConfirmDialog(core, entry, confirmation) }
        }
        val warning by core.warning.collectAsStateWithLifecycle()
        warning?.let { WarningDialog(it, onDismiss = core::dismissWarning) }
        // The ask, the warning and the confirmation before a sign-out or a removal.
        LeaveDialogs(core)
        // The passphrase sheet and the save screen of the account on screen.
        if (entry != null && screen !is Screen.AddServer) key(entry) { EncryptionHost(core, entry, timed) }
    }
}

/** How long a screen may take to show the card a picture was opened from. */
private const val CARDS_MS = 1_000L

/** A pane: read to its end before the next one, and [title] is said when its screen opens ([SpokenRules.paneTitle]); the screen's own is a [namedPane], so that the last name told is the screen's, not the list's beside it. */
private fun Modifier.pane(title: String?): Modifier = semantics {
    isTraversalGroup = true
    if (title != null) paneTitle = title
}

/** The names the titles of [screen] and of the list are made of. */
@Composable
private fun paneNames(core: AppCore, screen: Screen, entry: AccountEntry?, timed: TimedSnapshot?, roomState: RoomScreenState?): PaneNames {
    val session by core.session.collectAsStateWithLifecycle()
    val threadSession by core.threadSession.collectAsStateWithLifecycle()
    val row = (roomState as? RoomScreenState.Shown)?.row
    val room = if (roomState is RoomScreenState.Shown) session?.takeIf { it.key == LastRoom.of(screen) } else null
    val thread = threadSession?.takeIf { screen is Screen.Thread && it.thread == screen.key }
    return PaneNames(
        workspace = entry?.let(core::label),
        site = timed?.snapshot?.login?.siteName,
        // The name as the room's bar shows it: the header's once it is there.
        room = timelineText(room) { RoomScreenRules.header(it)?.name } ?: row?.name,
        thread = timelineText(thread) { it?.thread?.title },
    )
}

/** What [of] reads in the timeline of [session]; only a change of it recomposes, not each timeline. */
@Composable
private fun <T> timelineText(session: RoomSession?, of: (TimelineSnapshot?) -> T?): T? = key(session) {
    val flow = remember { session?.timeline?.map { of(it) }?.distinctUntilChanged() ?: flowOf(null) }
    val first = remember { of(session?.timeline?.value) }
    flow.collectAsStateWithLifecycle(first).value
}

/**
 * The workspace switcher of the bars (the title): its menu once the app has started, the
 * workspace's or the app's name otherwise.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Switcher(core: AppCore, screen: Screen, start: StartState, accounts: List<AccountEntry>, entry: AccountEntry?) {
    val title = when (screen) {
        is Screen.AddServer -> str(R.string.add_server_title)
        else -> entry?.let(core::label) ?: str(R.string.app_name)
    }
    if (start == StartState.Started && (accounts.isNotEmpty() || core.debug)) {
        // Removing applies to the account on screen, not one hidden behind "add server" or a
        // room (also a room beside the list).
        val removable = entry?.takeIf {
            screen !is Screen.AddServer && screen !is Screen.Room && screen !is Screen.Thread &&
                screen !is Screen.Opening && screen !is Screen.Directory && screen !is Screen.New &&
                screen !is Screen.ThreadList && screen !is Screen.Viewer && screen !is Screen.Video &&
                screen !is Screen.Search && screen !is Screen.Panel && screen !is Screen.SearchAll
        }
        WorkspaceMenu(core, title, accounts, entry, removable, onRemove = { core.askRemove(it.serverId) })
    } else {
        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })
    }
}

/** The room list's bar: the switcher and its actions, or the list's search field while it is open. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ListBar(
    core: AppCore,
    screen: Screen,
    start: StartState,
    accounts: List<AccountEntry>,
    entry: AccountEntry,
    timed: TimedSnapshot?,
    search: SearchState?,
    onPrefs: () -> Unit,
) {
    if (search != null) {
        // Back closes the search only while nothing is over the list (beside it, Back closes the room first).
        SearchBar(core, entry, search, backCloses = screen is Screen.Home)
        return
    }
    TopAppBar(
        title = { Switcher(core, screen, start, accounts, entry) },
        actions = {
            IconAction(AppIcons.Search, str(R.string.sidebar_search)) { core.openSearch(entry.serverId) }
            IconAction(AppIcons.Tune, str(R.string.mobile_rooms_view_title)) { onPrefs() }
            AccountAction(core, entry, timed?.snapshot?.me)
        },
    )
}

/**
 * The room list as the start pane of two ([LayoutRules.twoPanes]): its own bar, its "+" button
 * and the open room's row marked.
 */
@Composable
private fun ListPane(
    core: AppCore,
    screen: Screen,
    start: StartState,
    accounts: List<AccountEntry>,
    entry: AccountEntry,
    timed: TimedSnapshot,
    search: SearchState?,
    listState: LazyListState,
    barShown: Boolean,
    newOffered: Boolean,
    onPrefs: () -> Unit,
    onNew: () -> Unit,
    gate: ListGate,
    modifier: Modifier,
) {
    // Every open of the pane (rows, found rows, "search messages", the workspace menu's
    // directory, the account button) goes through [gate].
    CompositionLocalProvider(LocalListGate provides gate) {
        Scaffold(
            modifier = modifier,
            topBar = { if (barShown) ListBar(core, screen, start, accounts, entry, timed, search, onPrefs) },
            floatingActionButton = { if (newOffered) NewButton(onNew) },
        ) { padding ->
            key(entry) {
                RoomListScreen(core, entry, timed, listState, padding, newButton = newOffered, selected = LayoutRules.selectedRoom(screen, twoPanes = true))
            }
        }
    }
}

/** Beside the list, with no room open: a quiet line where the room will be. */
@Composable
private fun ChooseRoom(padding: PaddingValues) {
    Box(
        modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            str(R.string.mobile_panes_choose_room),
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}

/** The bar of every screen but the list: Back and the screen's title and actions. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ScreenBar(
    core: AppCore,
    screen: Screen,
    start: StartState,
    accounts: List<AccountEntry>,
    entry: AccountEntry?,
    roomState: RoomScreenState?,
) {
    when {
        // The viewer and the player draw their own bar over the picture.
        screen is Screen.Viewer || screen is Screen.Video -> Unit
        screen is Screen.SelectText -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = { SelectTextTitle(screen.text.author) },
        )
        screen is Screen.Room && roomState != null -> TopAppBar(
            navigationIcon = { BackButton { core.backFrom(screen) } },
            title = { RoomTitle(core, screen.serverId, screen.rid, roomState) },
            actions = {
                CallAction(core, screen)
                SearchMessagesAction(core, screen)
                ThreadsAction(core, screen)
            },
        )
        screen is Screen.Thread && roomState != null -> TopAppBar(
            navigationIcon = { BackButton { core.backFrom(screen) } },
            title = { ThreadTitle(core, screen) },
            actions = { ThreadBellAction(core, screen) },
        )
        screen is Screen.ThreadList && roomState != null -> TopAppBar(
            navigationIcon = { BackButton { core.backFrom(screen) } },
            title = { ThreadListTitle(roomState) },
        )
        screen is Screen.Search -> MessageSearchBar(core, screen, roomState)
        screen is Screen.SearchAll -> SearchAllBar(core, screen)
        screen is Screen.Pick -> PickBar(core, screen)
        screen is Screen.Panel -> PanelBar(core, screen)
        screen is Screen.Opening -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = { Text(screen.opening.title, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() }) },
        )
        screen is Screen.Directory -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = {
                Text(
                    str(R.string.directory_title),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            },
        )
        screen is Screen.New -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = {
                Text(
                    tr(NewRules.title(screen.kind)),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            },
        )
        screen is Screen.Account -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = { Switcher(core, screen, start, accounts, entry) },
        )
        screen is Screen.AppSettings -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = {
                Text(
                    str(R.string.settings_title),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            },
        )
        // The arrow goes through backFrom: with unsaved edits it asks first.
        screen is Screen.Profile -> TopAppBar(
            navigationIcon = { BackButton { core.backFrom(screen) } },
            title = {
                Text(
                    str(R.string.account_profile),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            },
        )
        screen is Screen.Notices -> TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = {
                Text(
                    str(R.string.legal_third_party),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
            },
        )
        else -> TopAppBar(title = { Switcher(core, screen, start, accounts, entry) })
    }
}

/**
 * The window as the screens read it ([LocalWindowLayout]): its size in dp and whether the
 * keyboard is up (derived, so that the keyboard's animation recomposes nothing until it flips).
 */
@Composable
private fun rememberWindowLayout(): WindowLayout {
    val density = LocalDensity.current
    val size = LocalWindowInfo.current.containerSize
    val ime = WindowInsets.ime
    val keyboard by remember(ime, density) { derivedStateOf { ime.getBottom(density) > 0 } }
    return with(density) { WindowLayout(size.width.toDp().value.toInt(), size.height.toDp().value.toInt(), keyboard) }
}

/** The room screen's room, from the account's list or the row that was tapped. */
@Composable
private fun roomState(core: AppCore, entry: AccountEntry, rid: String): RoomScreenState = key(entry) {
    val view by entry.view.collectAsStateWithLifecycle()
    val openRow by entry.openRow.collectAsStateWithLifecycle()
    val session by core.session.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.key == OpenRoom(entry.serverId, rid) }
    val phase = s?.phase?.collectAsStateWithLifecycle()?.value
    // A room opened from a target shows without a row of the list (a preview) until the facade closes it.
    val fromTarget = s?.fromTarget == true && phase !is RoomPhase.Closed
    RoomScreenRules.state(rid, view, openRow, held = phase == RoomPhase.Open, fromTarget = fromTarget)
}

/**
 * The room list's way to the account screen: the own avatar with its presence dot, said as the
 * account and the presence; the generic icon while the state has no own user.
 */
@Composable
private fun AccountAction(core: AppCore, entry: AccountEntry, me: Me?) {
    val serverId = entry.serverId
    val gate = LocalListGate.current
    val chosen = chosenPresence(entry)
    if (me == null) {
        IconAction(AppIcons.Account, str(R.string.account_title)) { gate.open { core.openAccountScreen(serverId) } }
        return
    }
    val label = tr(text("mobile.account.open", "status" to StatusRules.ownPresenceText(me.status, chosen)))
    IconButton(
        onClick = { gate.open { core.openAccountScreen(serverId) } },
        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = label },
        // A round one cuts the corner with the presence dot.
        shape = MaterialTheme.shapes.small,
    ) {
        OwnAvatar(serverId, me, 32.dp, core.clock)
    }
}

@Composable
private fun IconAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    IconButton(onClick = onClick) { Icon(icon, contentDescription = label) }
}

/** The search field in place of the top bar; back and the arrow close the search. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchBar(core: AppCore, entry: AccountEntry, search: SearchState, backCloses: Boolean) {
    val close = { core.closeSearch(entry.serverId) }
    BackHandler(enabled = backCloses, onBack = close)
    // The field's own state, so that typing never waits for a flow; the core gets each change.
    var value by remember(entry) { mutableStateOf(TextFieldValue(search.query, TextRange(search.query.length))) }
    // Also for the list under the bar, whose "Retry" goes ([SearchRooms]).
    val field = LocalBarField.current ?: rememberFieldPlace()
    val keyboard = LocalSoftwareKeyboardController.current
    // The keyboard comes up when the search opens, not again after a rotation or a room visit.
    LaunchedEffect(entry) {
        if (core.takeSearchFocus(entry.serverId)) field.focus.requestFocus()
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
                // The list follows the typing: the key only shows more of it.
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
                modifier = Modifier.fillMaxWidth().then(field.here).fieldHint(value.text, str(R.string.sidebar_search)),
            )
        },
        actions = {
            if (value.text.isNotEmpty()) {
                IconAction(AppIcons.Close, str(R.string.search_clear)) {
                    value = TextFieldValue("")
                    core.typeSearch(entry.serverId, "")
                    // Typing goes on in the field (also when it did not have the focus).
                    field.focus.requestFocus()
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
    settingsScroll: ScrollState,
    listState: LazyListState,
    newButton: Boolean,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    // Each account's screens are their own composition: nothing typed for one workspace (a
    // password, a code) may stay in a field when another workspace is shown. The page of a share is no
    // account's: the workspace is chosen on it.
    val account = when (screen) {
        is Screen.Restoring -> screen.serverId
        is Screen.WaitingForSecrets -> screen.serverId
        is Screen.Login -> screen.serverId
        is Screen.Home -> screen.serverId
        is Screen.Room -> screen.serverId
        is Screen.Opening -> screen.serverId
        is Screen.Directory -> screen.serverId
        is Screen.SearchAll -> screen.serverId
        is Screen.New -> screen.serverId
        is Screen.Thread -> screen.serverId
        is Screen.ThreadList -> screen.serverId
        is Screen.Search -> screen.serverId
        is Screen.Panel -> screen.serverId
        is Screen.Account -> screen.serverId
        is Screen.AppSettings -> screen.serverId
        is Screen.Profile -> screen.serverId
        is Screen.Notices -> screen.serverId
        is Screen.Viewer -> screen.media.serverId
        is Screen.Video -> screen.media.serverId
        is Screen.SelectText -> screen.text.room.serverId
        is Screen.Pick -> screen.pick.serverId.takeIf { screen.pick.shared == null }
        is Screen.Failed -> screen.serverId
        Screen.Starting, is Screen.StartFailed, is Screen.AddServer, Screen.Diagnostics, Screen.Terms, is Screen.AgeClosed -> null
    }
    key(account) { Screens(core, screen, entry, timed, roomState, covered, accountScroll, settingsScroll, listState, newButton, padding, onRemove) }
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
    settingsScroll: ScrollState,
    listState: LazyListState,
    newButton: Boolean,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    when (screen) {
        Screen.Starting -> ScreenColumn(padding) { Progress(str(R.string.mobile_app_starting)) }
        is Screen.StartFailed -> ScreenColumn(padding) {
            ErrorLine(tr(screen.error), live = false)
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
        is Screen.Home -> if (entry != null && timed != null) RoomListScreen(core, entry, timed, listState, padding, newButton = newButton, selected = null)
        is Screen.Room -> if (roomState != null && entry != null) RoomScreen(core, entry, screen, roomState, covered, padding)
        // Keyed: another open is a screen of its own.
        is Screen.Opening -> key(screen.opening.id) { OpeningScreen(core, screen, padding) }
        is Screen.Directory -> if (entry != null) DirectoryScreen(core, entry, padding)
        is Screen.SearchAll -> if (entry != null) SearchAllScreen(core, entry, screen, padding)
        is Screen.New -> NewScreenBody(core, screen, padding)
        // Keyed: another thread is a screen of its own.
        is Screen.Thread -> if (roomState != null && entry != null) {
            key(screen.key) { ThreadScreen(core, entry, screen, roomState, covered, padding) }
        }
        is Screen.ThreadList -> if (roomState != null && entry != null) ThreadListScreen(core, entry, screen, roomState, padding)
        is Screen.Search -> if (entry != null) MessageSearchScreen(core, entry, screen, padding)
        is Screen.Panel -> if (entry != null) PanelScreen(core, entry, screen, padding)
        is Screen.Account -> if (entry != null && timed != null) {
            AccountScreen(core, entry, timed, onRemove = { onRemove(entry.serverId) }, scroll = accountScroll, padding = padding)
        }
        is Screen.AppSettings -> AppSettingsScreen(core, screen.serverId, settingsScroll, padding)
        is Screen.Profile -> if (entry != null) ProfileScreen(core, entry, timed?.snapshot?.me, padding)
        is Screen.Notices -> NoticesScreen(padding)
        // Not keyed by its picture: going on to the next one keeps the bar and the focus.
        is Screen.Viewer -> ViewerScreen(core, screen, padding)
        is Screen.Video -> key(screen.media) { VideoScreen(core, screen, padding) }
        is Screen.SelectText -> key(screen.text) { SelectTextScreen(screen.text, padding, core::post) }
        is Screen.Pick -> key(PickRules.page(screen.pick)) { PickScreen(core, screen, padding) }
        // Drawn by the shell alone (Shell).
        Screen.Diagnostics, Screen.Terms, is Screen.AgeClosed -> Unit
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
            // The ring beside the first letter, not over it.
            modifier = Modifier.outset(4.dp).clickable(onClickLabel = menuLabel, role = Role.Button) { open = true }.semantics { heading() }.padding(4.dp),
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
    val gate = LocalListGate.current
    DropdownMenu(expanded = open, onDismissRequest = onClose) {
        for (account in accounts) {
            DropdownMenuItem(
                modifier = Modifier.semantics { this.selected = account === selected },
                text = {
                    Column {
                        Text(account.label, maxLines = nameLines(), overflow = TextOverflow.Ellipsis)
                        Text(
                            account.info.url,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = nameLines(),
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                leadingIcon = { RadioButton(selected = account === selected, onClick = null) },
                onClick = {
                    onClose()
                    // Another workspace leaves the screen beside the list: asked first ([ListGate]).
                    if (account === selected) core.select(account.serverId) else gate.open { core.select(account.serverId) }
                },
            )
        }
        if (accounts.isNotEmpty()) HorizontalDivider()
        // The directory, where the user's roles allow a part of it (the facade's abilities).
        val abilities = selected?.let { e -> key(e) { e.timed.collectAsStateWithLifecycle().value.snapshot.abilities } }
        if (selected != null && abilities != null && DirectoryRules.offered(abilities)) {
            DropdownMenuItem(
                text = { Text(str(R.string.directory_title)) },
                onClick = {
                    onClose()
                    gate.open { core.openDirectory(selected.serverId) }
                },
            )
        }
        DropdownMenuItem(
            text = { Text(str(R.string.rail_add_server)) },
            onClick = {
                onClose()
                // Adding a server leaves the screen beside the list in the end: asked first.
                gate.open { core.openAddServer() }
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

/** Shows the core's messages one at a time; each is removed once it has been shown ([SheetRules.noticeStays]: or dismissed), one cut off by [hold] is shown again after it. */
@Composable
private fun Messages(core: AppCore, snackbar: SnackbarHostState, hold: Boolean = false) {
    val messages by core.messages.collectAsStateWithLifecycle()
    val first = messages.firstOrNull()
    val resolver = LocalTexts.current
    val reader = rememberTouchExploration()
    val input = LocalInputModeManager.current
    LaunchedEffect(first?.id, hold) {
        if (first == null || hold) return@LaunchedEffect
        val action = first.action
        val result = snackbar.showSnackbar(
            resolver.resolve(first.text),
            actionLabel = if (action != null) first.label?.let { resolver.resolve(it) } else null,
            withDismissAction = true,
            duration = if (SheetRules.noticeStays(action != null, reader(), input.inputMode == InputMode.Keyboard)) SnackbarDuration.Indefinite else SnackbarDuration.Long,
        )
        core.consumeMessage(first.id)
        if (result == SnackbarResult.ActionPerformed && action != null) core.act(action)
    }
}

/** The new direct message's screen or the new room's form, once its model is there. */
@Composable
private fun NewScreenBody(core: AppCore, screen: Screen.New, padding: PaddingValues) {
    val model by core.newScreen.collectAsStateWithLifecycle()
    when (val m = model?.takeIf { it.key.serverId == screen.serverId && it.key.kind == screen.kind }) {
        is NewScreen.Direct -> NewDirectScreen(core, screen.serverId, m, padding)
        is NewScreen.Room -> NewRoomScreen(core, screen.serverId, m, padding)
        null -> Unit
    }
}
