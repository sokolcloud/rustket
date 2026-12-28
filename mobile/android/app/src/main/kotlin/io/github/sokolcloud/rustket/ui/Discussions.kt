package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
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
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.DiscussionForm
import io.github.sokolcloud.rustket.app.DiscussionRules
import io.github.sokolcloud.rustket.app.DiscussionsModel
import io.github.sokolcloud.rustket.app.DraftRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.MessageSearchRules
import io.github.sokolcloud.rustket.app.Pager
import io.github.sokolcloud.rustket.app.PanelKind
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.TeamChannelsModel
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.ffi.DiscussionRow
import io.github.sokolcloud.rustket.ffi.DiscussionStub
import io.github.sokolcloud.rustket.ffi.TeamChannelRow

/** What stands above the rows of a list of rooms, in this order; the keys of these items (a row's is a string). */
private enum class RoomsHead { SEARCH, START }

private val ROOMS_HEAD = RoomsHead.entries.size

/**
 * The room's discussions ([PanelKind.DISCUSSIONS]): the search field, "Start a discussion" where
 * [onStart] is given, the rows with how many messages each has and when the last came; a tap opens one.
 */
@Composable
fun DiscussionsScreen(m: DiscussionsModel, onStart: (() -> Unit)?, onOpen: (rid: String, name: String) -> Unit, padding: PaddingValues) {
    val formats = rememberRoomFormats()
    RoomsList(m, PanelKind.DISCUSSIONS, str(R.string.teams_search_discussions), onStart, { it.rid }, padding) { DiscussionLine(it, formats, onOpen) }
}

/** The rooms of a team ([PanelKind.CHANNELS]): the search field and the rows; a tap opens one. */
@Composable
fun TeamChannelsScreen(m: TeamChannelsModel, onOpen: (rid: String, name: String) -> Unit, padding: PaddingValues, face: @Composable (TeamChannelRow) -> Unit) {
    RoomsList(m, PanelKind.CHANNELS, str(R.string.teams_search_rooms), null, { it.rid }, padding) { TeamChannelLine(it, face, onOpen) }
}

