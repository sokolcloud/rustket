package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryScrollableTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CardRules
import io.github.sokolcloud.rustket.app.DirectoryModel
import io.github.sokolcloud.rustket.app.DirectoryRules
import io.github.sokolcloud.rustket.app.FindRules
import io.github.sokolcloud.rustket.app.FoundLine
import io.github.sokolcloud.rustket.app.JoinAction
import io.github.sokolcloud.rustket.app.JoinBarModel
import io.github.sokolcloud.rustket.app.JoinRules
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.TargetState
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.ffi.DirectoryRow
import io.github.sokolcloud.rustket.ffi.RoomKind
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter

// The room list's search: the people and rooms the server adds.

/** A section's title among the search's rows. */
@Composable
internal fun FoundTitle(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .fillMaxWidth()
            .semantics { heading() }
            .heightIn(min = 48.dp)
            .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp),
    )
}

/** A found person (avatar, name, user name, presence) or room (avatar, title, its mark); a tap opens it. */
@Composable
internal fun FoundRow(core: AppCore, serverId: String, line: FoundLine) {
    val title = line.title
    // In the room list: beside another screen it asks that screen first ([ListGate]).
    val gate = LocalListGate.current
    when (line) {
        is FoundLine.Person -> {
            val presence = line.status?.let { tr(RowRules.presenceText(it)) }
            // A long press opens the person's card (as in the directory); a tap their direct message.
            val who = CardRules.ofFound(line)
            FoundLineLayout(
                onClick = { gate.open { core.openTarget(serverId, line.target, title, fromList = true) } },
                onLongClick = who?.let { w -> { core.openCard(serverId, w, null) } },
                avatar = {
                    Avatar(serverId, line.avatarUrl, title, RowRules.kind(RoomKind.Direct), 44.dp, core.clock, line.status, presence)
                },
                title = title,
                subtitle = "@${line.username}",
                mark = null,
            )
        }
        is FoundLine.Room -> {
            val kind = RowRules.kind(line.kind)
            FoundLineLayout(
                onClick = { gate.open { core.openTarget(serverId, line.target, title, fromList = true) } },
                avatar = { Avatar(serverId, line.avatarUrl, title, kind, 44.dp, core.clock) },
                title = title,
                subtitle = tr(RowRules.kindText(kind)),
                mark = FindRules.mark(line)?.let { tr(it) },
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun FoundLineLayout(
    onClick: () -> Unit,
    avatar: @Composable () -> Unit,
    title: String,
    subtitle: String?,
    mark: String?,
    onLongClick: (() -> Unit)? = null,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .combinedClickable(
                role = Role.Button,
                onLongClickLabel = onLongClick?.let { str(R.string.room_panel_user_info) },
                onLongClick = onLongClick,
                onClick = onClick,
            )
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        avatar()
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (subtitle != null) {
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (mark != null) {
            Text(
                mark,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                modifier = Modifier.padding(start = 8.dp),
            )
        }
    }
}

/** The server is being asked: a quiet line. */
@Composable
internal fun FindAsking() {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp),
    ) {
        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
        Spacer(Modifier.width(12.dp))
        Text(
            str(R.string.mobile_find_asking),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** The server's part is missing: one line with Retry (off until the server's wait is over), the button having [modifier]. */
@Composable
internal fun FindPartial(canRetry: Boolean, modifier: Modifier = Modifier, onRetry: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 8.dp),
    ) {
        Text(
            str(R.string.mobile_find_partial),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
        )
        TextButton(onClick = onRetry, enabled = canRetry, modifier = modifier) { Text(str(R.string.login_retry)) }
    }
}

/** Nothing at all for the text. */
@Composable
internal fun FindNothing(text: String = str(R.string.sidebar_no_results)) {
    Text(
        text,
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(24.dp),
    )
}

// Opening what was found.

/** "Opening…" while the facade opens the target, or why it could not, with Back. */
@Composable
fun OpeningScreen(core: AppCore, screen: Screen.Opening, padding: PaddingValues) {
    val session by core.targetSession.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.opening == screen.opening }
    val state = s?.state?.collectAsStateWithLifecycle()?.value ?: TargetState.Opening
    ScreenColumn(padding) {
        when (state) {
            is TargetState.Failed -> {
                ErrorLine(tr(state.why))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = { core.back(screen) }) { Text(str(R.string.login_back)) }
                    // A failure a second try may pass (the network, a rate limit after its wait).
                    if (state.retry) {
                        Button(onClick = { core.retryOpening(screen.opening) }, enabled = state.canRetry) {
                            Text(str(R.string.login_retry))
                        }
                    }
                }
            }
            // Opened: the room's screen takes over in a moment.
            // After Retry the title is the same: the line itself says it.
            TargetState.Opening, is TargetState.Opened -> Progress(str(R.string.mobile_find_opening), live = screen.opening.again)
        }
    }
}

