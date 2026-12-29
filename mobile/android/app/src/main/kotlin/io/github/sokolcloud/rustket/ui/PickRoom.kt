package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.FindRules
import io.github.sokolcloud.rustket.app.FindState
import io.github.sokolcloud.rustket.app.FoundLine
import io.github.sokolcloud.rustket.app.OpenPick
import io.github.sokolcloud.rustket.app.PickRooms
import io.github.sokolcloud.rustket.app.PickRules
import io.github.sokolcloud.rustket.app.RoomPicker
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SearchItem
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomKind

// The page that picks the room or person a message goes to.

/** Its top bar: Back returns to the message's room, the search field with its clear button. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PickBar(core: AppCore, screen: Screen.Pick) {
    val model by core.picker.collectAsStateWithLifecycle()
    val m = model?.takeIf { it.pick === screen.pick }
    TopAppBar(
        navigationIcon = { BackButton { core.back(screen) } },
        title = { key(PickRules.page(screen.pick)) { PickField(m) } },
    )
}

/** [m]: null for the moment until the search of the workspace just chosen is there; the field stays. */
@Composable
private fun PickField(m: RoomPicker?) {
    val keyboard = LocalSoftwareKeyboardController.current
    // The field's own state, so that typing never waits for a flow; the model gets each change.
    var value by remember { mutableStateOf(m?.typed.orEmpty().let { TextFieldValue(it, TextRange(it.length)) }) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(m) { if (m?.takeFocus() == true) focus.requestFocus() }
    // Each time the page is drawn anew (a second share, a rotation): on Back, where Android puts the focus, Enter would end it.
    val fieldKeys = rememberFieldKeys()
    LaunchedEffect(Unit) { if (fieldKeys()) focus.requestFocus() }
    DisposableEffect(m) {
        val take: () -> Unit = { focus.requestFocus() }
        m?.field = take
        // What was typed as the workspace changed.
        m?.type(value.text)
        onDispose { if (m?.field === take) m.field = null }
    }
    val hint = str(R.string.quick_switcher_forward_placeholder)
    TextField(
        value = value,
        onValueChange = { v ->
            val cut = TextLimits.cut(v.text, FindRules.MAX_TEXT)
            value = if (cut == v.text) v else TextFieldValue(cut, TextRange(minOf(v.selection.end, cut.length)))
            m?.type(cut)
        },
        placeholder = { Text(hint, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingIcon = if (value.text.isEmpty()) {
            null
        } else {
            {
                IconButton(
                    onClick = {
                        value = TextFieldValue("")
                        m?.type("")
                        focus.requestFocus()
                    },
                ) { Icon(AppIcons.Close, contentDescription = str(R.string.search_clear)) }
            }
        },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
        colors = TextFieldDefaults.colors(
            focusedContainerColor = Color.Transparent,
            unfocusedContainerColor = Color.Transparent,
            focusedIndicatorColor = Color.Transparent,
            unfocusedIndicatorColor = Color.Transparent,
        ),
        modifier = Modifier.fillMaxWidth().focusRequester(focus).fieldHint(value.text, hint),
    )
}

/**
 * What [m] found and knows of the rooms. Keyed: another workspace's picker never shows, not for a frame, what the one
 * before it found, whose rooms a tap would then look for in the new workspace.
 */
@Composable
internal fun pickerState(m: RoomPicker): Pair<FindState, PickRooms> = key(m) {
    val find by m.search.state.collectAsStateWithLifecycle()
    val rooms by m.rooms.collectAsStateWithLifecycle()
    find to rooms
}

/** What is asked of the person, then the rooms, the people, and how the search stands ([PickRules.lines]). */
@Composable
fun PickScreen(core: AppCore, screen: Screen.Pick, padding: PaddingValues) {
    val model by core.picker.collectAsStateWithLifecycle()
    // Null for the moment until the search of the workspace just chosen is there: the page stands without rows then.
    val m = model?.takeIf { it.pick === screen.pick }
    val serverId = screen.pick.serverId
    val state = m?.let { pickerState(it) }
    val rooms = state?.second
    val accounts by core.accounts.collectAsStateWithLifecycle()
    val lines = remember(serverId, state) { state?.let { (find, rooms) -> PickRules.lines(find, core.me(serverId), rooms) }.orEmpty() }
    if (m != null && state != null) OutcomeSayBy(m.outcome, state.first.text, null, PickRules.outcome(lines))
    // "Retry now" goes as the rooms come: the focus to the field, a screen reader to the title, not to Back.
    val retry = (rooms as? PickRooms.Missing)?.retry == true
    val top = rememberReaderStop()
    val back = LocalBackStop.current
    var offered by remember(m) { mutableStateOf(retry) }
    LaunchedEffect(m, retry) {
        val went = offered && !retry
        offered = retry
        if (went && back != null) top.takeFrom(back)
    }
    val onRetry = remember { HasFocus() }
    val retryStop = rememberReaderStop()
    FocusGoesAtOnce(retry, onRetry, reader = { top.takeAtOnce(retryStop) }) { m?.goToField() }
    // As does "Retry" of the search, while the server is asked again.
    val partial = lines.any { it is SearchItem.Partial && it.canRetry }
    val onPartial = remember { HasFocus() }
    val partialStop = rememberReaderStop()
    FocusGoesAtOnce(partial, onPartial, reader = { top.takeAtOnce(partialStop) }) { m?.goToField() }
    // The rows of another workspace start under the chooser, wherever those before were left.
    val list = rememberLazyListState()
    val opened = remember { screen.pick }
    LaunchedEffect(screen.pick) { if (screen.pick !== opened && list.firstVisibleItemIndex > CHOOSER) list.scrollToItem(CHOOSER) }
    Column(
        modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).imePadding()
            .focusGoesOn(retry, field = top) { m?.goToField() },
    ) {
        BoundedRows(Widths.List) { side ->
            LazyColumn(state = list, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
                item(key = "title") {
                    Text(
                        tr(PickRules.title(screen.pick)),
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier.fillMaxWidth().readerStop(top).semantics { heading() }.padding(horizontal = 16.dp, vertical = 12.dp),
                    )
                }
                if (screen.pick.accounts.size > 1) item(key = "accounts") { PickAccount(core, screen.pick) }
                if (PickRules.onlyWorkspace(screen.pick, accounts.size)) item(key = "account") { OnlyAccount(core, serverId) }
                // By the workspace too: two of them may have a room of one id.
                items(lines, key = { "$serverId ${it.key}" }) { line ->
                    when (line) {
                        is SearchItem.Title -> FoundTitle(tr(line.text))
                        is SearchItem.Found -> PickRow(core, serverId, line.line) { core.pickRoom(screen.pick, line.line) }
                        SearchItem.Asking -> FindAsking()
                        is SearchItem.Partial -> FindPartial(
                            line.canRetry,
                            Modifier.onFocusChanged { onPartial.now = it.hasFocus }.readerStop(partialStop),
                        ) { m?.search?.retry() }
                        SearchItem.Nothing -> FindNothing(tr(PickRules.NOTHING))
                        is SearchItem.Missing -> if (m != null) RoomsMissing(core, m, serverId, line.rooms, onRetry, retryStop)
                        is SearchItem.Own, SearchItem.Waiting, is SearchItem.Messages -> Unit
                    }
                }
            }
        }
    }
}

/** The place of the workspaces in the list, under the title. */
private const val CHOOSER = 1

/** Why the rooms are not there, when they are asked for again or that they are now, and "Retry now". */
@Composable
private fun RoomsMissing(core: AppCore, m: RoomPicker, serverId: String, missing: PickRooms.Missing, onRetry: HasFocus, stop: ReaderStop) {
    val why = tr(missing.why)
    val say = rememberSay()
    // Not a live region: it would speak at every try.
    LaunchedEffect(m, missing) { if (m.says(missing)) say(why) }
    val now = rememberNow(core.clock, enabled = missing.nextAtMs != null)
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxWidth().padding(16.dp),
    ) {
        Text(
            why,
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        // The clock read now: `now` is refreshed only while it ticks.
        val detail = PickRules.detail(missing, maxOf(now, core.clock()))
        if (missing.retry || detail != null) {
            Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(top = 4.dp)) {
                Detail(PickRules.DETAIL_ROOM, Modifier.alpha(0f).clearAndSetSemantics {})
                if (detail != null) Detail(detail)
            }
        }
        val entry = core.entry(serverId)
        if (missing.retry && entry != null) RetryButton(core, entry, Modifier.onFocusChanged { onRetry.now = it.hasFocus }.readerStop(stop), onTap = m::asked)
    }
}

@Composable
private fun Detail(text: LocalizedText, modifier: Modifier = Modifier) = Text(
    tr(text),
    style = MaterialTheme.typography.bodyMedium,
    color = MaterialTheme.colorScheme.onSurfaceVariant,
    textAlign = TextAlign.Center,
    modifier = modifier,
)

/** The workspace that what was shared goes to, where several are signed in. */
@Composable
private fun PickAccount(core: AppCore, pick: OpenPick) {
    Column(Modifier.fillMaxWidth()) {
        ChoiceHeading(str(R.string.mobile_share_in_workspace), inset = 16.dp)
        Column(Modifier.selectableGroup()) {
            for (id in pick.accounts) {
                val label = core.entry(id)?.let(core::label) ?: continue
                RadioLine(label, selected = id == pick.serverId, inset = 16.dp) { core.shareTo(pick, id) }
            }
        }
    }
}

/** The one signed-in workspace of several, whose rooms the page lists. */
@Composable
private fun OnlyAccount(core: AppCore, serverId: String) {
    Text(
        core.entry(serverId)?.let(core::label) ?: return,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 8.dp),
    )
}

/** A room (avatar, title, its kind, "Hidden") or a person (avatar, name, user name); a tap picks it. */
@Composable
private fun PickRow(core: AppCore, serverId: String, line: FoundLine, onPick: () -> Unit) {
    when (line) {
        is FoundLine.Person -> {
            val presence = line.status?.let { tr(RowRules.presenceText(it)) }
            FoundLineLayout(
                onClick = onPick,
                avatar = { Avatar(serverId, line.avatarUrl, line.title, RowRules.kind(RoomKind.Direct), 44.dp, core.clock, line.status, presence) },
                title = line.title,
                subtitle = "@${line.username}",
                mark = null,
            )
        }
        is FoundLine.Room -> {
            val kind = RowRules.kind(line.kind)
            FoundLineLayout(
                onClick = onPick,
                avatar = { Avatar(serverId, line.avatarUrl, line.title, kind, 44.dp, core.clock) },
                title = line.title,
                subtitle = tr(RowRules.kindText(kind)),
                mark = FindRules.mark(line)?.let { tr(it) },
            )
        }
    }
}