/** One list that scrolls, as the members': paged at its end, asked again by a pull. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun <T> RoomsList(m: Pager<T>, kind: PanelKind, hint: String, onStart: (() -> Unit)?, rid: (T) -> String, padding: PaddingValues, line: @Composable (T) -> Unit) {
    val state by m.state.collectAsStateWithLifecycle()
    val listState = remember(m) { LazyListState(m.position.first, m.position.second) }
    DisposableEffect(m, listState) { onDispose { m.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset } }
    LaunchedEffect(m, state.query, state.loaded) {
        if (state.loaded && m.topShown != state.query) {
            listState.scrollToItem(0)
            m.topShown = state.query
        }
    }
    PagingEffect(m, listState, ROOMS_HEAD)
    val nothing = DiscussionRules.nothing(kind, state)
    OutcomeSay(m, SpokenRules.outcome(state, nothing))
    Column(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).imePadding()) {
        PullToRefreshBox(isRefreshing = false, onRefresh = m::refresh, modifier = Modifier.weight(1f)) {
            BoundedRows(Widths.List) { side ->
                LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
                    item(key = RoomsHead.SEARCH) { RoomsSearch(m, hint) }
                    // Always an item, so that the paging's count stands.
                    item(key = RoomsHead.START) {
                        if (onStart != null) EntryRow(AppIcons.Add, str(R.string.room_timeline_act_start_discussion), onClick = onStart)
                    }
                    items(state.hits, key = rid) { row -> line(row) }
                    item { PagedEnd(m, state, tr(nothing)) }
                }
            }
        }
    }
}

/** The list's search field: it mirrors the model's text (a rotation and its return to the screen keep it there); it is not in the saved state. */
@Composable
private fun RoomsSearch(m: Pager<*>, hint: String) {
    var typed by remember(m) { mutableStateOf(m.state.value.text) }
    OutlinedTextField(
        value = typed,
        onValueChange = { v ->
            val cut = TextLimits.cut(v, MessageSearchRules.MAX_TEXT)
            typed = cut
            m.type(cut)
        },
        placeholder = { Text(hint, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { m.submit() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).fieldHint(typed, hint),
    )
}

/** A discussion: its name; under it how many messages it has, when the last came and "not joined". */
@Composable
internal fun DiscussionLine(row: DiscussionRow, formats: RoomFormats, onOpen: (rid: String, name: String) -> Unit) {
    val name = DiscussionRules.title(row.name)?.let { tr(it) } ?: row.name
    val meta = listOfNotNull(tr(DiscussionRules.messages(row.messages)), lastTime(row.messages, row.lastMs, formats), DiscussionRules.notJoined(row.joined)?.let { tr(it) })
    RoomLine(name, meta, face = { Icon(AppIcons.kind(KindIcon.DISCUSSION), contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant) }) { onOpen(row.rid, name) }
}

/** A room of a team: its avatar ([face]) and name; under it whether it is private, its members and "not joined". */
@Composable
internal fun TeamChannelLine(row: TeamChannelRow, face: @Composable (TeamChannelRow) -> Unit, onOpen: (rid: String, name: String) -> Unit) {
    val meta = listOfNotNull(tr(RowRules.kindText(RowRules.kind(DiscussionRules.kind(row)))), DiscussionRules.members(row)?.let { tr(it) }, DiscussionRules.notJoined(row.joined)?.let { tr(it) })
    RoomLine(row.name, meta, face = { face(row) }) { onOpen(row.rid, row.name) }
}

@Composable
private fun RoomLine(name: String, meta: List<String>, face: @Composable () -> Unit, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        face()
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(name, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, maxLines = nameLines(), overflow = TextOverflow.Ellipsis)
            // Wraps at a larger font: nothing of it is cut.
            Text(meta.joinToString(" · "), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** When something was last written in a discussion, as a thread's last reply is said. */
private fun lastTime(messages: ULong, lastMs: Long?, formats: RoomFormats): String? =
    DiscussionRules.time(messages, lastMs) { ThreadRules.lastReplyTime(it, formats.today, formats.zone, formats.time, formats.stamp) }

/**
 * The line under the message that announces the discussion [name]: how many messages it has and when the last came; a tap
 * opens it. Read aloud with the name: several of them may follow each other.
 */
@Composable
internal fun DiscussionStubLine(stub: DiscussionStub, name: String, formats: RoomFormats, modifier: Modifier = Modifier, onOpen: () -> Unit) {
    val primary = MaterialTheme.colorScheme.primary
    val words = listOfNotNull(tr(DiscussionRules.line(stub)), lastTime(stub.messages, stub.lastMs, formats)).joinToString(" · ")
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier.heightIn(min = 48.dp).clickable(role = Role.Button, onClickLabel = str(R.string.mobile_discussion_open), onClick = onOpen),
    ) {
        Icon(AppIcons.kind(KindIcon.DISCUSSION), contentDescription = null, tint = primary, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(6.dp))
        Text(words, style = MaterialTheme.typography.labelLarge, color = primary, modifier = Modifier.semantics { contentDescription = "$name, $words" })
    }
}

/** The form of a new discussion ([PanelKind.START_DISCUSSION]) with the people picker of the app. */
@Composable
fun StartDiscussionScreen(core: AppCore, screen: Screen.Panel, form: DiscussionForm, padding: PaddingValues) {
    StartDiscussionForm(form, padding, answer = { core.answerDiscard(screen, it) }) { enabled ->
        PeoplePickerPart(core, screen.serverId, form.members, str(R.string.create_room_members), enabled, chipsMaxHeight = 168.dp)
    }
}

/**
 * The name (filled in from the message it is about), the [people] to add, the first message or why
 * none can be written here, "Create" with the outcome of the last call above it.
 */
@Composable
internal fun StartDiscussionForm(
    form: DiscussionForm,
    padding: PaddingValues,
    answer: (Boolean) -> Unit = {},
    people: @Composable ColumnScope.(enabled: Boolean) -> Unit,
) {
    val state by form.state.collectAsStateWithLifecycle()
    if (state.asking) DiscardQuestion(str(R.string.mobile_discussion_unsaved), answer)
    val draft = state.draft
    ScreenColumn(padding) {
        if (draft == null) {
            val e = state.draftError
            if (e == null) {
                Row(Modifier.fillMaxWidth().heightIn(min = 96.dp), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) { LoadingRing() }
            } else {
                ErrorLine(tr(e))
                TextButton(onClick = form::load, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.login_retry)) }
            }
            return@ScreenColumn
        }
        val quiet = MaterialTheme.colorScheme.onSurfaceVariant
        draft.parent.name?.let { Text(tr(DiscussionRules.within(it)), style = MaterialTheme.typography.bodyMedium, color = quiet) }
        // The fields' own state, so that typing never waits for a flow; the form keeps them.
        var name by remember(form) { mutableStateOf(state.name) }
        OutlinedTextField(
            value = name,
            onValueChange = {
                if (!state.busy) {
                    name = TextLimits.fit(name, it, DiscussionRules.MAX_NAME)
                    form.name(name)
                }
            },
            label = { Text(str(R.string.create_room_discussion_name)) },
            enabled = fieldEnabled(state.busy),
            readOnly = fieldReadOnly(state.busy),
            maxLines = 3,
            supportingText = if (draft.encrypted) ({ Text(str(R.string.mobile_discussion_name_readable)) }) else null,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
            // Room above for a label of two lines, at a large font.
            modifier = Modifier.padding(top = 8.dp).fillMaxWidth().wholeInView().tabLeaves(),
        )
        people(!state.busy)
        val why = DiscussionRules.noFirstMessage(draft)
        if (why != null) {
            Text(tr(why), style = MaterialTheme.typography.bodyMedium, color = quiet)
        } else {
            var first by remember(form) { mutableStateOf(state.first) }
            OutlinedTextField(
                value = first,
                onValueChange = {
                    if (!state.busy) {
                        first = TextLimits.fit(first, it, DraftRules.MAX_SAVED)
                        form.first(first)
                    }
                },
                label = { Text(str(R.string.create_room_first_message)) },
                placeholder = { Text(str(R.string.create_room_first_message_placeholder)) },
                enabled = fieldEnabled(state.busy),
                readOnly = fieldReadOnly(state.busy),
                maxLines = 6,
                modifier = Modifier.fillMaxWidth().wholeInView().tabLeaves(),
            )
        }
        // Each answer is said, also the same one again, and comes into view with the button under it.
        Column(Modifier.intoViewWhen(state.error), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            state.error?.let { ErrorLine(tr(it), live = false, modifier = Modifier.readerAnswer(state.tries.takeUnless { state.busy }, tr(it))) }
            SubmitButton(
                label = str(R.string.create_room_create),
                busyLabel = str(R.string.mobile_new_creating),
                busy = state.busy,
                enabled = DiscussionRules.canCreate(state),
                onClick = form::create,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}