// A preview: the bar in place of the composer.

/**
 * "You are not a member of this room", with Join where the header offers it (a code field
 * where the room asks for one: a password field, kept only while this screen lives, never
 * logged or saved). Busy while the join runs; its failure under it.
 */
@Composable
internal fun JoinBar(bar: JoinBarModel, joining: JoinAction) {
    var code by remember(joining) { mutableStateOf("") }
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                str(R.string.room_timeline_not_a_member),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
            bar.error?.let { ErrorLine(tr(it)) }
            if (bar.offer) {
                if (bar.codeRequired) {
                    OutlinedTextField(
                        value = code,
                        onValueChange = { if (!bar.busy) code = it },
                        label = { Text(str(R.string.room_composer_join_code)) },
                        singleLine = true,
                        enabled = fieldEnabled(bar.busy),
                        readOnly = fieldReadOnly(bar.busy),
                        visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                        // The keyboard's action joins, as the button (when it takes a tap).
                        keyboardActions = KeyboardActions(onGo = { if (JoinRules.canJoin(bar, code)) joining.join(code) }),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                SubmitButton(
                    label = str(R.string.room_composer_join),
                    busyLabel = str(R.string.mobile_join_busy),
                    busy = bar.busy,
                    enabled = JoinRules.canJoin(bar, code),
                    onClick = { joining.join(code.takeIf { bar.codeRequired }) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

// The directory.

/**
 * The directory: tabs by the user's abilities (they stay), then one list that scrolls: the search
 * field and the sort (so that a landscape screen shows rows), the rows, pages loaded at the end.
 */
@Composable
fun DirectoryScreen(core: AppCore, entry: AccountEntry, padding: PaddingValues) {
    val model by core.directory.collectAsStateWithLifecycle()
    val m = model ?: return
    val state by m.state.collectAsStateWithLifecycle()
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) {
        val tab = state.tab
        if (state.tabs.isNotEmpty() && tab != null) {
            PrimaryScrollableTabRow(selectedTabIndex = state.tabs.indexOf(tab).coerceAtLeast(0), edgePadding = 8.dp) {
                for (kind in state.tabs) {
                    Tab(
                        selected = kind == tab,
                        onClick = { m.selectTab(kind) },
                        text = { Text(tr(DirectoryRules.tabText(kind)), maxLines = 1) },
                    )
                }
            }
        }
        DirectoryRows(core, entry, m)
    }
}

/** The items above the rows: the search field and the sort line. */
private const val DIRECTORY_HEAD = 2

@Composable
private fun DirectoryRows(core: AppCore, entry: AccountEntry, m: DirectoryModel) {
    val state by m.state.collectAsStateWithLifecycle()
    // Not for a sort: the same rows in another order.
    state.tab?.let { OutcomeSay(m, it to state.text.trim(), state.query, DirectoryRules.outcome(state)) }
    // The place is kept by the model (a rotation); the list's state lives in this composition.
    val listState = remember(m) { LazyListState(m.position.first, m.position.second) }
    DisposableEffect(m, listState) {
        onDispose { m.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset }
    }
    // A new query's first page shows from its top (once: a rotation keeps the place).
    LaunchedEffect(m, state.query, state.loaded) {
        if (state.loaded && m.topShown != state.query) {
            listState.scrollToItem(0)
            m.topShown = state.query
        }
    }
    // The end reached by the list on screen: the next page, once per reach (the model asks each
    // offset once). Judged on a layout of the rows shown, never on one from before they came.
    LaunchedEffect(m, listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val s = state
            if (DirectoryRules.reached(s, info.visibleItemsInfo.lastOrNull()?.index, info.totalItemsCount, DIRECTORY_HEAD)) s.rows.size else -1
        }.distinctUntilChanged().filter { it >= 0 }.collect { m.reachedEnd() }
    }
    BoundedRows(Widths.List) { side ->
    LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
        item(key = "search") { DirectorySearch(m, state.text) }
        item(key = "sort") { DirectorySort(m) }
        items(state.rows, key = DirectoryRules::key) { row -> DirectoryLine(core, entry.serverId, row) }
        // Not keyed: a list that holds only this line while a page loads keeps no place on it.
        item {
            when {
                state.error != null -> Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 8.dp),
                ) {
                    Box(Modifier.weight(1f)) { ErrorLine(tr(state.error!!)) }
                    TextButton(onClick = m::retry, enabled = state.canRetry) { Text(str(R.string.login_retry)) }
                }
                state.loading && state.rows.isEmpty() -> LoadingBar(Modifier.fillMaxWidth().padding(top = 8.dp))
                state.loading -> FindAsking()
                state.loaded && state.rows.isEmpty() -> FindNothingDirectory()
                else -> Spacer(Modifier.heightIn(min = 1.dp))
            }
        }
    }
    }
}

/** The directory's search field (at most the facade's longest text). */
@Composable
private fun DirectorySearch(m: DirectoryModel, text: String) {
    val keyboard = LocalSoftwareKeyboardController.current
    // The field's own state, so that typing never waits for a flow.
    var typed by remember(m) { mutableStateOf(text) }
    OutlinedTextField(
        value = typed,
        onValueChange = {
            typed = TextLimits.cut(it, FindRules.MAX_TEXT)
            m.type(typed)
        },
        label = { Text(str(R.string.directory_search)) },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
    )
}

/** The sorts of the tab on screen; the line scrolls sideways where its chips do not fit (a long language, a large font). */
@Composable
private fun DirectorySort(m: DirectoryModel) {
    val state by m.state.collectAsStateWithLifecycle()
    val tab = state.tab ?: return
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
    ) {
        Text(str(R.string.directory_sort_by), style = MaterialTheme.typography.labelLarge)
        for (sort in DirectoryRules.sorts(tab)) {
            val selected = sort == state.sort
            val label = tr(DirectoryRules.sortText(sort))
            val order = str(if (state.ascending) R.string.mobile_directory_ascending else R.string.mobile_directory_descending)
            val chosen = SpokenRules.chosenOrder(str(R.string.mobile_new_chosen), order)
            FilterChip(
                selected = selected,
                onClick = { m.sort(sort) },
                label = {
                    // The arrow in words, in the chip's state; its name once, on the text itself.
                    Text(
                        if (selected) "$label ${if (state.ascending) "↑" else "↓"}" else label,
                        maxLines = 1,
                        softWrap = false,
                        modifier = Modifier.clearAndSetSemantics { contentDescription = label },
                    )
                },
                leadingIcon = chosenCheck(selected),
                modifier = Modifier.semantics {
                    // In place of the chip's own "selected".
                    if (selected) stateDescription = chosen
                },
            )
        }
    }
}

@Composable
private fun FindNothingDirectory() {
    Text(
        str(R.string.directory_empty),
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(24.dp),
    )
}

/**
 * A row: avatar, title, topic or user name in one line, the counts, "joined" where it is. A tap
 * opens the room or the direct message; a long press on a person opens their card.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DirectoryLine(core: AppCore, serverId: String, row: DirectoryRow) {
    val target = DirectoryRules.target(row)
    val who = CardRules.ofDirectory(row)
    val kind = RowRules.kind(DirectoryRules.kind(row))
    val joined = if (DirectoryRules.joined(row)) str(R.string.directory_joined) else null
    val counts = DirectoryRules.counts(row).map { tr(it) }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .then(
                when {
                    who != null -> Modifier.combinedClickable(
                        role = Role.Button,
                        onLongClickLabel = str(R.string.room_panel_user_info),
                        onLongClick = { core.openCard(serverId, who, null) },
                        onClick = { target?.let { core.openTarget(serverId, it, row.title) } },
                    )
                    target != null -> Modifier.clickable(role = Role.Button) { core.openTarget(serverId, target, row.title) }
                    else -> Modifier
                },
            )
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Avatar(serverId, row.avatarUrl, row.title, kind, 44.dp, core.clock)
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    AppIcons.kind(kind),
                    // A person is described as one, not as a direct message.
                    contentDescription = tr(DirectoryRules.kindText(row) ?: RowRules.kindText(kind)),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(14.dp),
                )
                Spacer(Modifier.width(4.dp))
                Text(
                    row.title,
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (joined != null) {
                    Text(
                        joined,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        modifier = Modifier.padding(start = 8.dp),
                    )
                }
            }
            DirectoryRules.subtitle(row)?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (counts.isNotEmpty()) {
                Text(
                    counts.joinToString(" · "),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
